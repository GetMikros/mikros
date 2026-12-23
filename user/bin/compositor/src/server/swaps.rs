//! The swap targets that show while a window is moved (MIKSPEC-0110.R27): on
//! every region that a window holds in a group that the swap is valid for, a
//! rounded rectangle centered on the region, whose hit area is the box of 96
//! by 96 pixels around its center, over which a release swaps the moved window
//! with the window of the region. Which swaps are valid is the solver's
//! (`solve::swap`), so that the targets, the ghost and the release agree.

use super::grabs::Move;
use super::preview::RADIUS;
use super::solve::{self, Intent, State, WindowId};
use super::{Rect, Server};

/// The side of the box of a swap target, which is its hit area, in logical
/// pixels.
const SIDE: i32 = 96;

/// A swap target: the window whose region it is on, and where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwapTarget {
    pub window: WindowId,
    pub rect: Rect,
    /// The radius of the corners that it is drawn with, the one of the
    /// outlines of previews.
    pub radius: i32,
}

/// The swap targets for the window `moved`, which began its move with its
/// frame at `began`: one for each window that it could swap with now.
pub fn swap_targets(state: &State, moved: WindowId, began: (i32, i32)) -> Vec<SwapTarget> {
    let mut targets = Vec::new();
    for group in &state.groups {
        for seat in &group.seats {
            if solve::swap(state, moved, seat.window, began).is_none() {
                continue;
            }
            let region = group.grid.region_rect(seat.cells, state.area);
            targets.push(SwapTarget {
                window: seat.window,
                rect: Rect {
                    x: region.x + (region.width - SIDE) / 2,
                    y: region.y + (region.height - SIDE) / 2,
                    width: SIDE,
                    height: SIDE,
                },
                radius: RADIUS,
            });
        }
    }
    targets
}

/// The window whose swap target `point` is over, the nearest to the center of
/// its target when it is over several.
pub fn swap_at(
    state: &State,
    moved: WindowId,
    began: (i32, i32),
    point: (i32, i32),
) -> Option<WindowId> {
    let over = |t: &SwapTarget| {
        let r = t.rect;
        point.0 >= r.x && point.0 < r.x + r.width && point.1 >= r.y && point.1 < r.y + r.height
    };
    let from_center = |t: &SwapTarget| {
        let dx = i64::from(point.0 - (t.rect.x + t.rect.width / 2));
        let dy = i64::from(point.1 - (t.rect.y + t.rect.height / 2));
        dx * dx + dy * dy
    };
    swap_targets(state, moved, began)
        .into_iter()
        .filter(over)
        .min_by_key(from_center)
        .map(|t| t.window)
}

impl Server {
    /// The swap intent of the swap target at `point` for the window that
    /// `moving` moves.
    pub(super) fn swap_intent(&self, moving: &Move, point: (i32, i32)) -> Option<Intent> {
        let state = self.solver_state();
        let with = swap_at(&state, moving.surface, moving.began, point)?;
        Some(Intent::Swap {
            with,
            from: moving.began,
        })
    }

    /// The swap targets that show now, which are none unless a window is
    /// moved.
    pub fn swap_targets(&self) -> Vec<SwapTarget> {
        let Some(moving) = self.pointer.moving() else {
            return Vec::new();
        };
        swap_targets(&self.solver_state(), moving.surface, moving.began)
    }
}

#[cfg(test)]
mod tests {
    use super::super::grid::{Grid, Kind};
    use super::super::solve::{Group, Limits, Seat, WindowState, cell::*};
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 1000,
        height: 600,
    };

    fn window(id: WindowId, group: Option<u32>) -> WindowState {
        WindowState {
            id,
            frame: Rect {
                x: 10,
                y: 10,
                width: 300,
                height: 300,
            },
            limits: Limits::NONE,
            group,
            minimized: false,
            maximized: false,
            fullscreen: false,
        }
    }

    /// The group 1 with the windows 1 at the upper left and 2 at the upper
    /// right and a floating window 9.
    fn state() -> State {
        let seats = vec![
            Seat {
                window: 1,
                cells: UL,
            },
            Seat {
                window: 2,
                cells: UR,
            },
        ];
        let grid = Grid::new(Kind::Quarters, AREA);
        State {
            area: AREA,
            groups: vec![Group { id: 1, grid, seats }],
            stack: vec![window(1, Some(1)), window(2, Some(1)), window(9, None)],
        }
    }

    fn center(target: &SwapTarget) -> (i32, i32) {
        (target.rect.x + 48, target.rect.y + 48)
    }

    #[test]
    fn a_target_is_a_square_centered_on_a_held_region() {
        let state = state();
        let targets = swap_targets(&state, 9, (0, 0));
        assert_eq!(targets.iter().map(|t| t.window).collect::<Vec<_>>(), [1, 2]);
        // The upper left quarter is 491 by 291 from (6, 6).
        assert_eq!(
            targets[0].rect,
            Rect {
                x: 6 + (491 - 96) / 2,
                y: 6 + (291 - 96) / 2,
                width: 96,
                height: 96
            }
        );
    }

    #[test]
    fn a_target_is_drawn_with_the_radius_of_the_previews() {
        let targets = swap_targets(&state(), 9, (0, 0));
        assert!(targets.iter().all(|t| t.radius == RADIUS && t.radius > 0));
    }

    #[test]
    fn a_window_of_the_group_has_no_target_on_its_own_or_a_region_that_is_not_equivalent() {
        let mut state = state();
        let own: Vec<_> = swap_targets(&state, 1, (0, 0))
            .iter()
            .map(|t| t.window)
            .collect();
        assert_eq!(own, [2]);
        state.groups[0].seats[1].cells = RIGHT;
        assert_eq!(swap_targets(&state, 1, (0, 0)), []);
    }

    #[test]
    fn no_target_shows_on_a_group_with_a_maximized_window() {
        let mut state = state();
        state.stack[0].maximized = true;
        assert_eq!(swap_targets(&state, 9, (0, 0)), []);
    }

    #[test]
    fn the_pointer_over_a_target_gives_its_window() {
        let state = state();
        let second = swap_targets(&state, 9, (0, 0))[1];
        assert_eq!(swap_at(&state, 9, (0, 0), center(&second)), Some(2));
        let edge = (second.rect.x + 96, second.rect.y);
        assert_eq!(swap_at(&state, 9, (0, 0), edge), None);
        assert_eq!(
            swap_at(&state, 9, (0, 0), (second.rect.x, second.rect.y)),
            Some(2)
        );
    }

    fn server() -> Server {
        use super::super::windows::tests::toplevel;
        use super::super::xdg::XdgState;
        let mut server = Server::new();
        server.set_screen((1280, 800));
        for id in [1, 2, 3] {
            toplevel(&mut server, id, 10 + id, (400, 300));
            let xdg = XdgState::windowed(None, false);
            server.surfaces.get_mut(&id).unwrap().xdg = Some(xdg);
        }
        server.snap(1, LEFT);
        server.raise(1);
        server.snap(2, RIGHT);
        server.move_window(3, 300, 300);
        server.set_clock(1_000);
        server
    }

    #[test]
    fn the_release_over_a_target_gives_what_the_ghost_showed() {
        let mut server = server();
        let before = server
            .windows()
            .iter()
            .find(|w| w.surface == 2)
            .unwrap()
            .frame;
        server.pointer_motion(400.0, 400.0, 1);
        server.start_move(3, super::super::grabs::BTN_LEFT);
        let target = server
            .swap_targets()
            .into_iter()
            .find(|t| t.window == 2)
            .unwrap();
        let (x, y) = center(&target);
        server.pointer_motion(f64::from(x), f64::from(y), 2);
        server.previews();
        server.set_clock(server.clock() + 200);
        let shown = server.previews();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].0.frames.len(), 2);
        assert_eq!(shown[0].0.frames[0], before);

        assert!(server.end_move(super::super::grabs::BTN_LEFT));
        let frame = |id| {
            server
                .windows()
                .iter()
                .find(|w| w.surface == id)
                .unwrap()
                .frame
        };
        assert_eq!(frame(3), before);
        assert_eq!(shown[0].0.frames[1], frame(2));
        assert_eq!(server.cells_of(3), Some(RIGHT));
        assert_eq!(server.cells_of(2), None);
    }

    #[test]
    fn a_snap_target_takes_precedence_over_a_swap_target() {
        let mut server = server();
        server.pointer_motion(400.0, 400.0, 1);
        server.start_move(3, super::super::grabs::BTN_LEFT);
        // A point at the left edge is over no swap target, and at the edge
        // the snap target is the intent.
        let moving = server.pointer.moving().unwrap();
        let intent = server.target_intent(&moving, (2, 400));
        assert!(matches!(intent, Some(Intent::Place(_))));
        assert_eq!(
            server.target_intent(&moving, (640, 3)),
            Some(Intent::Maximize)
        );
    }
}
