//! What the commitment of an intent would give, which the compositor shows as
//! a ghost while the intent is pending (MIKSPEC-0110.R22): worked out by the
//! solver of `solve.rs`, from the plan that the commitment makes, without
//! changing anything.

use super::solve::{self, Class, Intent, State, WindowId};
use super::{Rect, Server};

/// The frames that a commitment would give: the region of the window and
/// those of the other windows that it moves (MIKSPEC-0110.R22).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub frames: Vec<Rect>,
}

/// What the intent `intent` of `window` would give in `state`, or none when
/// it has no valid placement or changes nothing, so that nothing is shown for
/// it (MIKSPEC-0110.R22). The frames are those of the plan that
/// `solve::solve` makes, which the commitment makes too: the regions that
/// change, with the window's first, and for a maximization the frame that
/// maximizing gives.
pub fn preview_of(state: &State, window: WindowId, intent: Intent) -> Option<Preview> {
    let plan = solve::solve(state, window, intent)?;
    if plan.class == Class::Keep {
        return None;
    }
    let frames = if plan.maximize.is_some() {
        let min = state.window(window)?.limits.min;
        vec![Server::maximized_frame(state.area, min)]
    } else {
        plan.frames(state).into_iter().map(|(_, r)| r).collect()
    };
    (!frames.is_empty()).then_some(Preview { frames })
}

#[cfg(test)]
mod tests {
    use super::super::grid::{Grid, Kind};
    use super::super::solve::{Group, Limits, Seat, Want, WindowState, cell::*};
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 1000,
        height: 600,
    };

    fn window(id: WindowId, group: Option<u32>, limits: Limits) -> WindowState {
        WindowState {
            id,
            frame: Rect {
                x: 100,
                y: 100,
                width: 300,
                height: 300,
            },
            limits,
            group,
            minimized: false,
            maximized: false,
            fullscreen: false,
        }
    }

    fn state(seats: &[(WindowId, u8)], free: &[WindowId]) -> State {
        let seats: Vec<Seat> = seats
            .iter()
            .map(|&(window, cells)| Seat { window, cells })
            .collect();
        let mut stack: Vec<WindowState> = seats
            .iter()
            .map(|s| window(s.window, Some(1), Limits::NONE))
            .collect();
        stack.extend(free.iter().map(|&id| window(id, None, Limits::NONE)));
        State {
            area: AREA,
            groups: group_of(seats),
            stack,
        }
    }

    fn group_of(seats: Vec<Seat>) -> Vec<Group> {
        let grid = Grid::new(Kind::Quarters, AREA);
        let group = Group { id: 1, grid, seats };
        vec![group]
            .into_iter()
            .filter(|g| !g.seats.is_empty())
            .collect()
    }

    fn place(cells: u8) -> Intent {
        Intent::Place(Want::quarters(cells))
    }

    #[test]
    fn a_free_window_that_takes_a_half_shows_the_region_that_it_gets() {
        let state = state(&[], &[1]);
        let grid = Grid::new(Kind::Quarters, AREA);
        let preview = preview_of(&state, 1, place(LEFT)).unwrap();
        assert_eq!(preview.frames, vec![grid.region_rect(LEFT, AREA)]);
    }

    #[test]
    fn an_exchange_shows_the_frames_of_both_windows() {
        let state = state(&[(1, UL), (2, UR)], &[]);
        let grid = Grid::new(Kind::Quarters, AREA);
        let preview = preview_of(&state, 1, place(UR)).unwrap();
        assert_eq!(
            preview.frames,
            vec![grid.region_rect(UR, AREA), grid.region_rect(UL, AREA)]
        );
    }

    #[test]
    fn what_is_shown_is_what_the_plan_of_the_commitment_gives() {
        let state = state(&[(1, LEFT), (2, UR), (3, LR)], &[]);
        let plan = solve::solve(&state, 1, place(RIGHT)).unwrap();
        let given: Vec<Rect> = plan.frames(&state).into_iter().map(|(_, r)| r).collect();
        assert!(given.len() > 1);
        assert_eq!(preview_of(&state, 1, place(RIGHT)).unwrap().frames, given);
    }

    #[test]
    fn a_maximization_shows_the_maximized_frame() {
        let mut state = state(&[], &[1]);
        state.stack[0].limits.min = (400, 300);
        let preview = preview_of(&state, 1, Intent::Maximize).unwrap();
        assert_eq!(
            preview.frames,
            vec![Server::maximized_frame(AREA, (400, 300))]
        );
    }

    #[test]
    fn nothing_is_shown_for_a_keep_or_for_an_intent_that_is_not_valid() {
        // The window already holds the region.
        let held = state(&[(1, LEFT)], &[]);
        assert_eq!(preview_of(&held, 1, place(LEFT)), None);

        // A region that breaks the limits of the window gives no placement.
        let mut wide = state(&[], &[1]);
        wide.stack[0].limits.min = (800, 0);
        assert_eq!(preview_of(&wide, 1, place(LEFT)), None);
        assert!(preview_of(&wide, 1, Intent::Maximize).is_some());
        assert_eq!(preview_of(&wide, 9, place(LEFT)), None);
    }
}
