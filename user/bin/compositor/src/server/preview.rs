//! What the commitment of an intent would give, which the compositor shows as
//! a ghost while the intent is pending (MIKSPEC-0110.R22): worked out by the
//! solver of `solve.rs`, from the plan that the commitment makes, without
//! changing anything.

use super::handles::{FADE, ease_out};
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

/// A preview that is shown or is going, with the fade between not shown and
/// shown.
#[derive(Debug)]
struct Fading {
    preview: Preview,
    wanted: bool,
    from: f32,
    changed_at: u64,
}

impl Fading {
    /// How much of the preview shows at `now`.
    fn opacity(&self, now: u64) -> f32 {
        let t = now.saturating_sub(self.changed_at) as f32 / FADE as f32;
        let to = if self.wanted { 1.0 } else { 0.0 };
        self.from + (to - self.from) * ease_out(t)
    }

    /// Starts the fade towards `wanted` from where it is.
    fn go(&mut self, wanted: bool, now: u64) {
        if self.wanted != wanted {
            (self.from, self.changed_at, self.wanted) = (self.opacity(now), now, wanted);
        }
    }

    fn settled(&self, now: u64) -> bool {
        now.saturating_sub(self.changed_at) >= FADE
    }
}

/// What the compositor shows of the release while a window is moved, and the
/// fades of it: the preview that the release would give, which fades in, and
/// those that it replaced, which fade out while it does, so that what is
/// shown appears and disappears with a fade (MIKSPEC-0110.R22).
#[derive(Debug, Default)]
pub(super) struct Shown {
    fading: Vec<Fading>,
    animating: bool,
}

/// How many previews show at once: the one that is wanted and the one that
/// it replaced.
const AT_ONCE: usize = 2;

impl Shown {
    /// Takes the preview that a release would give at `now`, or none, and
    /// returns the previews that show with how much of each. With
    /// `reduce_motion` they appear and go at once.
    pub(super) fn step(
        &mut self,
        preview: Option<Preview>,
        now: u64,
        reduce_motion: bool,
    ) -> Vec<(Preview, f32)> {
        for fading in &mut self.fading {
            let wanted = preview.as_ref() == Some(&fading.preview);
            fading.go(wanted, now);
        }
        if let Some(preview) = preview
            && !self.fading.iter().any(|f| f.preview == preview)
        {
            self.fading.push(Fading {
                preview,
                wanted: true,
                from: 0.0,
                changed_at: now,
            });
        }

        // What has gone is forgotten, and only the previews that are
        // newest stay when more than two would show.
        self.fading
            .retain(|f| f.wanted || !(f.settled(now) || reduce_motion));
        while self.fading.len() > AT_ONCE {
            let gone = self.fading.iter().position(|f| !f.wanted).unwrap_or(0);
            self.fading.remove(gone);
        }
        self.animating = !reduce_motion && self.fading.iter().any(|f| !f.settled(now));

        self.fading
            .iter()
            .map(|f| {
                let opacity = match (reduce_motion, f.wanted) {
                    (true, wanted) => f32::from(u8::from(wanted)),
                    (false, _) => f.opacity(now),
                };
                (f.preview.clone(), opacity)
            })
            .filter(|(_, opacity)| *opacity > 0.0)
            .collect()
    }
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

    fn preview(x: i32) -> Preview {
        Preview {
            frames: vec![Rect {
                x,
                y: 0,
                width: 100,
                height: 50,
            }],
        }
    }

    /// The previews that show, as their x and how much of each.
    fn opacity(shown: &mut Shown, now: u64, wanted: Option<i32>, reduce: bool) -> Vec<(i32, f32)> {
        shown
            .step(wanted.map(preview), now, reduce)
            .into_iter()
            .map(|(p, o)| (p.frames[0].x, o))
            .collect()
    }

    fn only(shown: &mut Shown, now: u64, wanted: Option<i32>) -> f32 {
        opacity(shown, now, wanted, false)
            .first()
            .map_or(0.0, |&(_, o)| o)
    }

    #[test]
    fn a_preview_fades_in_and_out_over_the_time_of_the_animations() {
        let mut shown = Shown::default();
        assert!(opacity(&mut shown, 0, None, false).is_empty());

        // It starts at nothing, follows the ease-out curve and is whole after
        // 200 milliseconds (MIKSPEC-0110.R22).
        assert_eq!(only(&mut shown, 1_000, Some(1)), 0.0);
        assert!(shown.animating);
        let half = only(&mut shown, 1_100, Some(1));
        assert!((half - ease_out(0.5)).abs() < 1e-6, "{half}");
        assert_eq!(only(&mut shown, 1_200, Some(1)), 1.0);
        assert!(!shown.animating);

        // It goes the same way, and is gone when the fade ends.
        assert_eq!(only(&mut shown, 1_300, None), 1.0);
        assert!(shown.animating);
        let later = only(&mut shown, 1_400, None);
        assert!(later < 1.0 && later > 0.0);
        assert_eq!(only(&mut shown, 1_500, None), 0.0);
        assert!(shown.fading.is_empty() && !shown.animating);
    }

    #[test]
    fn another_preview_fades_in_while_the_old_one_fades_out() {
        let mut shown = Shown::default();
        only(&mut shown, 0, Some(1));
        assert_eq!(only(&mut shown, 200, Some(1)), 1.0);

        // The old one goes down from where it is and the new one comes up
        // from nothing (MIKSPEC-0110.R22).
        let at_start = opacity(&mut shown, 250, Some(2), false);
        assert_eq!(at_start, vec![(1, 1.0)]);
        let halfway = opacity(&mut shown, 350, Some(2), false);
        let [(1, old), (2, new)] = halfway[..] else {
            panic!("{halfway:?}");
        };
        assert!((old - (1.0 - ease_out(0.5))).abs() < 1e-6, "{old}");
        assert!((new - ease_out(0.5)).abs() < 1e-6, "{new}");

        // When the fade ends only the new one is left.
        let later = opacity(&mut shown, 450, Some(2), false);
        assert_eq!(later, vec![(2, 1.0)]);
    }

    #[test]
    fn no_more_than_two_previews_show_at_once() {
        let mut shown = Shown::default();
        only(&mut shown, 0, Some(1));
        only(&mut shown, 10, Some(2));
        opacity(&mut shown, 20, Some(3), false);
        assert_eq!(shown.fading.len(), 2);
        assert!(shown.fading.iter().any(|f| f.preview == preview(3)));
        let later = opacity(&mut shown, 120, Some(3), false);
        assert_eq!(later.len(), 2, "{later:?}");
    }

    #[test]
    fn a_preview_that_comes_back_while_it_goes_fades_in_from_where_it_is() {
        let mut shown = Shown::default();
        only(&mut shown, 0, Some(1));
        only(&mut shown, 200, Some(1));
        only(&mut shown, 300, None);
        let low = only(&mut shown, 400, None);
        let back = only(&mut shown, 400, Some(1));
        assert!((back - low).abs() < 1e-6);
        assert!(only(&mut shown, 500, Some(1)) > back);
    }

    #[test]
    fn with_reduced_motion_a_preview_appears_and_goes_at_once() {
        let mut shown = Shown::default();
        assert_eq!(opacity(&mut shown, 1_000, Some(1), true), vec![(1, 1.0)]);
        assert!(!shown.animating);

        // Another one replaces it at once, and none leaves none.
        assert_eq!(opacity(&mut shown, 1_001, Some(2), true), vec![(2, 1.0)]);
        assert!(opacity(&mut shown, 1_002, None, true).is_empty());
        assert!(shown.fading.is_empty() && !shown.animating);
    }
}
