//! Resizing the focused window with Super, Shift and an arrow
//! (MIKSPEC-0110.R23): each press moves one edge by `STEP` logical pixels and
//! sets a deadline `END_AFTER` milliseconds later; when the clock reaches
//! it, the clients of the windows that were resized get their final sizes.

use super::grabs::{BOTTOM, RIGHT, resize_frame};
use super::grid::Axis;
use super::solve::Arrow;
use super::stretch;
use super::{Server, SurfaceId};

/// How far an edge moves for one press, in logical pixels.
const STEP: i32 = 12;

/// How long after the last press the resize is over, in milliseconds.
const END_AFTER: u64 = 1_000;

/// The windows that a keyboard resize sent the state `resizing`, and when
/// it ends.
#[derive(Debug, Default)]
pub(super) struct KeyResize {
    until: u64,
    windows: Vec<SurfaceId>,
}

impl Server {
    /// Resizes the window of `surface` by one press of `arrow`, and says
    /// whether an edge moved. A window that holds a slot keeps it, and the
    /// line of its region on that side moves, or where the region has none
    /// there the line on the other side moves the same way.
    pub(super) fn resize_by_key(&mut self, surface: SurfaceId, arrow: Arrow) -> bool {
        let covering = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .is_none_or(|x| x.maximized || x.fullscreen);
        if covering {
            return false;
        }

        let (axis, delta) = match arrow {
            Arrow::Right => (Axis::Vertical, STEP),
            Arrow::Left => (Axis::Vertical, -STEP),
            Arrow::Down => (Axis::Horizontal, STEP),
            Arrow::Up => (Axis::Horizontal, -STEP),
        };
        let slot = self.with_window(surface, |w| w.place.slot()).flatten();
        let moved = match slot {
            Some(slot) => self.move_line_by_key(slot, axis, delta),
            None => self.resize_floating_by_key(surface, axis, delta),
        };
        if moved.is_empty() {
            return false;
        }

        let until = self.clock() + END_AFTER;
        let key = self.key_resize.get_or_insert_with(KeyResize::default);
        key.until = until;
        for id in moved {
            if !key.windows.contains(&id) {
                key.windows.push(id);
            }
        }
        true
    }

    /// Moves the edge of the floating window of `surface` on `axis` by
    /// `delta`, within its size limits and not limited by the work area. It
    /// returns the window when it changed.
    fn resize_floating_by_key(
        &mut self,
        surface: SurfaceId,
        axis: Axis,
        delta: i32,
    ) -> Vec<SurfaceId> {
        let Some(window) = self.windows().into_iter().find(|w| w.surface == surface) else {
            return Vec::new();
        };
        let limits = self.limits_of(surface);
        let (edge, by) = match axis {
            Axis::Vertical => (RIGHT, (delta, 0)),
            Axis::Horizontal => (BOTTOM, (0, delta)),
        };
        let frame = resize_frame(window.frame, edge, by, limits.min, limits.max);
        if frame == window.frame {
            return Vec::new();
        }

        self.set_frame(surface, frame);
        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.resizing = true;
        }
        self.ask_size(surface, (frame.width, frame.height));
        vec![surface]
    }

    /// Moves the line along the right edge, or the bottom edge, of the region
    /// of `slot`, or where it has none the line along the opposite edge, by
    /// `delta`, as far as the windows keep their constraints. It returns the
    /// windows that changed.
    fn move_line_by_key(
        &mut self,
        slot: super::tiles::Slot,
        axis: Axis,
        delta: i32,
    ) -> Vec<SurfaceId> {
        let Some(grid) = self.windows.tiles.grid(slot.group) else {
            return Vec::new();
        };
        let (first, last) = match axis {
            Axis::Vertical => (
                stretch::line_left(&grid, slot.cells),
                stretch::line_right(&grid, slot.cells),
            ),
            Axis::Horizontal => (
                stretch::line_top(&grid, slot.cells),
                stretch::line_bottom(&grid, slot.cells),
            ),
        };
        let Some((axis, index)) = last.or(first) else {
            return Vec::new();
        };

        let wanted = grid.line_position(axis, index, self.work_area()) + delta;
        let moved = self.move_group_line(slot.group, &grid, &[(axis, index, wanted)]);
        if !moved.is_empty() {
            let until = self.clock() + END_AFTER;
            let hover = &mut self.windows.tiles.hover.borrow_mut();
            hover.keyboard = Some(((slot.group, axis, index), until));
        }
        moved
    }

    /// Tells the clients of the windows that a keyboard resize resized their
    /// final sizes, without the state `resizing`, at once, when one second
    /// has passed since the last press.
    pub fn expire_key_resizes(&mut self) {
        let due = self
            .key_resize
            .as_ref()
            .is_some_and(|k| k.until <= self.clock());
        if !due {
            return;
        }
        let Some(key) = self.key_resize.take() else {
            return;
        };

        // A grab that holds a window ends its resize itself; the other
        // windows get their final configure now.
        for id in key.windows {
            if self.grab_holds(id) {
                continue;
            }
            let xdg = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut());
            if xdg.is_some_and(|x| std::mem::take(&mut x.resizing)) {
                self.send_final_size(id);
            }
        }
    }

    /// Whether the pointer grab that goes on holds the window of `surface`:
    /// it resizes it, or moves a line of the group whose region it holds.
    fn grab_holds(&self, surface: SurfaceId) -> bool {
        let group = match &self.pointer.grab {
            Some(super::seat::Grab::Resize(r)) => {
                if r.surface == surface {
                    return true;
                }
                r.tiled.map(|t| t.group)
            }
            Some(super::seat::Grab::Handle(h)) => Some(h.group),
            _ => None,
        };
        group.is_some_and(|g| self.windows.tiles.members(g).contains(&surface))
    }

    /// When, in milliseconds of the monotonic clock, the keyboard resize
    /// that goes on ends, if one does.
    pub fn next_key_resize_end(&self) -> Option<u64> {
        self.key_resize.as_ref().map(|k| k.until)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tiles::tests::grouped;
    use super::*;
    use crate::server::Rect;

    fn resizing(server: &Server, id: SurfaceId) -> bool {
        server.surfaces[&id].xdg.as_ref().unwrap().resizing
    }

    fn frame(server: &Server, id: SurfaceId) -> Rect {
        server
            .windows()
            .into_iter()
            .find(|w| w.surface == id)
            .unwrap()
            .frame
    }

    /// The server of `grouped` with its two windows fitted, and the window 1
    /// focused.
    fn fitted() -> Server {
        let mut server = grouped();
        for id in [1, 3] {
            server.fit_to_slot(id);
        }
        server.set_clock(5_000);
        server.focus_keyboard(Some(1));
        server
    }

    /// Presses Super, Shift and `key`, and lets them go.
    fn press(server: &mut Server, key: u32) {
        for k in [125, 42, key] {
            server.keyboard_key(k, true, 0, Default::default());
        }
        for k in [key, 42, 125] {
            server.keyboard_key(k, false, 0, Default::default());
        }
    }

    const LEFT: u32 = 105;
    const RIGHT_KEY: u32 = 106;
    const UP: u32 = 103;
    const DOWN: u32 = 108;

    #[test]
    fn right_and_left_move_the_right_edge_of_a_floating_window_by_12() {
        let mut server = fitted();
        let slot = server.with_window(2, |w| w.place.slot()).flatten();
        assert!(slot.is_none());
        server.focus_keyboard(Some(2));
        let start = frame(&server, 2);
        press(&mut server, RIGHT_KEY);
        assert_eq!(frame(&server, 2).width, start.width + 12);
        assert_eq!(frame(&server, 2).x, start.x);
        assert!(resizing(&server, 2));
        press(&mut server, LEFT);
        press(&mut server, LEFT);
        assert_eq!(frame(&server, 2).width, start.width - 12);
        press(&mut server, DOWN);
        assert_eq!(frame(&server, 2).height, start.height + 12);
        press(&mut server, UP);
        press(&mut server, UP);
        assert_eq!(frame(&server, 2).height, start.height - 12);
    }

    #[test]
    fn the_edge_of_a_floating_window_is_not_limited_by_the_work_area_but_by_its_sizes() {
        let mut server = fitted();
        server.focus_keyboard(Some(2));
        server.move_window(2, 1270, 100);
        press(&mut server, RIGHT_KEY);
        assert_eq!(frame(&server, 2).width, 412);
        assert_eq!(frame(&server, 2).x, 1270);

        let xdg = server.surfaces.get_mut(&2).unwrap().xdg.as_mut().unwrap();
        xdg.max_size = (415, 0);
        press(&mut server, RIGHT_KEY);
        assert_eq!(frame(&server, 2).width, 415);
        press(&mut server, RIGHT_KEY);
        assert_eq!(frame(&server, 2).width, 415);
    }

    #[test]
    fn the_deadline_moves_to_1000_ms_after_each_press_and_the_final_configure_goes_at_it() {
        let mut server = fitted();
        server.focus_keyboard(Some(2));
        press(&mut server, RIGHT_KEY);
        assert_eq!(server.next_key_resize_end(), Some(6_000));
        server.set_clock(5_900);
        press(&mut server, RIGHT_KEY);
        assert_eq!(server.next_key_resize_end(), Some(6_900));

        server.set_clock(6_899);
        server.expire_key_resizes();
        assert!(resizing(&server, 2));
        server.set_clock(6_900);
        server.expire_key_resizes();
        assert!(!resizing(&server, 2));
        assert_eq!(server.next_key_resize_end(), None);
    }

    #[test]
    fn a_window_in_a_slot_moves_the_line_on_its_side_or_the_opposite_one() {
        let mut server = fitted();
        // The left half: Right moves the line on its right edge to the right.
        press(&mut server, RIGHT_KEY);
        assert_eq!(frame(&server, 1).width, 631 + 12);
        assert_eq!(frame(&server, 3).x, 643 + 12);
        assert!(resizing(&server, 1) && resizing(&server, 3));
        press(&mut server, LEFT);
        press(&mut server, LEFT);
        assert_eq!(frame(&server, 1).width, 631 - 12);

        // The right half has no line on its right edge: Right moves the
        // line on its left edge to the right, which makes it smaller.
        server.focus_keyboard(Some(3));
        press(&mut server, RIGHT_KEY);
        assert_eq!(frame(&server, 1).width, 631);
        press(&mut server, LEFT);
        assert_eq!(frame(&server, 1).width, 631 - 12);
        assert!(
            server
                .with_window(3, |w| w.place.slot())
                .flatten()
                .is_some()
        );

        // A half has no line along its bottom or its top edge.
        let before = frame(&server, 3);
        press(&mut server, DOWN);
        press(&mut server, UP);
        assert_eq!(frame(&server, 3), before);
    }

    #[test]
    fn the_end_tells_every_window_that_the_lines_resized() {
        let mut server = fitted();
        press(&mut server, RIGHT_KEY);
        server.set_clock(6_000);
        server.expire_key_resizes();
        assert!(!resizing(&server, 1) && !resizing(&server, 3));
    }

    #[test]
    fn a_grab_on_another_window_does_not_hold_back_the_final_configure() {
        let mut server = fitted();
        server.focus_keyboard(Some(2));
        press(&mut server, RIGHT_KEY);
        assert!(resizing(&server, 2));
        server.start_move(1, 0x110);
        assert!(server.grabbing());

        server.set_clock(6_000);
        server.expire_key_resizes();
        assert!(!resizing(&server, 2));
    }

    #[test]
    fn a_maximized_window_changes_nothing() {
        let mut server = fitted();
        server.focus_keyboard(Some(2));
        server.maximize_window(2);
        let before = frame(&server, 2);
        press(&mut server, RIGHT_KEY);
        assert_eq!(frame(&server, 2), before);
        assert!(!resizing(&server, 2));
        assert_eq!(server.next_key_resize_end(), None);
    }
}
