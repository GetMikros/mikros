//! The handles on the gaps of tile groups (MIKSPEC-0074.R39): a press at a
//! gap, or within a few pixels of it, drags the handle, which changes the
//! ratio of the split that the gap belongs to, so that the windows beside it
//! are resized together.

use super::layout::Direction;
use super::{Rect, Server, SurfaceId};

/// How near to a gap a press starts the drag of its handle, in logical
/// pixels.
const NEAR: i32 = 4;

/// How far a keyboard move of a split goes, in logical pixels.
const STEP: i32 = 24;

/// The evdev code of the primary button.
const BTN_LEFT: u32 = 0x110;

/// A handle that the pointer drags.
#[derive(Clone, Debug)]
pub(super) struct Handle {
    group: u32,
    path: Vec<bool>,
    direction: Direction,
    button: u32,
}

/// Whether `point` lies in `rect` grown by `slop` on every side.
fn near(rect: Rect, point: (i32, i32), slop: i32) -> bool {
    point.0 >= rect.x - slop
        && point.0 < rect.x + rect.width + slop
        && point.1 >= rect.y - slop
        && point.1 < rect.y + rect.height + slop
}

impl Server {
    /// The gap of a tile group within `slop` of `point`, with the group and
    /// the path of its split, unless a window that is not of the group lies
    /// above the group at `point` (MIKSPEC-0074.R39).
    fn handle_at(&self, point: (i32, i32), slop: i32) -> Option<(u32, Vec<bool>, Direction)> {
        let stack = self.windows();

        for (group, gap) in self.windows.tiles.gaps(self.work_area()) {
            if !near(gap.rect, point, slop) {
                continue;
            }
            let members = self.windows.tiles.members(group);
            let top = stack.iter().rposition(|w| members.contains(&w.surface));
            let covered = top.is_some_and(|top| {
                stack[top + 1..].iter().any(|w| {
                    !w.minimized && !members.contains(&w.surface) && near(w.frame, point, 0)
                })
            });
            if !covered {
                return Some((group, gap.path, gap.direction));
            }
        }
        None
    }

    /// Starts the drag of the handle that a press of `button` is at, and
    /// says whether it did, which no client gets.
    pub(super) fn press_handle(&mut self, button: u32) -> bool {
        if button != BTN_LEFT || self.grabbing() {
            return false;
        }
        let point = (self.pointer.x as i32, self.pointer.y as i32);
        let Some((group, path, direction)) = self.handle_at(point, NEAR) else {
            return false;
        };

        self.pointer.handle = Some(Handle {
            group,
            path,
            direction,
            button,
        });
        self.leave_pointer_focus();
        true
    }

    /// The minimum size that the client of `surface` set.
    fn min_size_of(&self, surface: SurfaceId) -> (i32, i32) {
        let xdg = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref());
        xdg.map_or((0, 0), |x| x.min_size)
    }

    /// Moves the gap that the pointer drags to the pointer, and resizes the
    /// windows of its group to the slots that follow, and says whether a
    /// handle is dragged.
    pub(super) fn handle_with_pointer(&mut self) -> bool {
        let Some(handle) = self.pointer.handle.clone() else {
            return false;
        };
        let to = match handle.direction {
            Direction::Vertical => self.pointer.x,
            Direction::Horizontal => self.pointer.y,
        };

        let area = self.work_area();
        let min = |surface| self.min_size_of(surface);
        let changed = self
            .windows
            .tiles
            .drag(handle.group, &handle.path, to, area, &min);
        if changed {
            for id in self.windows.tiles.members(handle.group) {
                self.fit_to_slot(id);
            }
        }
        true
    }

    /// Moves the split around the window of `surface` by 24 logical pixels
    /// toward the start of the group for Left and Up and toward its end for
    /// Right and Down, and says whether it changed (MIKSPEC-0074.R39).
    pub(super) fn move_split(
        &mut self,
        surface: SurfaceId,
        direction: Direction,
        back: bool,
    ) -> bool {
        let Some(slot) = self.with_window(surface, |w| w.snapped).flatten() else {
            return false;
        };
        let area = self.work_area();
        let min = |id| self.min_size_of(id);
        let delta = if back { -STEP } else { STEP };

        let Some(group) = self.windows.tiles.nudge(slot, direction, delta, area, &min) else {
            return false;
        };
        for id in self.windows.tiles.members(group) {
            self.fit_to_slot(id);
            self.send_final_size(id);
        }
        true
    }

    /// Ends the drag of a handle when `button` is the button that dragged it,
    /// and says whether it did. The clients of the windows are told their
    /// final sizes at once (MIKSPEC-0074.R30).
    pub(super) fn end_handle(&mut self, button: u32) -> bool {
        let Some(handle) = self.pointer.handle.take_if(|h| h.button == button) else {
            return false;
        };
        for id in self.windows.tiles.members(handle.group) {
            self.send_final_size(id);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::tiles::tests::grouped;
    use super::*;

    fn frame(server: &Server, surface: SurfaceId) -> Rect {
        server
            .windows()
            .into_iter()
            .find(|w| w.surface == surface)
            .unwrap()
            .frame
    }

    /// The server of the group of the windows 1 and 3, fitted to their
    /// slots, with the window 2 below them.
    fn fitted() -> Server {
        let mut server = grouped();
        for id in [1, 3] {
            server.fit_to_slot(id);
        }
        server
    }

    #[test]
    fn dragging_a_gap_resizes_the_windows_beside_it_together() {
        let mut server = fitted();
        assert_eq!(
            frame(&server, 1),
            Rect {
                x: 6,
                y: 6,
                width: 631,
                height: 788
            }
        );
        // The gap is at 637 to 643; a press within 4 pixels of it is the
        // handle's, even on the edge of a window.
        server.pointer_motion(634.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle.is_some());

        server.pointer_motion(400.0, 400.0, 3);
        assert_eq!(frame(&server, 1).width, 400 - 3 - 6);
        assert_eq!(frame(&server, 3).x, 400 + 3);
        assert_eq!(frame(&server, 3).width, 1280 - 6 - 403);
        server.pointer_button(BTN_LEFT, false, 4);
        assert!(server.pointer.handle.is_none());
    }

    fn chord(server: &mut Server, keys: &[u32]) {
        for &key in keys {
            server.keyboard_key(key, true, 0, Default::default());
        }
        for &key in keys.iter().rev() {
            server.keyboard_key(key, false, 0, Default::default());
        }
    }

    #[test]
    fn super_ctrl_and_an_arrow_move_the_split_of_the_focused_window_by_24_pixels() {
        let mut server = fitted();
        server.focus_keyboard(Some(1));
        chord(&mut server, &[125, 29, 106]);
        assert_eq!(frame(&server, 1).width, 631 + 24);
        assert_eq!(frame(&server, 3).x, 643 + 24);
        chord(&mut server, &[125, 29, 105]);
        chord(&mut server, &[125, 29, 105]);
        assert_eq!(frame(&server, 1).width, 631 - 24);
        // The window on the other side moves the same split the same way.
        server.focus_keyboard(Some(3));
        chord(&mut server, &[125, 29, 106]);
        assert_eq!(frame(&server, 1).width, 631);
        // Up and Down have no horizontal split to move here.
        chord(&mut server, &[125, 29, 108]);
        assert_eq!(frame(&server, 1).width, 631);
        assert_eq!(frame(&server, 1).height, 788);
    }

    #[test]
    fn a_press_far_from_a_gap_is_not_a_handle() {
        let mut server = fitted();
        server.pointer_motion(500.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle.is_none());
        server.pointer_button(BTN_LEFT, false, 3);
        server.pointer_motion(648.0, 400.0, 4);
        server.pointer_button(BTN_LEFT, true, 5);
        assert!(server.pointer.handle.is_none());
    }

    #[test]
    fn a_window_that_is_not_of_the_group_above_it_keeps_the_press() {
        let mut server = fitted();
        server.raise(2);
        server.move_window(2, 600, 300);
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle.is_none());
    }

    #[test]
    fn the_handle_stops_where_a_window_keeps_its_minimum_size() {
        let mut server = fitted();
        server
            .surfaces
            .get_mut(&3)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .min_size = (500, 0);
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        server.pointer_motion(1200.0, 400.0, 3);
        assert_eq!(frame(&server, 3).width, 500);
        server.pointer_button(BTN_LEFT, false, 4);
    }
}
