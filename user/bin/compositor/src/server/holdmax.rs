//! `xdg_toplevel.set_maximized` and `xdg_toplevel.unset_maximized` that come
//! while the user moves or resizes the window (MIKSPEC-0110.R30): the last one
//! is kept in the window's xdg state, with no configure, until no pointer
//! grab and no keyboard resize holds the window, and is then handled once by
//! `maximize_by_request`, unless it was discarded.

use super::{Server, SurfaceId};

impl Server {
    /// A `set_maximized` (`set`) or `unset_maximized` of the window `id`:
    /// kept while the window is moved or resized, and handled at once when it
    /// is not.
    pub(super) fn maximize_requested(&mut self, id: SurfaceId, set: bool) {
        if !self.moved_or_resized(id) {
            return self.maximize_by_request(id, set);
        }
        if let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) {
            xdg.held_maximize = Some(set);
        }
    }

    /// Whether a pointer move, a pointer resize or a drag of a handle that
    /// moves it, or a keyboard resize, holds the window `id`.
    pub(super) fn moved_or_resized(&self, id: SurfaceId) -> bool {
        self.pointer.moving().is_some_and(|m| m.surface == id)
            || self.grab_holds(id)
            || self.key_resizing(id)
    }

    /// Notes that the window `id` was restored from maximized as its move or
    /// resize began, so that the request kept for it is discarded.
    pub(super) fn mark_restored_for_grab(&mut self, id: SurfaceId) {
        if let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) {
            xdg.restored_for_grab = true;
        }
    }

    /// Forgets the request kept for the window `id`.
    pub(super) fn discard_held_maximize(&mut self, id: SurfaceId) {
        if let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) {
            xdg.held_maximize = None;
        }
    }

    /// Fits the window `id` to its slot when a size limit that came while it
    /// was held or minimized waits for it, and the window is neither now.
    pub(super) fn refit_if_held(&mut self, id: SurfaceId) {
        let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) else {
            return;
        };
        if xdg.minimized || !std::mem::take(&mut xdg.refit_held) {
            return;
        }
        self.fit_to_slot(id);
    }

    /// Handles the requests kept for the windows that nothing holds any
    /// more, once each, and clears their marks. A window that was restored
    /// from maximized as its move or resize began gets no handling.
    pub(super) fn release_held_maximize(&mut self) {
        let waiting: Vec<SurfaceId> = self
            .surfaces
            .iter()
            .filter(|(_, s)| {
                s.xdg.as_ref().is_some_and(|x| {
                    x.held_maximize.is_some() || x.restored_for_grab || x.refit_held
                })
            })
            .map(|(&id, _)| id)
            .collect();

        for id in waiting {
            if self.moved_or_resized(id) {
                continue;
            }
            self.refit_if_held(id);
            let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) else {
                continue;
            };
            let held = xdg.held_maximize.take();
            let restored = std::mem::take(&mut xdg.restored_for_grab);
            if let (Some(set), false) = (held, restored) {
                self.maximize_by_request(id, set);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::grabs::BTN_LEFT;
    use super::super::solve::cell;
    use super::super::windows::tests::toplevel;
    use super::super::xdg::XdgState;
    use super::*;

    const SUPER: u32 = 125;
    const SHIFT: u32 = 42;
    const RIGHT: u32 = 106;

    /// Three windows, 1 and 2 snapped left and right, 3 floating.
    fn server() -> Server {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        for id in [1, 2, 3] {
            toplevel(&mut server, id, 10 + id, (400, 300));
            let xdg = XdgState::windowed(None, false);
            server.surfaces.get_mut(&id).unwrap().xdg = Some(xdg);
        }
        server.snap(1, cell::LEFT);
        server.raise(1);
        server.snap(2, cell::RIGHT);
        server.move_window(3, 300, 300);
        server.set_clock(1_000);
        server
    }

    fn maximized(server: &Server, id: SurfaceId) -> bool {
        server.surfaces[&id].xdg.as_ref().unwrap().maximized
    }

    /// Starts the move of the window 3 with the pointer in its middle.
    fn moving(server: &mut Server) {
        server.pointer_motion(400.0, 400.0, 1);
        server.start_move(3, BTN_LEFT);
        assert!(server.pointer.moving().is_some());
    }

    #[test]
    fn a_request_without_a_move_or_resize_is_handled_at_once() {
        let mut server = server();
        server.maximize_requested(3, true);
        assert!(maximized(&server, 3));
        server.maximize_requested(3, false);
        assert!(!maximized(&server, 3));
    }

    #[test]
    fn a_request_during_a_move_waits_and_a_release_at_no_target_handles_it() {
        let mut server = server();
        moving(&mut server);
        server.maximize_requested(3, true);
        assert!(!maximized(&server, 3));
        server.pointer_motion(500.0, 450.0, 2);
        assert!(!maximized(&server, 3));
        assert!(server.end_move(BTN_LEFT));
        assert!(maximized(&server, 3));
    }

    #[test]
    fn only_the_last_request_of_a_move_is_kept() {
        let mut server = server();
        moving(&mut server);
        server.maximize_requested(3, true);
        server.maximize_requested(3, false);
        assert!(server.end_move(BTN_LEFT));
        assert!(!maximized(&server, 3));

        moving(&mut server);
        server.maximize_requested(3, false);
        server.maximize_requested(3, true);
        assert!(server.end_move(BTN_LEFT));
        assert!(maximized(&server, 3));
    }

    #[test]
    fn a_request_is_handled_once() {
        let mut server = server();
        moving(&mut server);
        server.maximize_requested(3, true);
        assert!(server.end_move(BTN_LEFT));
        assert!(server.unmaximize_window(3));
        server.release_held_maximize();
        assert!(!maximized(&server, 3));
    }

    #[test]
    fn a_move_that_ends_snapped_discards_the_request() {
        let mut server = server();
        moving(&mut server);
        server.maximize_requested(3, true);
        server.pointer_motion(640.0, 400.0, 2);
        server.pointer_motion(2.0, 400.0, 3);
        assert!(server.end_move(BTN_LEFT));
        assert!(!maximized(&server, 3));
        assert!(server.cells_of(3).is_some());
    }

    #[test]
    fn a_move_that_ends_maximized_discards_the_request() {
        let mut server = server();
        moving(&mut server);
        server.maximize_requested(3, false);
        server.pointer_motion(640.0, 2.0, 2);
        assert!(server.end_move(BTN_LEFT));
        assert!(maximized(&server, 3));
        assert_eq!(
            server.surfaces[&3].xdg.as_ref().unwrap().held_maximize,
            None
        );
    }

    #[test]
    fn a_move_that_ends_swapped_discards_the_request() {
        let mut server = server();
        moving(&mut server);
        server.maximize_requested(3, true);
        let target = server
            .swap_targets()
            .into_iter()
            .find(|t| t.window == 2)
            .unwrap();
        let (x, y) = (target.rect.x + 48, target.rect.y + 48);
        server.pointer_motion(f64::from(x), f64::from(y), 2);
        assert!(server.end_move(BTN_LEFT));
        assert_eq!(server.cells_of(3), Some(cell::RIGHT));
        assert!(!maximized(&server, 3));
    }

    #[test]
    fn a_move_that_started_from_maximized_discards_the_request() {
        let mut server = server();
        server.maximize_window(3);
        assert!(maximized(&server, 3));
        server.pointer_motion(640.0, 20.0, 1);
        server.start_move(3, BTN_LEFT);
        assert!(!maximized(&server, 3));
        server.maximize_requested(3, true);
        server.pointer_motion(600.0, 300.0, 2);
        assert!(server.end_move(BTN_LEFT));
        assert!(!maximized(&server, 3));
        assert!(!server.surfaces[&3].xdg.as_ref().unwrap().restored_for_grab);

        // The next move has no mark, and its request is handled.
        server.pointer_motion(600.0, 300.0, 3);
        server.start_move(3, BTN_LEFT);
        server.maximize_requested(3, true);
        assert!(server.end_move(BTN_LEFT));
        assert!(maximized(&server, 3));
    }

    #[test]
    fn a_move_that_ends_without_a_release_handles_the_request() {
        let mut server = server();
        moving(&mut server);
        server.maximize_requested(3, true);
        server.end_grabs();
        assert!(maximized(&server, 3));
    }

    #[test]
    fn a_resize_with_the_pointer_holds_the_request_until_its_release() {
        let mut server = server();
        server.pointer_motion(400.0, 400.0, 1);
        server.start_resize(3, 8, BTN_LEFT);
        assert!(server.pointer.resizing().is_some());
        server.maximize_requested(3, true);
        server.pointer_motion(450.0, 420.0, 2);
        assert!(!maximized(&server, 3));
        assert!(server.end_resize(BTN_LEFT));
        assert!(maximized(&server, 3));
    }

    #[test]
    fn a_resize_that_started_from_maximized_discards_the_request() {
        let mut server = server();
        server.maximize_window(3);
        server.pointer_motion(640.0, 400.0, 1);
        server.start_resize(3, 8, BTN_LEFT);
        assert!(server.pointer.resizing().is_some());
        server.maximize_requested(3, true);
        assert!(server.end_resize(BTN_LEFT));
        assert!(!maximized(&server, 3));
    }

    #[test]
    fn a_keyboard_resize_holds_the_request_until_a_second_after_the_last_press() {
        let mut server = server();
        server.focus_keyboard(Some(3));
        for k in [SUPER, SHIFT, RIGHT] {
            server.keyboard_key(k, true, 0, Default::default());
        }
        for k in [RIGHT, SHIFT, SUPER] {
            server.keyboard_key(k, false, 0, Default::default());
        }
        server.maximize_requested(3, true);
        server.set_clock(1_999);
        server.expire_key_resizes();
        assert!(!maximized(&server, 3));
        server.set_clock(2_000);
        server.expire_key_resizes();
        assert!(maximized(&server, 3));
    }

    #[test]
    fn a_request_for_a_window_that_has_no_effect_or_is_fullscreen_or_minimized_is_ignored() {
        let mut server = server();
        moving(&mut server);
        server.maximize_requested(3, false);
        assert!(server.end_move(BTN_LEFT));
        assert!(!maximized(&server, 3));

        for fullscreen in [true, false] {
            moving(&mut server);
            server.maximize_requested(3, true);
            let xdg = server.surfaces.get_mut(&3).unwrap().xdg.as_mut().unwrap();
            xdg.fullscreen = fullscreen;
            xdg.minimized = !fullscreen;
            assert!(server.end_move(BTN_LEFT));
            assert!(!maximized(&server, 3));
            let xdg = server.surfaces.get_mut(&3).unwrap().xdg.as_mut().unwrap();
            xdg.fullscreen = false;
            xdg.minimized = false;
        }
    }

    #[test]
    fn a_request_for_a_destroyed_window_is_discarded() {
        let mut server = server();
        moving(&mut server);
        server.maximize_requested(3, true);
        server.surfaces.remove(&3);
        server.release_held_maximize();
        server.end_grabs();
        assert!(!server.surfaces.contains_key(&3));
    }

    const ESCAPE: u32 = 1;

    fn frame(server: &Server, id: SurfaceId) -> super::super::Rect {
        server
            .windows()
            .into_iter()
            .find(|w| w.surface == id)
            .unwrap()
            .frame
    }

    #[test]
    fn escape_during_a_move_ends_it_and_handles_the_request() {
        let mut server = server();
        moving(&mut server);
        server.maximize_requested(3, true);
        server.pointer_motion(500.0, 450.0, 2);
        server.keyboard_key(ESCAPE, true, 0, Default::default());
        assert!(server.pointer.moving().is_none());
        assert!(maximized(&server, 3));
    }

    #[test]
    fn escape_during_a_move_puts_a_floating_window_back_where_it_began() {
        let mut server = server();
        let began = frame(&server, 3);
        moving(&mut server);
        server.pointer_motion(500.0, 450.0, 2);
        assert_ne!(frame(&server, 3), began);
        server.keyboard_key(ESCAPE, true, 0, Default::default());
        assert_eq!(frame(&server, 3), began);
        // The release of the key is the compositor's too.
        assert!(server.keyboard.swallowed.contains(&ESCAPE));
    }

    #[test]
    fn escape_during_a_move_puts_a_torn_window_back_in_its_slot() {
        let mut server = server();
        let began = frame(&server, 1);
        server.pointer_motion(200.0, 300.0, 1);
        server.start_move(1, BTN_LEFT);
        server.pointer_motion(600.0, 500.0, 2);
        server.pointer_motion(900.0, 600.0, 3);
        server.keyboard_key(ESCAPE, true, 0, Default::default());
        assert!(server.pointer.moving().is_none());
        assert_eq!(server.cells_of(1), Some(cell::LEFT));
        assert_eq!(frame(&server, 1), began);
    }

    #[test]
    fn escape_without_a_move_is_not_swallowed() {
        let mut server = server();
        server.keyboard_key(ESCAPE, true, 0, Default::default());
        assert!(!server.keyboard.swallowed.contains(&ESCAPE));
    }

    #[test]
    fn a_handle_drag_holds_only_the_windows_that_the_moved_line_changes() {
        let mut server = server();
        // Window 3 takes the lower right quarter and window 2 the upper
        // right one, so that the horizontal line has two windows at it and
        // window 1, which has the whole left half, none.
        server.snap(2, cell::UR);
        server.raise(2);
        server.snap(3, cell::LR);
        let horizontal = server.windows.tiles.handles(server.work_area());
        assert!(!horizontal.is_empty());
        let mut line = horizontal
            .iter()
            .find(|(_, l)| l.axis == super::super::grid::Axis::Horizontal)
            .map(|(_, l)| l.rect)
            .expect("a horizontal handle");
        line.x += line.width / 2;
        server.pointer_motion(f64::from(line.x), f64::from(line.y + line.height / 2), 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_some());

        assert!(server.moved_or_resized(2));
        assert!(server.moved_or_resized(3));
        assert!(!server.moved_or_resized(1));
        server.maximize_requested(1, true);
        assert!(maximized(&server, 1));
    }

    #[test]
    fn a_resize_of_a_slot_holds_only_the_window_and_the_windows_at_the_line_it_moves() {
        let mut server = server();
        server.snap(2, cell::UR);
        server.raise(2);
        server.snap(3, cell::LR);
        // The lower right window resized at its top edge moves the horizontal
        // line: window 2 is above it, window 1 has no edge on it.
        server.pointer_motion(900.0, 600.0, 1);
        server.start_resize(3, 1, BTN_LEFT);
        assert!(server.pointer.resizing().is_some());
        assert!(server.moved_or_resized(3));
        assert!(server.moved_or_resized(2));
        assert!(!server.moved_or_resized(1));
    }

    #[test]
    fn escape_on_a_move_from_a_maximized_free_window_maximizes_it_again() {
        let mut server = server();
        let free = frame(&server, 3);
        server.maximize_window(3);
        let covering = frame(&server, 3);
        server.pointer_motion(640.0, 20.0, 1);
        server.start_move(3, BTN_LEFT);
        assert!(!maximized(&server, 3));
        // The request that comes during the move is for the window that was
        // restored from maximized: Escape discards it.
        server.maximize_requested(3, false);
        server.pointer_motion(500.0, 450.0, 2);
        server.keyboard_key(ESCAPE, true, 0, Default::default());
        assert!(server.pointer.moving().is_none());
        assert!(maximized(&server, 3));
        assert_eq!(frame(&server, 3), covering);
        assert_eq!(server.cells_of(3), None);
        let xdg = server.surfaces[&3].xdg.as_ref().unwrap();
        assert_eq!((xdg.held_maximize, xdg.restored_for_grab), (None, false));
        // It goes back to the frame that it was free in.
        assert!(server.unmaximize_window(3));
        assert_eq!(frame(&server, 3), free);
    }

    #[test]
    fn escape_on_a_move_from_maximized_puts_the_window_back_when_maximizing_is_refused() {
        let mut server = server();
        server.maximize_window(3);
        server.pointer_motion(640.0, 20.0, 1);
        server.start_move(3, BTN_LEFT);
        let began = frame(&server, 3);
        server.pointer_motion(500.0, 450.0, 2);
        assert_ne!(frame(&server, 3), began);
        // A maximum size set during the move keeps the work area out of reach.
        server.set_size_limit(3, false, (300, 200));
        server.keyboard_key(ESCAPE, true, 0, Default::default());
        assert!(server.pointer.moving().is_none());
        assert!(!maximized(&server, 3));
        assert_eq!(frame(&server, 3), began);
    }

    #[test]
    fn a_size_limit_during_a_move_refits_the_slot_after_it() {
        let mut server = server();
        server.pointer_motion(200.0, 300.0, 1);
        server.start_move(1, BTN_LEFT);
        server.pointer_motion(220.0, 310.0, 2);
        let during = frame(&server, 1);
        let sent = server.surfaces[&1].xdg.as_ref().unwrap().latest;
        server.set_size_limit(1, true, (900, 0));
        assert_eq!(frame(&server, 1), during);
        assert_eq!(server.surfaces[&1].xdg.as_ref().unwrap().latest, sent);
        assert!(server.surfaces[&1].xdg.as_ref().unwrap().refit_held);
        server.keyboard_key(ESCAPE, true, 0, Default::default());
        assert_eq!(server.cells_of(1), Some(cell::LEFT));
        assert!(frame(&server, 1).width >= 900);
        assert!(!server.surfaces[&1].xdg.as_ref().unwrap().refit_held);
    }

    #[test]
    fn a_size_limit_of_a_minimized_window_refits_when_it_is_restored() {
        let mut server = server();
        server.set_minimized(1, true);
        let before = frame(&server, 1);
        server.set_size_limit(1, true, (900, 0));
        assert_eq!(frame(&server, 1), before);
        server.set_minimized(1, false);
        assert!(frame(&server, 1).width >= 900);
    }

    #[test]
    fn escape_on_a_move_from_a_group_local_maximization_keeps_the_slot() {
        let mut server = server();
        server.maximize_window(1);
        let covering = frame(&server, 1);
        server.pointer_motion(640.0, 20.0, 1);
        server.start_move(1, BTN_LEFT);
        assert!(!maximized(&server, 1));
        server.maximize_requested(1, false);
        server.pointer_motion(700.0, 500.0, 2);
        server.keyboard_key(ESCAPE, true, 0, Default::default());
        assert!(maximized(&server, 1));
        // The size follows the client's buffer; the corner is the work area's.
        let now = frame(&server, 1);
        assert_eq!((now.x, now.y), (covering.x, covering.y));
        assert_eq!(server.cells_of(1), Some(cell::LEFT));
        assert_eq!(
            server.surfaces[&1].xdg.as_ref().unwrap().held_maximize,
            None
        );
        // The other window of the group stays in its slot.
        assert_eq!(server.cells_of(2), Some(cell::RIGHT));
    }
}
