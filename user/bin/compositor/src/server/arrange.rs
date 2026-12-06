//! Maximizing, snapping, restoring and minimizing windows with the
//! compositor's own commands (MIKSPEC-0074.R58, MIKSPEC-0110.R24): the
//! shortcuts of MIKSPEC-0110.R7 and dragging a window to an edge of the
//! output use them. A maximized or snapped window gives back the frame it had
//! before when it is restored.

use super::grid::Axis;
use super::probe::Case;
use super::solve::{self, Arrow};
use super::{Server, SurfaceId};

/// The evdev codes of the keys of the shortcuts (MIKSPEC-0110.R7).
const KEY_ESC: u32 = 1;
const KEY_TAB: u32 = 15;
/// The key at the place of the grave accent key of a US keyboard, whatever the
/// layout (MIKSPEC-0110.R7).
const KEY_GRAVE: u32 = 41;
const KEY_LEFTSHIFT: u32 = 42;
const KEY_RIGHTSHIFT: u32 = 54;
const KEY_LEFTMETA: u32 = 125;
const KEY_RIGHTMETA: u32 = 126;
const KEY_F4: u32 = 62;
const KEY_R: u32 = 19;
const KEY_F: u32 = 33;
const KEY_M: u32 = 50;

const KEY_UP: u32 = 103;
const KEY_LEFT: u32 = 105;
const KEY_RIGHT: u32 = 106;
const KEY_DOWN: u32 = 108;
const KEY_LEFTCTRL: u32 = 29;
const KEY_RIGHTCTRL: u32 = 97;
const KEY_LEFTALT: u32 = 56;
const KEY_RIGHTALT: u32 = 100;

/// The arrow that the key `key` is, if it is one.
fn arrow_of(key: u32) -> Option<Arrow> {
    match key {
        KEY_UP => Some(Arrow::Up),
        KEY_DOWN => Some(Arrow::Down),
        KEY_LEFT => Some(Arrow::Left),
        KEY_RIGHT => Some(Arrow::Right),
        _ => None,
    }
}

impl Server {
    /// Maximizes the window of `surface`: its client is asked for the work
    /// area's size, and the frame it had is kept to restore. A fullscreen
    /// window stays so.
    pub fn maximize_window(&mut self, surface: SurfaceId) {
        let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) else {
            return;
        };

        if xdg.fullscreen || xdg.maximized {
            return;
        }
        // A frame outside the window's limits changes nothing
        // (MIKSPEC-0110.R24).
        if !self.maximize_fits(surface) {
            return;
        }
        let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) else {
            return;
        };
        xdg.maximized = true;
        self.forget_restore_probe(surface);
        // The frame to restore is the one that the window layer keeps when it
        // sees the window maximized, and a window that holds a slot keeps it.
        self.configure_now(surface, None);
    }

    /// Whether the window of `surface` has a frame within its limits when
    /// it is maximized (MIKSPEC-0110.R24).
    pub(super) fn maximize_fits(&self, surface: SurfaceId) -> bool {
        solve::maximize(&self.solver_state(), surface).is_some()
    }

    /// Ends the group-local maximization of every other window of the group
    /// of `surface` when keyboard focus has moved to `surface`, so that
    /// those windows are in their regions again (MIKSPEC-0110.R24).
    pub(super) fn end_local_maximization_beside(&mut self, surface: SurfaceId) {
        let Some(slot) = self.with_window(surface, |w| w.place.slot()).flatten() else {
            return;
        };
        for other in self.windows.tiles.members(slot.group) {
            let covering = self
                .surfaces
                .get(&other)
                .and_then(|s| s.xdg.as_ref())
                .is_some_and(|x| x.maximized && !x.fullscreen);
            if other != surface && covering {
                self.unmaximize_now(other);
            }
        }
    }

    /// Ends the maximizing of the window of `surface`: it is in its slot
    /// again, with the frame of the slot, when it holds one, and otherwise it
    /// gets the frame that it had before, or, when it has none, its client
    /// chooses its size (MIKSPEC-0074.R58). It says whether the window was
    /// maximized.
    pub fn unmaximize_window(&mut self, surface: SurfaceId) -> bool {
        let maximized = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .is_some_and(|x| x.maximized && !x.fullscreen);
        let slot = self.with_window(surface, |w| w.place.slot()).flatten();
        if maximized && slot.is_none() && self.free_size_missing(surface) {
            return self.start_probe(surface, Case::Unmaximize);
        }
        self.unmaximize_now(surface)
    }

    /// As `unmaximize_window`, giving a window that has no frame in which it
    /// was free the fallback size at once, as the start of a move or a
    /// resize does (MIKSPEC-0074.R70).
    pub fn unmaximize_now(&mut self, surface: SurfaceId) -> bool {
        self.unmaximize_with(surface, true)
    }

    /// As `unmaximize_now`, and when `configure` is false without the
    /// configure for the frame, which goes out with the answer to the probe
    /// of the start of a move (MIKSPEC-0074.R70).
    pub fn unmaximize_with(&mut self, surface: SurfaceId, configure: bool) -> bool {
        let Some(xdg) = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref()) else {
            return false;
        };
        if !xdg.maximized || xdg.fullscreen {
            return false;
        }
        let min = xdg.min_size;

        // The frame is read while the window is still maximized: the window
        // layer gives a window that is not maximized its old place and
        // forgets the frame whenever it looks.
        let slot = self.with_window(surface, |w| w.place.slot()).flatten();
        let before = match slot {
            Some(_) => None,
            None => {
                // The fallback is read first: a pass of the window layer after
                // the frame is taken and before the state ends would take the
                // frame of the maximized window for one that it was free in.
                let fallback = self.fallback_frame(surface);
                self.take_restore(surface).or(fallback)
            }
        };
        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.maximized = false;
        }

        let frame = slot.and_then(|s| self.slot_frame(s, min)).or(before);
        match frame {
            Some(frame) => {
                self.set_frame(surface, frame);
                // The configure drops the maximized state: it goes out at once
                // (MIKSPEC-0074.R30).
                if configure {
                    self.configure_now(surface, Some((frame.width, frame.height)));
                }
            }
            None if configure => self.configure_now(surface, None),
            None => {}
        }
        true
    }

    /// Gives a maximized or snapped window the frame it had before, and
    /// says whether the window was one.
    pub fn restore_window(&mut self, surface: SurfaceId) -> bool {
        let maximized = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .is_some_and(|x| x.maximized);

        let snapped = self
            .with_window(surface, |w| w.place.slot().is_some())
            .unwrap_or(false);
        if !maximized && !snapped {
            return false;
        }
        if self.free_size_missing(surface) {
            return self.start_probe(surface, Case::Restore);
        }

        let fallback = self.fallback_frame(surface);
        // A size that the client chose, or the fallback, goes out at once
        // (MIKSPEC-0074.R70).
        let chosen = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .is_some_and(|x| x.free_size.is_some());
        let Some(before) = self.take_restore(surface).or(fallback) else {
            return false;
        };
        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.maximized = false;
        }
        self.unsnap(surface);
        self.set_frame(surface, before);

        // The configure drops the maximized state: it goes out at once
        // (MIKSPEC-0074.R30).
        if maximized || chosen {
            self.configure_now(surface, Some((before.width, before.height)));
        } else {
            self.ask_size(surface, (before.width, before.height));
        }
        true
    }

    /// Minimizes the window of `surface`.
    pub fn minimize_window(&mut self, surface: SurfaceId) {
        self.set_minimized(surface, true);
        // The keyboard moves on at once, not with the next pointer event.
        self.keep_keyboard_focus();
    }

    /// Whether an Alt key is held.
    fn alt_held(&self) -> bool {
        self.keyboard_pressed(KEY_LEFTALT) || self.keyboard_pressed(KEY_RIGHTALT)
    }

    /// Alt and Tab start the window switcher or move its selection, and so
    /// do Alt and the grave key, with the windows of one group; Shift goes
    /// backwards. It says whether `key` was one of them, which no client gets
    /// (MIKSPEC-0110.R7).
    fn switcher_shortcut(&mut self, key: u32) -> bool {
        let group = key == KEY_GRAVE;
        let ctrl = self.keyboard_pressed(KEY_LEFTCTRL) || self.keyboard_pressed(KEY_RIGHTCTRL);
        if (key != KEY_TAB && !group) || !self.alt_held() || ctrl {
            return false;
        }

        let backwards =
            self.keyboard_pressed(KEY_LEFTSHIFT) || self.keyboard_pressed(KEY_RIGHTSHIFT);
        self.switch_windows(backwards, group);
        self.keyboard.swallowed.insert(key);
        true
    }

    /// Handles the press or release of `key` as a shortcut of the compositor
    /// (MIKSPEC-0110.R7), and says whether it was one, which no client
    /// gets: Super and an arrow snap the focused window, Super and F maximize
    /// or restore it, Super and R restore it, Super and M minimize it or
    /// bring a minimized window back, and Alt and F4 ask it to close.
    pub(super) fn shortcut(&mut self, key: u32, pressed: bool) -> bool {
        // A client that inhibited them has the keys, and the release of a
        // key whose press was a shortcut is still not its own.
        if self.shortcuts_inhibited() {
            self.forget_pending();
            return !pressed && self.keyboard.swallowed.remove(&key);
        }

        // Alt let go ends the window switcher with its selection.
        if !pressed
            && (key == KEY_LEFTALT || key == KEY_RIGHTALT)
            && self.switching.is_open()
            && !self.alt_held()
        {
            self.end_switcher(true);
        }

        // A Super key alone asks for the start menu.
        if key == KEY_LEFTMETA || key == KEY_RIGHTMETA {
            self.super_pressed(pressed);
            return false;
        }

        if pressed {
            self.other_key_pressed();
        }
        if pressed && self.switching.is_open() && key == KEY_ESC {
            self.end_switcher(false);
            self.keyboard.swallowed.insert(key);
            return true;
        }

        if pressed && self.switcher_shortcut(key) {
            return true;
        }

        // Escape cancels the operation of the arrows, and is the keyboard's
        // again when none is pending (MIKSPEC-0110.R22).
        if pressed && key == KEY_ESC && self.cancel_pending() {
            self.keyboard.swallowed.insert(key);
            return true;
        }

        if !pressed {
            if let Some(arrow) = arrow_of(key) {
                self.arrow_released(arrow);
            }
            // The release of a key whose press was a shortcut is not a
            // client's either.
            return self.keyboard.swallowed.remove(&key);
        }
        let super_keys = self.super_held();
        let window = self.keyboard_focus();

        let handled = match key {
            KEY_UP | KEY_DOWN | KEY_LEFT | KEY_RIGHT
                if super_keys
                    && (self.keyboard_pressed(KEY_LEFTCTRL)
                        || self.keyboard_pressed(KEY_RIGHTCTRL)) =>
            {
                // Super, Ctrl and an arrow move a split of the group of the
                // focused window (MIKSPEC-0110.R25).
                if let Some(surface) = window {
                    let axis = match key {
                        KEY_LEFT | KEY_RIGHT => Axis::Vertical,
                        _ => Axis::Horizontal,
                    };
                    self.move_split(surface, axis, matches!(key, KEY_LEFT | KEY_UP));
                }
                true
            }

            KEY_UP | KEY_DOWN | KEY_LEFT | KEY_RIGHT
                if super_keys
                    && (self.keyboard_pressed(KEY_LEFTSHIFT)
                        || self.keyboard_pressed(KEY_RIGHTSHIFT)) =>
            {
                // Super, Shift and an arrow resize the focused window
                // (MIKSPEC-0110.R23).
                if let Some(surface) = window {
                    let arrow = match key {
                        KEY_UP => Arrow::Up,
                        KEY_DOWN => Arrow::Down,
                        KEY_LEFT => Arrow::Left,
                        _ => Arrow::Right,
                    };
                    self.resize_by_key(surface, arrow);
                }
                true
            }

            KEY_UP | KEY_DOWN | KEY_LEFT | KEY_RIGHT if super_keys => {
                // Nothing changes for a fullscreen window (MIKSPEC-0110.R7).
                let fullscreen = window.is_some_and(|w| {
                    self.surfaces
                        .get(&w)
                        .and_then(|s| s.xdg.as_ref())
                        .is_some_and(|x| x.fullscreen)
                });
                // The operation starts here and ends with the release of the
                // last arrow (MIKSPEC-0110.R22).
                if let Some(arrow) = arrow_of(key) {
                    self.arrow_pressed(window.filter(|_| !fullscreen), arrow);
                }
                true
            }

            KEY_F | KEY_R | KEY_M if super_keys => {
                match (key, window) {
                    // Super and F maximize the window, and restore it when it
                    // is maximized (MIKSPEC-0110.R7).
                    (KEY_F, Some(surface)) => {
                        let state = self
                            .surfaces
                            .get(&surface)
                            .and_then(|s| s.xdg.as_ref())
                            .map(|x| (x.maximized, x.fullscreen));
                        if state.is_some_and(|(_, fullscreen)| fullscreen) {
                            // Nothing changes for a fullscreen window.
                        } else if state.is_some_and(|(maximized, _)| maximized) {
                            self.unmaximize_window(surface);
                        } else {
                            self.maximize_window(surface);
                        }
                    }

                    // Super and R give a maximized or snapped window its
                    // frame back.
                    (KEY_R, Some(surface)) => {
                        self.restore_window(surface);
                    }
                    (KEY_M, Some(surface)) => self.minimize_window(surface),
                    (KEY_M, None) => {
                        self.restore_last_minimized();
                    }
                    _ => {}
                }
                true
            }

            // With Ctrl too it is the switch to another screen, not for windows.
            KEY_F4
                if self.alt_held()
                    && !self.keyboard_pressed(KEY_LEFTCTRL)
                    && !self.keyboard_pressed(KEY_RIGHTCTRL) =>
            {
                if let Some(surface) = window {
                    self.close_window(surface);
                }

                true
            }
            _ => false,
        };

        if handled {
            self.keyboard.swallowed.insert(key);
        }
        handled
    }
}
