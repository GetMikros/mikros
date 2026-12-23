//! The probe that asks the client of a window that appeared maximized or
//! fullscreen for the size that it chooses, when a rule gives the window a
//! frame in which it was free and it has none (MIKSPEC-0074.R70).

use super::tiles::Slot;
use super::{Server, SurfaceId};

/// How long the compositor waits for the answer to a probe, in
/// milliseconds.
const WAIT: u64 = 100;

/// The rule that sent a probe, which is done again when the probe ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Case {
    /// The end of the maximized state (MIKSPEC-0074.R58).
    Unmaximize,
    /// Super and R, which takes a window out of its slot or maximized state
    /// (MIKSPEC-0110.R7).
    Restore,
    /// The end of the fullscreen state of a window that holds no slot
    /// (MIKSPEC-0074.R67).
    LeaveFullscreen,
    /// The tear of a window that holds a slot (MIKSPEC-0110.R25).
    Tear,
    /// The start of a move of a maximized window (MIKSPEC-0074.R58).
    MoveStart,
}

/// A probe of a window: the case, the slot that the window held, when the
/// case came, the serial of the configure, once it is sent, and whether the
/// client acknowledged it.
///
/// The 100 milliseconds run from the moment of the case, so that a client
/// that does not commit cannot keep the window as it is (MIKSPEC-0074.R70).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Probe {
    case: Case,
    slot: Option<Slot>,
    started: u64,
    serial: Option<u32>,
    acked: bool,
}

impl Probe {
    /// The client acknowledged the configure with `serial`. Only the probe
    /// itself counts: a later configure may have given the window states
    /// again, so that what the client draws next is not its own size.
    pub(super) fn acknowledge(&mut self, serial: u32) {
        if self.serial == Some(serial) {
            self.acked = true;
        }
    }
}

impl Server {
    /// Whether the window of `surface` has no frame in which it was free and
    /// no size decided for the rule that goes on.
    pub(super) fn free_size_missing(&self, surface: SurfaceId) -> bool {
        let none = self
            .with_window(surface, |w| w.place.free().is_none())
            .unwrap_or(false);
        let decided = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .is_none_or(|x| x.free_size.is_some());
        none && !decided
    }

    /// Starts the probe of `case` for the window of `surface` and says
    /// whether it is outstanding. A request while one is outstanding changes
    /// nothing, and a probe that the window's state has outgrown is dropped
    /// first (MIKSPEC-0074.R70).
    pub(super) fn start_probe(&mut self, surface: SurfaceId, case: Case) -> bool {
        // Only a request of the same case changes nothing: another case, or a
        // state that has changed, replaces the probe that is out.
        let out = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .and_then(|x| x.probe);
        if out.is_some_and(|p| p.case == case) && !self.probe_outgrown(surface) {
            return true;
        }
        self.drop_probe(surface);
        let slot = self.with_window(surface, |w| w.place.slot()).flatten();
        let now = self.clock();
        let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) else {
            return false;
        };
        xdg.probe = Some(Probe {
            case,
            slot,
            started: now,
            serial: None,
            acked: false,
        });

        // A probe goes out after the client has committed, when a configure
        // is outstanding (MIKSPEC-0074.R30).
        if xdg.outstanding.is_none() {
            self.send_probe(surface);
            // A window that cannot be asked gets the fallback size at once.
            if self.probe_waits(surface) {
                self.finish_probe(surface, None);
            }
        }
        true
    }

    /// Sends the probe of `surface` and makes it the outstanding configure.
    pub(super) fn send_probe(&mut self, surface: SurfaceId) {
        let Some(serial) = self.configure_probe(surface) else {
            return;
        };
        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.outstanding = Some(serial);
            xdg.acked = false;
            xdg.latest = None;
            if let Some(probe) = xdg.probe.as_mut() {
                probe.serial = Some(serial);
            }
        }
    }

    /// Sends the probe of `surface` that waited for a commit, unless the
    /// window has changed since by another rule, which drops it.
    pub(super) fn send_waiting_probe(&mut self, surface: SurfaceId) {
        let late = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .and_then(|x| x.probe)
            .is_some_and(|p| p.started + WAIT <= self.clock());
        if self.probe_outgrown(surface) {
            self.drop_probe(surface);
        } else if late {
            // The wait ended before the commit came: the probe is not sent.
            self.finish_probe(surface, None);
        } else {
            self.send_probe(surface);
        }
    }

    /// Whether the probe of `surface` waits to be sent.
    pub(super) fn probe_waits(&self, surface: SurfaceId) -> bool {
        self.surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .and_then(|x| x.probe)
            .is_some_and(|p| p.serial.is_none())
    }

    /// The client of `surface` committed: the first commit with a buffer
    /// after it acknowledged the probe answers it (MIKSPEC-0074.R70).
    pub(super) fn probe_committed(&mut self, surface: SurfaceId) {
        let Some(s) = self.surfaces.get(&surface) else {
            return;
        };
        let Some(xdg) = s.xdg.as_ref() else {
            return;
        };
        let Some(probe) = xdg.probe else {
            return;
        };
        let Some(buffer) = s.brought.filter(|_| probe.acked) else {
            return;
        };
        // The size of the buffer that the commit brought, which is not the
        // current one while it waits for an acquire point.
        let size = match xdg.geometry {
            Some(geometry) => (geometry.width, geometry.height),
            None => self.extent_of(s, buffer),
        };
        self.finish_probe(surface, Some(size));
    }

    /// Ends the probes that have gone unanswered for 100 milliseconds, with
    /// the fallback size.
    pub fn expire_probes(&mut self) {
        let now = self.clock();
        let due: Vec<SurfaceId> = self
            .surfaces
            .iter()
            .filter(|(_, s)| {
                s.xdg
                    .as_ref()
                    .and_then(|x| x.probe)
                    .is_some_and(|p| p.started + WAIT <= now)
            })
            .map(|(&id, _)| id)
            .collect();
        for id in due {
            self.finish_probe(id, None);
        }
    }

    /// When, in milliseconds of the monotonic clock, the first probe that
    /// is waiting for an answer is given up, if one is.
    pub fn next_probe_deadline(&self) -> Option<u64> {
        self.surfaces
            .values()
            .filter_map(|s| s.xdg.as_ref())
            .filter_map(|x| x.probe)
            .map(|p| p.started + WAIT)
            .min()
    }

    /// Ends the probe of `surface` with `answer`, the size that its client
    /// chose, or with none for the fallback, and does the rule that sent it
    /// again, which then has a size to give.
    fn finish_probe(&mut self, surface: SurfaceId, answer: Option<(i32, i32)>) {
        if self.probe_outgrown(surface) {
            self.drop_probe(surface);
            return;
        }
        let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) else {
            return;
        };
        let Some(probe) = xdg.probe.take() else {
            return;
        };
        let size = answer.map(|size| self.fit_size(surface, size));
        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.free_size = Some(size);
        }

        match probe.case {
            Case::Unmaximize => {
                self.unmaximize_window(surface);
            }
            Case::Restore => {
                self.restore_window(surface);
            }
            Case::LeaveFullscreen => self.leave_fullscreen(surface),
            Case::Tear => self.answer_in_move(surface, size, true),
            Case::MoveStart => self.answer_in_move(surface, size, false),
        }
        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.free_size = None;
        }
    }

    /// Whether the state or the slot of the window of `surface` is no longer
    /// what it was when its probe was sent, by another rule.
    pub(super) fn probe_outgrown(&self, surface: SurfaceId) -> bool {
        let Some(xdg) = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref()) else {
            return false;
        };
        let Some(probe) = xdg.probe else {
            return false;
        };
        let slot = self.with_window(surface, |w| w.place.slot()).flatten();
        if xdg.minimized {
            return true;
        }
        let moving = self.pointer.moving().is_some_and(|m| m.surface == surface);
        let state = match probe.case {
            Case::Unmaximize => xdg.maximized && !xdg.fullscreen,
            Case::Restore => xdg.maximized || probe.slot.is_some(),
            Case::LeaveFullscreen => xdg.fullscreen,
            Case::Tear | Case::MoveStart => moving && !xdg.fullscreen,
        };
        !state || slot != probe.slot
    }

    /// The move of the window of `surface` ends: a probe of its tear or of
    /// the start of its move ends with it, its answer is ignored, and its
    /// client is told the size of the frame that the window has
    /// (MIKSPEC-0074.R70).
    pub(super) fn end_move_probe(&mut self, surface: SurfaceId, release_sent: bool) {
        let moving_case = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .and_then(|x| x.probe)
            .is_some_and(|p| matches!(p.case, Case::Tear | Case::MoveStart));
        if !moving_case {
            return;
        }
        // The release may have sent the configure of its frame already: it
        // is the one configure that the end of the move sends.
        self.drop_probe(surface);
        if !release_sent {
            self.send_final_size(surface);
        }
    }

    /// The serial of the last configure sent to the toplevel of `surface`
    /// that its client has not acknowledged yet, if there is one.
    pub(super) fn last_sent(&self, surface: SurfaceId) -> Option<u32> {
        let xdg = self.surfaces.get(&surface)?.xdg.as_ref()?;
        xdg.sent.last().copied()
    }

    /// The state of the window of `surface` changes by another rule, which
    /// sends its own configure: a probe of a restore or of the end of
    /// fullscreen is dropped at once (MIKSPEC-0074.R70).
    pub(super) fn forget_restore_probe(&mut self, surface: SurfaceId) {
        let restoring = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .and_then(|x| x.probe)
            .is_some_and(|p| !matches!(p.case, Case::Tear | Case::MoveStart));
        if restoring {
            self.drop_probe(surface);
        }
    }

    /// A move or a resize of the window of `surface` starts: a probe that
    /// waits for a restore or the end of fullscreen is dropped, and the
    /// window has what the move or the resize gives it (MIKSPEC-0074.R70).
    pub(super) fn drop_restore_probe(&mut self, surface: SurfaceId) {
        let restoring = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .and_then(|x| x.probe)
            .is_some_and(|p| !matches!(p.case, Case::Tear | Case::MoveStart));
        if restoring {
            self.end_probe(surface);
        }
    }

    /// Drops the probe of `surface`, which went out or not, and tells the
    /// client the state and the frame that its window has, when the window
    /// keeps them (MIKSPEC-0074.R70).
    pub(super) fn end_probe(&mut self, surface: SurfaceId) {
        let out = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .is_some_and(|x| x.probe.is_some());
        if out {
            self.drop_probe(surface);
            self.send_final_size(surface);
        }
    }

    pub(super) fn drop_probe(&mut self, surface: SurfaceId) {
        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.probe = None;
        }
    }
}
