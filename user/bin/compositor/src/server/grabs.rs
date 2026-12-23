//! Moving windows with the pointer (MIKSPEC-0110.R28): by dragging with the
//! primary button while Super is held, and through `xdg_toplevel.move`. While
//! a window is moved, the pointer moves it and its client gets no pointer
//! events, and the compositor keeps at least 32 pixels of the window's top
//! edge inside the work area.

use super::picker::slot_intent;
use super::picking::Hit;
use super::probe::Case;
use super::seat::Grab;
use super::solve::{Intent, Want};
use super::tiles::{Target, target_at};
use super::windows::{Placement, Window};
use super::{ClientId, Role, Server, SurfaceId};
use crate::server::Rect;

/// The evdev codes of the Super keys and the primary button.
const KEY_LEFTMETA: u32 = 125;
const KEY_RIGHTMETA: u32 = 126;
pub(super) const BTN_LEFT: u32 = 0x110;
pub(super) const BTN_RIGHT: u32 = 0x111;

/// The edges of a window that a resize moves, as xdg_toplevel's resize
/// edges name them.
pub(super) const TOP: u32 = 1;
pub(super) const BOTTOM: u32 = 2;
pub(super) const LEFT: u32 = 4;
pub(super) const RIGHT: u32 = 8;

/// How far outside and inside the edges of a frame, and how far along each
/// edge from a corner, a resize starts (MIKSPEC-0074.R41).
const OUTSIDE: i32 = 12;
pub(super) const INSIDE: i32 = 6;

/// How far in a straight line a window of a tile group that is moved must
/// go from where the move started to be torn, in logical pixels
/// (MIKSPEC-0110.R25).
const TEAR: i64 = 96;
const CORNER: i32 = 24;

/// A window that the pointer moves, where the pointer holds it, and the
/// button whose release ends the move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Move {
    pub surface: SurfaceId,
    offset: (i32, i32),
    pub button: u32,
    /// Where the pointer was when the move started, from which a window of a
    /// tile group is torn at 96 pixels (MIKSPEC-0110.R25).
    from: (i32, i32),
    /// Where the upper left corner of the frame of the window was when the
    /// move started (MIKSPEC-0110.R27).
    pub(super) began: (i32, i32),
    /// Whether the window has been torn: from the moment that the pointer
    /// was 96 pixels from `from` until the move ends (MIKSPEC-0110.R25).
    torn: bool,
    /// How the window was placed when the move began, when it was maximized
    /// then and was restored for the move (MIKSPEC-0110.R22).
    maximized_from: Option<Placement>,
}

impl Server {
    /// Whether a Super key is held.
    pub(super) fn super_held(&self) -> bool {
        self.keyboard_pressed(KEY_LEFTMETA) || self.keyboard_pressed(KEY_RIGHTMETA)
    }

    /// Starts moving the window of `surface` with the pointer, which holds
    /// it where it is now, until `button` is released. The client of the
    /// window gets `leave`, and no more pointer events.
    pub(super) fn start_move(&mut self, surface: SurfaceId, button: u32) {
        // A fullscreen window is not moved by the user, and nothing changes:
        // not another grab, not a probe of the window (MIKSPEC-0110.R17).
        let fullscreen = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .is_some_and(|x| x.fullscreen);
        if fullscreen {
            return;
        }

        self.end_grabs();
        self.drop_restore_probe(surface);
        let Some(xdg) = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref()) else {
            return self.start_move_of_frame(surface, button);
        };

        // A maximized window is restored, with the pointer at the same
        // relative horizontal place in it, and a snapped one keeps its frame
        // and its size and moves with the pointer (MIKSPEC-0074.R58).
        let was_maximized = xdg.maximized;
        let placed = self.with_window(surface, |w| w.place);
        let asks = was_maximized && self.restore_maximized_for_move(surface);
        self.start_move_of_frame(surface, button);
        if was_maximized && self.pointer.moving().is_some_and(|m| m.surface == surface) {
            self.mark_restored_for_grab(surface);
            if let Some(Grab::Move(m)) = self.pointer.grab.as_mut() {
                m.maximized_from = placed;
            }
        }
        // The probe goes out once the window is moved, so that its answer
        // finds the move (MIKSPEC-0074.R70).
        if asks {
            self.start_probe(surface, Case::MoveStart);
        }
    }

    fn start_move_of_frame(&mut self, surface: SurfaceId, button: u32) {
        let Some(window) = self.windows().into_iter().find(|w| w.surface == surface) else {
            return;
        };
        let offset = (
            (self.pointer.x as i32).saturating_sub(window.frame.x),
            (self.pointer.y as i32).saturating_sub(window.frame.y),
        );

        self.pointer.grab = Some(Grab::Move(Move {
            surface,
            offset,
            button,
            from: (self.pointer.x as i32, self.pointer.y as i32),
            began: (window.frame.x, window.frame.y),
            torn: false,
            maximized_from: None,
        }));
        self.leave_pointer_focus();
    }

    /// Restores the maximized window of `surface` as `unmaximize_now` says,
    /// moved so that the pointer is at the same relative place in its frame
    /// as it was in the maximized one (MIKSPEC-0074.R58, MIKSPEC-0110.R28). It says
    /// whether the window has no frame in which it was free, so that the
    /// client is asked for its size (MIKSPEC-0074.R70).
    fn restore_maximized_for_move(&mut self, surface: SurfaceId) -> bool {
        let frame = |server: &Self| {
            server
                .windows()
                .into_iter()
                .find(|w| w.surface == surface)
                .map(|w| w.frame)
        };
        let Some(from) = frame(self) else {
            return false;
        };
        let slot = self.with_window(surface, |w| w.place.slot()).flatten();
        let asks = slot.is_none() && self.free_size_missing(surface);
        // A window with no frame in which it was free is asked for its size
        // and gets the fallback frame without a configure for it
        // (MIKSPEC-0074.R70).
        if !self.unmaximize_with(surface, !asks) {
            return false;
        }
        let Some(now) = frame(self) else {
            return false;
        };

        let along = i64::from(self.pointer.x as i32) - i64::from(from.x);
        let x = i64::from(self.pointer.x as i32)
            - along * i64::from(now.width) / i64::from(from.width.max(1));
        let x = x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        // (MIKSPEC-0110.R28, MIKSPEC-0074.R70) A window that was free keeps
        // the fraction of the height; one with no frame in which it was free
        // keeps the pointer's distance from the top edge, at most the height
        // less one pixel.
        let pointer_y = self.pointer.y as i32;
        let down = if asks {
            (pointer_y - from.y).clamp(0, (now.height - 1).max(0))
        } else {
            let down = i64::from(pointer_y - from.y) * i64::from(now.height)
                / i64::from(from.height.max(1));
            down.clamp(0, i64::from((now.height - 1).max(0))) as i32
        };
        let y = pointer_y - down;
        self.set_frame(surface, Rect { x, y, ..now });
        asks
    }

    /// Ends the move or the resize that goes on, if one does. The client of
    /// a window that was resized is told its final size at once
    /// (MIKSPEC-0074.R30).
    pub(super) fn end_grabs(&mut self) {
        self.finish_grab();
    }

    /// Ends the grab that the pointer holds, whichever it is, without the
    /// effect of the release of its button: a moved window is not snapped,
    /// and the clients of the windows that a resize or a handle resized are
    /// told their final sizes at once (MIKSPEC-0074.R30).
    pub(super) fn finish_grab(&mut self) {
        match self.pointer.grab.take() {
            Some(Grab::Resize(resize)) => {
                if let Some(xdg) = self
                    .surfaces
                    .get_mut(&resize.surface)
                    .and_then(|s| s.xdg.as_mut())
                {
                    xdg.resizing = false;
                }
                self.send_final_size(resize.surface);
                // The windows beside it that the lines moved get theirs too.
                if let Some(tiled) = resize.tiled {
                    self.end_resizing_of(tiled.group);
                }
            }
            Some(Grab::Handle(handle)) => self.end_resizing_of(handle.group),
            // A move that ends without a release: a torn window of a slot
            // goes back to it (MIKSPEC-0110.R25).
            Some(Grab::Move(moving)) => self.cancel_move(moving),
            None => {}
        }
        self.release_held_key_resizes();
        self.release_held_maximize();
    }

    /// The intent of the target at `point` for the window that `moving`
    /// moves: the snap target if there is one, else the swap target under the
    /// point (MIKSPEC-0110.R27, MIKSPEC-0110.R21, MIKSPEC-0110.R22).
    pub(super) fn target_intent(&self, moving: &Move, point: (i32, i32)) -> Option<Intent> {
        // Over the picker the slot is the target, and no other one is
        // (MIKSPEC-0110.R29).
        match self.picker_hit(moving.surface) {
            Hit::Slot(arrangement, slot) => return slot_intent(arrangement, slot),
            Hit::Panel => return None,
            Hit::Outside => {}
        }
        let screen = self.screen.unwrap_or((0, 0));
        let Some(target) = target_at(point, screen) else {
            return self.swap_intent(moving, point);
        };
        match target {
            Target::Place(cells) => Some(Intent::Place(Want::quarters(cells))),
            Target::Top => Some(Intent::Maximize),
        }
    }

    /// A move ends without a release, because its pointer went away: the
    /// window is where it is and snaps to nothing, so that a window that was
    /// not torn is in its slot and a torn one floats (MIKSPEC-0074.R31,
    /// MIKSPEC-0110.R25), and the probe of its tear ends (MIKSPEC-0074.R70).
    fn cancel_move(&mut self, moving: Move) {
        self.end_in_place(moving.surface, moving.torn);
        self.end_move_probe(moving.surface, false);
    }

    /// Escape ends the pointer move that goes on, and says whether one did:
    /// the window has the frame, the slot and the group that it had when the
    /// move began, and the request kept for it is handled as for a move that
    /// ends without a release; a window that the move restored from
    /// maximized is maximized again in the form it had, and the request kept
    /// for it is discarded (MIKSPEC-0110.R22, MIKSPEC-0110.R30).
    pub(super) fn cancel_pointer_move(&mut self) -> bool {
        let Some(moving) = self.pointer.moving() else {
            return false;
        };
        self.pointer.grab = None;
        match moving.maximized_from {
            Some(placed) => self.maximize_again(moving, placed),
            None => self.put_back(moving),
        }
        self.end_move_probe(moving.surface, false);
        self.finish_cancel()
    }

    /// Gives the window that `moving` moved what it had when the move began:
    /// a window of a slot is fitted to it, torn or not, and a floating one
    /// goes back to where it began.
    fn put_back(&mut self, moving: Move) {
        let frame = self
            .windows()
            .into_iter()
            .find(|w| w.surface == moving.surface)
            .map(|w| w.frame);
        let slotted = self.with_window(moving.surface, |w| w.place.slot().is_some());
        if slotted == Some(true) {
            self.end_in_place(moving.surface, false);
        } else if let Some(frame) = frame {
            let (x, y) = moving.began;
            self.set_frame(moving.surface, Rect { x, y, ..frame });
        }
    }

    /// The end of a cancelled move: the picker is looked at again and the
    /// requests kept for the windows that nothing holds any more are handled.
    fn finish_cancel(&mut self) -> bool {
        self.update_picker();
        self.release_held_grab_requests();
        true
    }

    /// Maximizes the window of `moving` again after Escape ended the move
    /// that restored it: `placed` is its placement from before the move, a
    /// slot is kept, and a free window gets its free placement back. When
    /// the maximize is refused, `put_back` runs
    /// (MIKSPEC-0110.R22, MIKSPEC-0110.R30).
    fn maximize_again(&mut self, moving: Move, placed: Placement) {
        let surface = moving.surface;
        if placed.slot().is_none() {
            self.with_window(surface, |w| w.place = placed);
        }
        self.maximize_window(surface);
        // A maximize that the window's limits refuse leaves the window
        // where the move dropped it: it goes back to where the move began.
        let maximized = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .is_some_and(|x| x.maximized);
        if !maximized {
            self.put_back(moving);
        }
    }

    /// Whether the pointer holds a window that it moves or resizes, or a
    /// handle.
    pub(super) fn grabbing(&self) -> bool {
        self.pointer.grab.is_some()
    }

    /// Puts the window that moves where the pointer holds it, kept in the
    /// work area, and says whether a window moves.
    pub(super) fn move_with_pointer(&mut self) -> bool {
        let Some(moving) = self.pointer.moving() else {
            return false;
        };

        let Some(window) = self
            .windows()
            .into_iter()
            .find(|w| w.surface == moving.surface)
        else {
            self.pointer.grab = None;
            self.end_move_probe(moving.surface, false);
            return false;
        };

        // The anchor is the one that the move has now: the tear gives a
        // window another size, and the anchor follows it.
        let (moving, _) = self.tear_at_distance(moving, window);
        let pointer = (self.pointer.x as i32, self.pointer.y as i32);
        let (x, y) = clamp_to_anchor(pointer, moving.offset, self.work_area());
        self.move_window(moving.surface, x, y);
        true
    }

    /// Tears the window that `moving` moves when the pointer is 96 pixels
    /// from where the move started, and keeps it torn until the move ends.
    /// A window that holds a slot then gets the size of its frame when it
    /// was last free, with the pointer at the same relative place in it
    /// (MIKSPEC-0110.R25). It says the move and the frame of the window.
    fn tear_at_distance(&mut self, moving: Move, window: Window) -> (Move, Rect) {
        let (px, py) = (self.pointer.x as i32, self.pointer.y as i32);
        let (dx, dy) = (i64::from(px - moving.from.0), i64::from(py - moving.from.1));
        if moving.torn || dx * dx + dy * dy < TEAR * TEAR {
            return (moving, window.frame);
        }

        let moving = Move {
            torn: true,
            ..moving
        };
        let free = window.place.slot().and_then(|_| {
            window
                .place
                .free()
                .or_else(|| self.fallback_frame(moving.surface))
        });
        self.pointer.grab = Some(Grab::Move(moving));
        let Some(free) = free else {
            return (moving, window.frame);
        };
        // A window with no frame in which it was free is asked first, and
        // gets the fallback frame without a configure for it: its client is
        // told the size that the answer or the end of the wait gives
        // (MIKSPEC-0074.R70).
        let asks = window.place.free().is_none();
        let taken = self.take_free_size(moving, window.frame, free, true, !asks);
        if asks {
            self.start_probe(moving.surface, Case::Tear);
        }
        taken
    }

    /// The client of the window of `surface`, which is moved, answered the
    /// probe that its tear or the start of its move sent: the window gets
    /// the size, with the pointer at the same relative place in it
    /// (MIKSPEC-0074.R70, MIKSPEC-0110.R28).
    pub(super) fn answer_in_move(
        &mut self,
        surface: SurfaceId,
        size: Option<(i32, i32)>,
        scale_y: bool,
    ) {
        let Some(size) = size else {
            // Nothing came: the client is told the fallback size.
            self.send_final_size(surface);
            return;
        };
        let moving = self.pointer.moving().filter(|m| m.surface == surface);
        let window = self.windows().into_iter().find(|w| w.surface == surface);
        if let (Some(moving), Some(window)) = (moving, window) {
            let free = Rect {
                width: size.0,
                height: size.1,
                ..window.frame
            };
            self.take_free_size(moving, window.frame, free, scale_y, true);
        }
    }

    /// Gives the window that `moving` moves the size of `free`, with the
    /// pointer at the same relative place in it as in its frame `from`, and
    /// asks its client for the size (MIKSPEC-0110.R25).
    fn take_free_size(
        &mut self,
        mut moving: Move,
        from: Rect,
        free: Rect,
        scale_y: bool,
        configure: bool,
    ) -> (Move, Rect) {
        let (px, py) = (self.pointer.x as i32, self.pointer.y as i32);
        let scaled = scaled_offset(moving.offset, from, free);

        // The start of a move of a window with no frame in which it was free
        // keeps the distance from the top edge, at most the height less one
        // pixel; see `restore_maximized_for_move` for the reading chosen
        // between MIKSPEC-0110.R28 and MIKSPEC-0074.R70.
        let down = if scale_y {
            scaled.1
        } else {
            moving.offset.1.min(free.height - 1).max(0)
        };
        moving.offset = (scaled.0, down);

        let frame = Rect {
            x: px - moving.offset.0,
            y: py - moving.offset.1,
            ..free
        };
        self.pointer.grab = Some(Grab::Move(moving));
        self.set_frame(moving.surface, frame);
        if configure {
            self.ask_size(moving.surface, (frame.width, frame.height));
        }
        (moving, frame)
    }

    /// Ends the move of a window when `button` is the button that moved it,
    /// and says whether it did.
    pub(super) fn end_move(&mut self, button: u32) -> bool {
        let Some(moving) = self.pointer.moving().filter(|m| m.button == button) else {
            return false;
        };
        self.update_picker();
        self.pointer.grab = None;
        let sent_before = self.last_sent(moving.surface);
        // A window released at a snap target of the output is snapped or
        // maximized (MIKSPEC-0110.R21).
        let point = (self.pointer.x as i32, self.pointer.y as i32);
        let placed = self
            .target_intent(&moving, point)
            .is_some_and(|intent| self.apply_intent(moving.surface, intent));
        // A target that gives no placement leaves a window that was not torn
        // in its slot, and a torn one floats (MIKSPEC-0110.R25).
        if placed {
            self.discard_held_maximize(moving.surface);
        } else {
            self.end_in_place(moving.surface, moving.torn);
        }
        self.end_move_probe(
            moving.surface,
            sent_before != self.last_sent(moving.surface),
        );
        self.release_held_grab_requests();
        self.update_picker();
        true
    }

    /// Gives the windows that a keyboard resize held their final sizes and
    /// handles the maximize requests kept while a grab went on.
    fn release_held_grab_requests(&mut self) {
        self.release_held_key_resizes();
        self.release_held_maximize();
    }

    /// `xdg_toplevel.move` of the toplevel `surface` of `client`, after the
    /// press with `serial`: it starts the move when the client got that
    /// press, a button is held and the pointer is in that window.
    pub(super) fn request_move(&mut self, client: ClientId, surface: SurfaceId, serial: u32) {
        if self.grabbing() {
            return;
        }
        let pressed = self.activation.got_press(client, serial);

        let button = self.button_held();
        let in_window = self.pointer_in(surface);
        let toplevel = self.surfaces.get(&surface).map(|s| s.role) == Some(Role::Toplevel);
        if let (true, Some(button), true, true) = (pressed, button, in_window, toplevel) {
            self.start_move(surface, button);
        }
    }
}

/// Where the pointer holds a window of the size `to`, which held it at
/// `offset` in a frame of the size of `from`, keeping its relative place.
fn scaled_offset(offset: (i32, i32), from: Rect, to: Rect) -> (i32, i32) {
    let scaled = |along: i32, from: i32, to: i32| {
        (i64::from(along) * i64::from(to) / i64::from(from.max(1))) as i32
    };
    (
        scaled(offset.0, from.width, to.width),
        scaled(offset.1, from.height, to.height),
    )
}

/// Where the window goes when the pointer is at `pointer` and holds it at
/// `anchor` from its origin: on each axis the position that puts the pointer
/// there, but not so far that the anchor leaves the work area `area`, so that
/// the window stops along an axis at the boundary and still moves along the
/// other one (MIKSPEC-0110.R28). Without a work area, as before an output is
/// set, nothing is clamped.
fn clamp_to_anchor(pointer: (i32, i32), anchor: (i32, i32), area: Rect) -> (i32, i32) {
    if area.width <= 0 || area.height <= 0 {
        return (pointer.0 - anchor.0, pointer.1 - anchor.1);
    }
    let on_axis = |at: i32, held: i32, low: i32, length: i32| {
        let (at, held) = (i64::from(at), i64::from(held));
        let (low, high) = (i64::from(low), i64::from(low) + i64::from(length));
        (at - held).clamp(low - held, high - held) as i32
    };
    (
        on_axis(pointer.0, anchor.0, area.x, area.width),
        on_axis(pointer.1, anchor.1, area.y, area.height),
    )
}

/// The frame that a resize of `start` by `edges` gives when the pointer
/// moved by `(dx, dy)`, the size within `min` and `max` (0 for none) and
/// at least one pixel (MIKSPEC-0074.R41).
pub(super) fn resize_frame(
    start: Rect,
    edges: u32,
    (dx, dy): (i32, i32),
    min: (i32, i32),
    max: (i32, i32),
) -> Rect {
    let width = if edges & RIGHT != 0 {
        i64::from(start.width) + i64::from(dx)
    } else if edges & LEFT != 0 {
        i64::from(start.width) - i64::from(dx)
    } else {
        i64::from(start.width)
    };

    let height = if edges & BOTTOM != 0 {
        i64::from(start.height) + i64::from(dy)
    } else if edges & TOP != 0 {
        i64::from(start.height) - i64::from(dy)
    } else {
        i64::from(start.height)
    };

    let fit = |size: i64, min: i32, max: i32| {
        let upper = if max > 0 {
            i64::from(max)
        } else {
            i64::from(i32::MAX)
        };
        let lower = i64::from(min.max(1)).min(upper);
        size.clamp(lower, upper) as i32
    };

    let (width, height) = (fit(width, min.0, max.0), fit(height, min.1, max.1));
    // The edge that does not move stays where it was.
    let x = if edges & LEFT != 0 && edges & RIGHT == 0 {
        i64::from(start.x) + i64::from(start.width) - i64::from(width)
    } else {
        i64::from(start.x)
    };

    let y = if edges & TOP != 0 && edges & BOTTOM == 0 {
        i64::from(start.y) + i64::from(start.height) - i64::from(height)
    } else {
        i64::from(start.y)
    };
    Rect {
        x: x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        y: y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        width,
        height,
    }
}

/// The edges that the corner of `frame` nearest to `point` names, for a
/// resize with Super and the secondary button.
pub(super) fn nearest_corner(frame: Rect, (x, y): (i32, i32)) -> u32 {
    let horizontal = if i64::from(x) * 2 < 2 * i64::from(frame.x) + i64::from(frame.width) {
        LEFT
    } else {
        RIGHT
    };

    let vertical = if i64::from(y) * 2 < 2 * i64::from(frame.y) + i64::from(frame.height) {
        TOP
    } else {
        BOTTOM
    };
    horizontal | vertical
}

/// The edges that a press at `point` starts to resize when it is in the area
/// around `frame`: 12 pixels outside each edge and `inside` pixels inside it,
/// and a corner within 24 pixels along an edge from the corner; None beyond
/// the area, and where the point is inside the frame but deeper than `inside`
/// (MIKSPEC-0074.R41).
pub(super) fn band_edges(frame: Rect, (x, y): (i32, i32), inside: i32) -> Option<u32> {
    let (x, y) = (i64::from(x), i64::from(y));
    let (left, top) = (i64::from(frame.x), i64::from(frame.y));
    let (right, bottom) = (left + i64::from(frame.width), top + i64::from(frame.height));
    let (outside, inside) = (i64::from(OUTSIDE), i64::from(inside));
    if x < left - outside || x >= right + outside || y < top - outside || y >= bottom + outside {
        return None;
    }

    let mut edges = 0;
    if x < left + inside {
        edges |= LEFT;
    } else if x >= right - inside {
        edges |= RIGHT;
    }

    if y < top + inside {
        edges |= TOP;
    } else if y >= bottom - inside {
        edges |= BOTTOM;
    }
    if edges == 0 {
        return None;
    }
    // Along an edge, within 24 pixels of a corner it is the corner's.
    let corner = i64::from(CORNER);

    if edges & (LEFT | RIGHT) != 0 && edges & (TOP | BOTTOM) == 0 {
        if y < top + corner {
            edges |= TOP;
        } else if y >= bottom - corner {
            edges |= BOTTOM;
        }
    }

    if edges & (TOP | BOTTOM) != 0 && edges & (LEFT | RIGHT) == 0 {
        if x < left + corner {
            edges |= LEFT;
        } else if x >= right - corner {
            edges |= RIGHT;
        }
    }
    Some(edges)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_resize_moves_the_edges_it_names_within_the_sizes_of_the_client() {
        let start = rect(100, 100, 400, 300);
        let free = (0, 0);
        // The right and bottom edges follow the pointer.
        assert_eq!(
            resize_frame(start, RIGHT | BOTTOM, (50, -20), free, free),
            rect(100, 100, 450, 280)
        );

        // The left and top edges move the corner, the others stay.
        assert_eq!(
            resize_frame(start, LEFT | TOP, (30, 40), free, free),
            rect(130, 140, 370, 260)
        );
        // A side only changes one size.
        assert_eq!(
            resize_frame(start, RIGHT, (50, 999), free, free),
            rect(100, 100, 450, 300)
        );

        // The client's sizes bound it, and the fixed edge stays put.
        assert_eq!(
            resize_frame(start, LEFT, (-500, 0), free, (600, 0)),
            rect(-100, 100, 600, 300)
        );
        assert_eq!(
            resize_frame(start, LEFT, (390, 0), (100, 50), free),
            rect(400, 100, 100, 300)
        );

        // Never below one pixel, even beyond the opposite edge.
        assert_eq!(
            resize_frame(start, RIGHT, (-5000, 0), free, free),
            rect(100, 100, 1, 300)
        );
    }

    #[test]
    fn the_nearest_corner_is_chosen_by_the_halves_of_the_frame() {
        let frame = rect(0, 0, 100, 60);
        assert_eq!(nearest_corner(frame, (10, 10)), LEFT | TOP);
        assert_eq!(nearest_corner(frame, (90, 10)), RIGHT | TOP);
        assert_eq!(nearest_corner(frame, (10, 50)), LEFT | BOTTOM);
        assert_eq!(nearest_corner(frame, (90, 50)), RIGHT | BOTTOM);
    }

    #[test]
    fn a_resize_starts_in_the_area_around_and_inside_the_frame() {
        let frame = rect(100, 100, 200, 150);
        // Outside: 12 pixels around the frame, with no part inside.
        assert_eq!(band_edges(frame, (88, 170), 0), Some(LEFT));
        assert_eq!(band_edges(frame, (87, 170), 0), None);
        assert_eq!(band_edges(frame, (300, 170), 0), Some(RIGHT));
        assert_eq!(band_edges(frame, (311, 170), 0), Some(RIGHT));
        assert_eq!(band_edges(frame, (312, 170), 0), None);
        assert_eq!(band_edges(frame, (200, 88), 0), Some(TOP));
        assert_eq!(band_edges(frame, (200, 250), 0), Some(BOTTOM));
        assert_eq!(band_edges(frame, (200, 261), 0), Some(BOTTOM));

        assert_eq!(band_edges(frame, (200, 262), 0), None);
        // Within 24 pixels along an edge of a corner, it is the corner's.
        assert_eq!(band_edges(frame, (95, 110), 0), Some(LEFT | TOP));
        assert_eq!(band_edges(frame, (95, 123), 0), Some(LEFT | TOP));
        assert_eq!(band_edges(frame, (95, 124), 0), Some(LEFT));
        assert_eq!(band_edges(frame, (123, 95), 0), Some(LEFT | TOP));
        assert_eq!(band_edges(frame, (305, 240), 0), Some(RIGHT | BOTTOM));
        assert_eq!(band_edges(frame, (290, 255), 0), Some(RIGHT | BOTTOM));
        assert_eq!(band_edges(frame, (95, 95), 0), Some(LEFT | TOP));
        // Inside the frame there is no part without an inner area.
        assert_eq!(band_edges(frame, (150, 150), 0), None);
        assert_eq!(band_edges(frame, (101, 170), 0), None);
    }

    #[test]
    fn a_resize_also_starts_6_pixels_inside_the_frame() {
        let frame = rect(100, 100, 200, 150);
        assert_eq!(band_edges(frame, (105, 170), INSIDE), Some(LEFT));
        assert_eq!(band_edges(frame, (106, 170), INSIDE), None);
        assert_eq!(band_edges(frame, (294, 170), INSIDE), Some(RIGHT));
        assert_eq!(band_edges(frame, (293, 170), INSIDE), None);
        assert_eq!(band_edges(frame, (200, 105), INSIDE), Some(TOP));
        assert_eq!(band_edges(frame, (200, 244), INSIDE), Some(BOTTOM));
        assert_eq!(band_edges(frame, (200, 243), INSIDE), None);
        // The inner part along an edge near a corner is the corner's.
        assert_eq!(band_edges(frame, (103, 110), INSIDE), Some(LEFT | TOP));
        assert_eq!(band_edges(frame, (297, 247), INSIDE), Some(RIGHT | BOTTOM));
        assert_eq!(band_edges(frame, (150, 150), INSIDE), None);
    }

    #[test]
    fn the_anchor_stays_in_the_work_area_on_each_axis_on_its_own() {
        // A work area with a panel above it: its edges are 0, 32, 1280, 800.
        let area = rect(0, 32, 1280, 768);
        let anchor = (30, 10);

        // Inside it the window follows the pointer.
        assert_eq!(clamp_to_anchor((400, 300), anchor, area), (370, 290));
        // At each edge the anchor may be on the edge itself, and the rest of
        // the window beyond it.
        assert_eq!(clamp_to_anchor((0, 300), anchor, area), (-30, 290));
        assert_eq!(clamp_to_anchor((1280, 300), anchor, area), (1250, 290));
        assert_eq!(clamp_to_anchor((400, 32), anchor, area), (370, 22));
        assert_eq!(clamp_to_anchor((400, 800), anchor, area), (370, 790));

        // Beyond an edge, as when the pointer is over the panel or past the
        // output, the window stops along that axis only.
        assert_eq!(clamp_to_anchor((-500, 300), anchor, area), (-30, 290));
        assert_eq!(clamp_to_anchor((5000, 300), anchor, area), (1250, 290));
        assert_eq!(clamp_to_anchor((400, 5), anchor, area), (370, 22));
        assert_eq!(clamp_to_anchor((-500, 5), anchor, area), (-30, 22));
        assert_eq!(clamp_to_anchor((5000, 5000), anchor, area), (1250, 790));
    }

    #[test]
    fn nothing_is_clamped_before_an_output_is_set() {
        let none = rect(0, 0, 0, 0);
        assert_eq!(clamp_to_anchor((400, 300), (30, 10), none), (370, 290));
        assert_eq!(clamp_to_anchor((-50, -50), (30, 10), none), (-80, -60));
    }
}
