//! The operation that Super and the arrows start (MIKSPEC-0110.R22): the
//! arrows that are held make one intent as a vector, which the ghost shows
//! and every press or release of an arrow recomputes. The release of the
//! last arrow commits the intent that the ghost showed just before it,
//! solved again against the state at that moment. Escape cancels it.

use super::solve::{self, Arrow, Intent};
use super::{Server, SurfaceId};

/// The arrows that are held for an operation, the window that it is for,
/// and whether Escape canceled the operation, which holds until every arrow
/// is released.
#[derive(Default)]
pub(super) struct Pending {
    surface: Option<SurfaceId>,
    arrows: Vec<Arrow>,
    canceled: bool,
}

impl Pending {
    /// The vector of the operation: the sum of the arrows that are held now
    /// on each axis, +1 for Right and Down and -1 for Left and Up.
    fn vector(&self) -> (i32, i32) {
        let step = |(across, down): (i32, i32), arrow| match arrow {
            Arrow::Left => (across - 1, down),
            Arrow::Right => (across + 1, down),
            Arrow::Up => (across, down - 1),
            Arrow::Down => (across, down + 1),
        };
        self.arrows.iter().copied().fold((0, 0), step)
    }

    /// The window of the operation, while there is one that is not canceled.
    fn window(&self) -> Option<SurfaceId> {
        self.surface
            .filter(|_| !self.canceled && !self.arrows.is_empty())
    }
}

impl Server {
    /// An arrow was pressed with Super held, for the focused window
    /// `surface`, which is none when no window can be snapped. A press of an
    /// arrow that is held already is a repeat and starts nothing, and none
    /// starts after Escape until every arrow has been released
    /// (MIKSPEC-0110.R7, MIKSPEC-0110.R22).
    pub(super) fn arrow_pressed(&mut self, surface: Option<SurfaceId>, arrow: Arrow) {
        let pending = &mut self.keyboard.pending;
        if pending.arrows.contains(&arrow) {
            return;
        }
        if pending.arrows.is_empty() {
            pending.surface = surface;
        }
        pending.arrows.push(arrow);
    }

    /// An arrow was released. The release of the last one commits the
    /// intent of the vector of the arrows held just before it, as it solves
    /// against the state now, unless the operation was canceled (MIKSPEC-0110.R22).
    pub(super) fn arrow_released(&mut self, arrow: Arrow) {
        let pending = &mut self.keyboard.pending;
        let shown = pending.vector();
        pending.arrows.retain(|&a| a != arrow);
        if !pending.arrows.is_empty() {
            return;
        }
        let ended = std::mem::take(pending);
        let Some(surface) = ended.surface.filter(|_| !ended.canceled) else {
            return;
        };
        let (across, down) = shown;
        let intent = solve::vector_intent(&self.solver_state(), surface, across, down);
        if let Some(intent) = intent {
            self.apply_intent(surface, intent);
        }
    }

    /// Escape cancels the operation that is pending, and says whether one
    /// was, which is when the key is the compositor's (MIKSPEC-0110.R22).
    pub(super) fn cancel_pending(&mut self) -> bool {
        let pending = &mut self.keyboard.pending;
        let was = pending.window().is_some();
        pending.canceled |= was;
        was
    }

    /// Forgets the operation, as when the keys go to a client.
    pub(super) fn forget_pending(&mut self) {
        self.keyboard.pending = Pending::default();
    }

    /// The window and the intent that the arrows held give now, which the
    /// ghost shows.
    pub(super) fn pending_intent(&self) -> Option<(SurfaceId, Intent)> {
        let surface = self.keyboard.pending.window()?;
        let (across, down) = self.keyboard.pending.vector();
        let intent = solve::vector_intent(&self.solver_state(), surface, across, down)?;
        Some((surface, intent))
    }
}

#[cfg(test)]
mod tests {
    use super::super::solve::cell;
    use super::super::windows::tests::toplevel;
    use super::super::xdg::XdgState;
    use super::*;
    use crate::server::Rect;

    const SUPER: u32 = 125;
    const ESC: u32 = 1;
    const LEFT: u32 = 105;
    const RIGHT: u32 = 106;
    const UP: u32 = 103;

    /// A window of 400 by 300 with the keyboard focus on a screen of 1280 by
    /// 800.
    fn server() -> Server {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 11, (400, 300));
        let xdg = XdgState::windowed(None, false);
        server.surfaces.get_mut(&1).unwrap().xdg = Some(xdg);
        server.focus_keyboard(Some(1));
        server.set_clock(1_000);
        server
    }

    fn press(server: &mut Server, keys: &[u32]) {
        for &key in keys {
            server.keyboard_key(key, true, 0, Default::default());
        }
    }

    fn release(server: &mut Server, keys: &[u32]) {
        for &key in keys {
            server.keyboard_key(key, false, 0, Default::default());
        }
    }

    fn frame(server: &Server) -> Rect {
        server.windows()[0].frame
    }

    fn cells(server: &Server) -> Option<u8> {
        let slot = server.with_window(1, |w| w.place.slot()).flatten();
        slot.map(|s| s.cells)
    }

    /// The frames of the ghost that shows once it has faded in.
    fn ghost(server: &mut Server) -> Vec<Rect> {
        server.previews();
        server.set_clock(server.clock() + 200);
        let shown = server.previews();
        assert!(shown.len() <= 1);
        shown.into_iter().flat_map(|(p, _)| p.frames).collect()
    }

    #[test]
    fn the_press_of_an_arrow_commits_nothing_and_shows_a_ghost() {
        let mut server = server();
        let before = frame(&server);
        press(&mut server, &[SUPER, LEFT]);

        assert_eq!(frame(&server), before);
        assert_eq!(cells(&server), None);
        assert_eq!(server.windows.tiles.count(), 0);
        let ghost = ghost(&mut server);
        assert_eq!(ghost.len(), 1);
        assert_eq!((ghost[0].x, ghost[0].width), (6, 631));
    }

    #[test]
    fn the_release_of_the_last_arrow_commits_what_the_ghost_showed() {
        let mut server = server();
        press(&mut server, &[SUPER, LEFT]);
        let ghost = ghost(&mut server);
        release(&mut server, &[LEFT]);

        assert_eq!(cells(&server), Some(cell::LEFT));
        assert_eq!(ghost, vec![frame(&server)]);
        // Super still held or not: a second operation starts at once.
        press(&mut server, &[UP]);
        release(&mut server, &[UP, SUPER]);
        assert_eq!(cells(&server), Some(cell::UL));
    }

    #[test]
    fn super_let_go_before_the_arrow_does_not_stop_the_commitment() {
        let mut server = server();
        press(&mut server, &[SUPER, LEFT]);
        release(&mut server, &[SUPER]);
        assert_eq!(cells(&server), None);
        release(&mut server, &[LEFT]);
        assert_eq!(cells(&server), Some(cell::LEFT));
    }

    #[test]
    fn two_arrows_held_together_give_the_quarter_at_the_corner() {
        let mut server = server();
        press(&mut server, &[SUPER, LEFT, UP]);
        let ghost = ghost(&mut server);
        assert_eq!(ghost.len(), 1);
        assert_eq!((ghost[0].width, ghost[0].height), (631, 391));

        release(&mut server, &[LEFT]);
        assert_eq!(cells(&server), None);
        release(&mut server, &[UP]);
        assert_eq!(cells(&server), Some(cell::TOP));
        assert_ne!(ghost, vec![frame(&server)]);
    }

    #[test]
    fn the_ghost_follows_the_arrows_that_are_held() {
        let mut server = server();
        press(&mut server, &[SUPER, LEFT, UP]);
        let corner = ghost(&mut server);
        release(&mut server, &[LEFT]);
        let up = ghost(&mut server);
        assert_eq!(up.len(), 1);
        assert_ne!(up, corner);
        assert_eq!((up[0].width, up[0].height), (1268, 391));
        press(&mut server, &[LEFT]);
        assert_eq!(ghost(&mut server), corner);
    }

    #[test]
    fn opposite_arrows_give_no_ghost_while_both_are_held() {
        let mut server = server();
        let before = frame(&server);
        press(&mut server, &[SUPER, LEFT, RIGHT]);
        assert!(ghost(&mut server).is_empty());
        assert_eq!(frame(&server), before);
        release(&mut server, &[RIGHT]);
        assert_eq!(ghost(&mut server).len(), 1);
        release(&mut server, &[LEFT]);
        assert_eq!(cells(&server), Some(cell::LEFT));
    }

    #[test]
    fn a_repeat_of_an_arrow_starts_nothing_more() {
        let mut server = server();
        press(&mut server, &[SUPER, LEFT, LEFT, LEFT]);
        release(&mut server, &[LEFT]);
        // Three presses would have given the first third.
        assert_eq!(cells(&server), Some(cell::LEFT));
        assert_eq!(server.windows.tiles.count(), 1);
    }

    #[test]
    fn escape_cancels_until_every_arrow_has_been_released() {
        let mut server = server();
        let before = frame(&server);
        press(&mut server, &[SUPER, LEFT, ESC]);
        assert!(server.keyboard.swallowed.contains(&ESC));
        assert!(ghost(&mut server).is_empty());

        // No operation starts with another arrow, and none at the release.
        press(&mut server, &[UP]);
        release(&mut server, &[ESC, LEFT]);
        assert_eq!(cells(&server), None);
        release(&mut server, &[UP]);
        assert_eq!((cells(&server), frame(&server)), (None, before));

        // After that the arrows work again.
        press(&mut server, &[LEFT]);
        release(&mut server, &[LEFT]);
        assert_eq!(cells(&server), Some(cell::LEFT));
    }

    #[test]
    fn escape_is_swallowed_only_while_an_operation_is_pending() {
        let mut server = server();
        assert!(!server.shortcut(ESC, true));
        press(&mut server, &[SUPER, LEFT]);
        assert!(server.shortcut(ESC, true));
        // The second one finds nothing pending.
        assert!(!server.shortcut(ESC, true));
        release(&mut server, &[LEFT]);
        assert!(!server.shortcut(ESC, true));
    }

    #[test]
    fn an_arrow_for_a_fullscreen_window_starts_nothing() {
        let mut server = server();
        server
            .surfaces
            .get_mut(&1)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .fullscreen = true;
        press(&mut server, &[SUPER, LEFT]);
        assert!(ghost(&mut server).is_empty());
        assert!(!server.shortcut(ESC, true));
        release(&mut server, &[LEFT]);
        assert_eq!(cells(&server), None);
    }

    #[test]
    fn the_ghost_of_a_window_in_a_slot_is_the_next_slot_of_its_arrow() {
        let mut server = server();
        press(&mut server, &[SUPER, LEFT]);
        release(&mut server, &[LEFT]);
        // Super and Left again would give the first third, which is shown.
        press(&mut server, &[LEFT]);
        assert_eq!(ghost(&mut server).len(), 1);
        release(&mut server, &[LEFT, SUPER]);
        assert_eq!(server.windows.tiles.count(), 1);
    }
}
