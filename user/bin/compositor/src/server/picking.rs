//! The layout picker on the server (MIKSPEC-0110.R21, MIKSPEC-0110.R29): when
//! it shows, from where the pointer is while a window is moved or rests on a
//! maximize button, which slot the pointer is over, the intent of that slot
//! and the press on a slot of a picker that a button showed. The geometry and
//! the arrangements are `picker.rs`'s.

use super::grabs::BTN_LEFT;
use super::picker::{self, Input, Panel, Visibility, shown_slots, slot_intent};
use super::solve::Intent;
use super::tiles::{Target, target_at};
use super::{Server, SurfaceId};

/// The index of the maximize button among the buttons of a window.
const MAXIMIZE_BUTTON: u32 = 2;

/// Whether the picker shows, for which window, and whether the last look at
/// the pointer found it shown.
#[derive(Debug, Default)]
pub(super) struct State {
    visibility: Visibility,
    window: Option<SurfaceId>,
    shown: bool,
}

/// What the pointer is over in the picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hit {
    /// A slot, by arrangement and slot number.
    Slot(usize, usize),
    /// The panel, but no slot.
    Panel,
    /// Neither, or no picker shows for the window.
    Outside,
}

/// The picker as the frame draws it: the panel and the slot that the pointer
/// is over, as arrangement and slot number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub panel: Panel,
    pub hovered: Option<(usize, usize)>,
}

impl Server {
    /// The panel of the picker for `window` on the screen.
    fn panel_for(&self, window: SurfaceId) -> Option<Panel> {
        let shown = shown_slots(&self.solver_state(), window);
        picker::panel(self.screen?, &shown)
    }

    /// Looks at the pointer: whether the picker shows now, and for which
    /// window. The window is the one that is moved, or the one whose maximize
    /// button the pointer is on, and stays while the pointer is over the
    /// panel.
    pub(super) fn update_picker(&self) -> bool {
        let point = (self.pointer.x as i32, self.pointer.y as i32);
        let moved = self.pointer.moving().map(|m| m.surface);
        let button = self
            .window_button_at(point.0, point.1)
            .filter(|&(_, index)| index == MAXIMIZE_BUTTON && moved.is_none())
            .map(|(window, _)| window);

        let mut state = self.picker.borrow_mut();
        let window = moved.or(button).or(state.window.filter(|_| state.shown));
        let over_picker = state.shown
            && window
                .and_then(|w| self.panel_for(w))
                .is_some_and(|panel| panel.contains(point));
        let at_top = moved.is_some()
            && self
                .screen
                .is_some_and(|screen| target_at(point, screen) == Some(Target::Top));
        let input = Input {
            moving: moved.is_some(),
            at_top,
            over_picker,
            over_button: button.is_some(),
        };

        state.shown = state.visibility.step(input, self.clock());
        state.window = window.filter(|_| state.shown);
        state.shown
    }

    /// The picker that shows now, with the slot that the pointer is over.
    pub fn picker(&self) -> Option<View> {
        if !self.update_picker() {
            return None;
        }
        let window = self.picker.borrow().window?;
        let panel = self.panel_for(window)?;
        let point = (self.pointer.x as i32, self.pointer.y as i32);
        let hovered = panel.slot_at(point);
        Some(View { panel, hovered })
    }

    /// What the pointer is over in the picker that shows for `window`.
    pub(super) fn picker_hit(&self, window: SurfaceId) -> Hit {
        let state = self.picker.borrow();
        if !state.shown || state.window != Some(window) {
            return Hit::Outside;
        }
        let Some(panel) = self.panel_for(window) else {
            return Hit::Outside;
        };
        let point = (self.pointer.x as i32, self.pointer.y as i32);
        match panel.slot_at(point) {
            Some((arrangement, slot)) => Hit::Slot(arrangement, slot),
            None if panel.contains(point) => Hit::Panel,
            None => Hit::Outside,
        }
    }

    /// The window and the intent of the slot that the pointer is over in a
    /// picker that the rest on a button showed, which the ghost shows.
    pub(super) fn picker_button_intent(&self) -> Option<(SurfaceId, Intent)> {
        if self.pointer.moving().is_some() || !self.update_picker() {
            return None;
        }
        let window = self.picker.borrow().window?;
        match self.picker_hit(window) {
            Hit::Slot(arrangement, slot) => Some((window, slot_intent(arrangement, slot)?)),
            _ => None,
        }
    }

    /// A press of `button` over the picker that the rest on a button showed:
    /// a press on a slot gives the window the intent of the slot, and the
    /// picker goes. It says whether the press was over the panel, which no
    /// client gets.
    pub(super) fn press_picker(&mut self, button: u32) -> bool {
        if button != BTN_LEFT || self.grabbing() || !self.update_picker() {
            return false;
        }
        let Some(window) = self.picker.borrow().window else {
            return false;
        };
        let hit = self.picker_hit(window);
        if hit == Hit::Outside {
            return false;
        }
        if let Hit::Slot(arrangement, slot) = hit
            && let Some(intent) = slot_intent(arrangement, slot)
        {
            self.apply_intent(window, intent);
            let mut state = self.picker.borrow_mut();
            state.visibility.dismiss();
            state.shown = false;
            state.window = None;
        }
        true
    }

    /// When the rest on a maximize button shows the picker, if one is under
    /// way, in milliseconds of the monotonic clock.
    pub fn next_picker_rest(&self) -> Option<u64> {
        self.picker.borrow().visibility.rest_ends()
    }
}

#[cfg(test)]
mod tests {
    use super::super::grabs::BTN_LEFT;
    use super::super::solve::cell;
    use super::super::windows::tests::toplevel;
    use super::super::xdg::XdgState;
    use super::*;
    use crate::server::Rect;

    /// Three windows, 1 and 2 snapped left and right, 3 floating and moved.
    fn moving() -> Server {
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
        server.pointer_motion(400.0, 400.0, 1);
        server.start_move(3, BTN_LEFT);
        server
    }

    fn frame(server: &Server, id: SurfaceId) -> Rect {
        server
            .windows()
            .iter()
            .find(|w| w.surface == id)
            .unwrap()
            .frame
    }

    /// The middle of the slot `slot` of the arrangement `arrangement`.
    fn slot_point(server: &Server, arrangement: usize, slot: usize) -> (f64, f64) {
        let view = server.picker().unwrap();
        let thumb = view
            .panel
            .thumbs
            .iter()
            .find(|t| t.arrangement == arrangement)
            .unwrap();
        let r = thumb.slots.iter().find(|s| s.slot == slot).unwrap().rect;
        (f64::from(r.x + r.width / 2), f64::from(r.y + r.height / 2))
    }

    fn to_top(server: &mut Server) {
        server.pointer_motion(640.0, 3.0, 2);
        assert!(server.picker().is_some());
    }

    #[test]
    fn the_picker_shows_at_the_top_while_a_window_is_moved_and_goes_when_the_pointer_leaves() {
        let mut server = moving();
        assert!(server.picker().is_none());
        to_top(&mut server);
        let view = server.picker().unwrap();
        assert_eq!(view.panel.rect.y, 8);
        assert_eq!(view.hovered, None);

        // Over the panel it stays, below it and away from the top it goes.
        let (x, y) = slot_point(&server, 0, 0);
        server.pointer_motion(x, y, 3);
        assert!(server.picker().is_some());
        server.pointer_motion(640.0, 300.0, 4);
        assert!(server.picker().is_none());
        server.pointer_motion(x, y, 5);
        assert!(server.picker().is_none());
    }

    #[test]
    fn the_picker_goes_when_the_move_ends() {
        let mut server = moving();
        to_top(&mut server);
        assert!(server.end_move(BTN_LEFT));
        assert!(server.picker().is_none());
    }

    #[test]
    fn the_slot_under_the_pointer_is_highlighted_and_is_the_target() {
        let mut server = moving();
        to_top(&mut server);
        let (x, y) = slot_point(&server, 8, 3);
        server.pointer_motion(x, y, 3);
        assert_eq!(server.picker().unwrap().hovered, Some((8, 3)));
        let moving = server.pointer.moving().unwrap();
        let point = (x as i32, y as i32);
        assert_eq!(server.target_intent(&moving, point), slot_intent(8, 3));
    }

    #[test]
    fn the_slot_wins_over_the_panel_and_the_maximization_wins_outside_it() {
        let mut server = moving();
        to_top(&mut server);
        let moving = server.pointer.moving().unwrap();
        assert_eq!(
            server.target_intent(&moving, (640, 3)),
            Some(Intent::Maximize)
        );

        // On the panel between thumbnails there is no target at all.
        let panel = server.picker().unwrap().panel;
        let between = (panel.rect.x + 2, panel.rect.y + 2);
        assert!(panel.contains(between) && panel.slot_at(between).is_none());
        server.pointer_motion(f64::from(between.0), f64::from(between.1), 3);
        assert_eq!(server.target_intent(&moving, between), None);

        // A corner keeps its target at the top edge.
        server.pointer_motion(2.0, 2.0, 4);
        assert!(matches!(
            server.target_intent(&moving, (2, 2)),
            Some(Intent::Place(_))
        ));
    }

    #[test]
    fn the_ghost_of_a_slot_is_what_its_release_commits() {
        let mut server = moving();
        to_top(&mut server);
        let (x, y) = slot_point(&server, 0, 0);
        server.pointer_motion(x, y, 3);
        server.previews();
        server.set_clock(server.clock() + 200);
        let shown = server.previews();
        assert_eq!(shown.len(), 1);
        let ghost = shown[0].0.frames[0];

        assert!(server.end_move(BTN_LEFT));
        assert_eq!(frame(&server, 3), ghost);
        assert_eq!(server.cells_of(3), Some(cell::LEFT));
    }

    #[test]
    fn a_release_at_the_top_away_from_the_panel_maximizes() {
        let mut server = moving();
        to_top(&mut server);
        assert!(server.end_move(BTN_LEFT));
        assert!(server.surfaces[&3].xdg.as_ref().unwrap().maximized);
    }

    #[test]
    fn a_slot_that_the_limits_refuse_is_not_in_the_panel() {
        let mut server = moving();
        server
            .surfaces
            .get_mut(&3)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .min_size = (900, 0);
        to_top(&mut server);
        let panel = server.picker().unwrap().panel;
        assert!(!panel.thumbs.iter().any(|t| t.arrangement == 0));
        assert!(!panel.thumbs.is_empty());
    }

    #[test]
    fn a_window_with_equal_min_and_max_sizes_gets_an_empty_panel_and_no_target() {
        let mut server = moving();
        let xdg = server.surfaces.get_mut(&3).unwrap().xdg.as_mut().unwrap();
        xdg.min_size = (128, 96);
        xdg.max_size = (128, 96);
        to_top(&mut server);
        let panel = server.picker().unwrap().panel;
        assert!(panel.thumbs.is_empty());
        assert_eq!(panel.rect.y, 8);
        assert_eq!(server.picker_hit(3), Hit::Outside);
        let inside = (panel.rect.x + 2, panel.rect.y + 2);
        server.pointer.x = f64::from(inside.0);
        server.pointer.y = f64::from(inside.1);
        assert_eq!(server.picker_hit(3), Hit::Panel);
    }
}
