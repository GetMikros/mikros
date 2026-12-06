//! The arrangements of the layout picker and the slots in them
//! (MIKSPEC-0110.R21): which a window can be placed in, and the intent that a
//! slot gives, which the solver resolves like any other intent
//! (MIKSPEC-0110.R13) and which the ghost of a hovered slot shows through
//! `preview::preview_of` (MIKSPEC-0110.R22).

use super::grid::Kind;
use super::solve::{self, Intent, Lines, State, Want, WindowId, cell::*};

/// An arrangement of the picker: the regions of its slots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrangement {
    pub slots: &'static [Want],
}

const fn quarters(cells: u8, lines: Lines) -> Want {
    Want {
        kind: Kind::Quarters,
        cells,
        lines,
    }
}

const fn arrangement(slots: &'static [Want]) -> Arrangement {
    Arrangement { slots }
}

const fn even(cells: u8) -> Want {
    quarters(cells, Lines::Even)
}

const fn thirds(column: usize) -> Want {
    Want {
        kind: Kind::Thirds,
        cells: third(column),
        lines: Lines::Even,
    }
}

/// The arrangements that the picker shows, in this order: two columns of equal
/// width, two rows of equal height, two columns of 70 and 30 percent and of
/// 30 and 70 percent, one half with two quarters in each of its four
/// positions, four quarters, and three columns of equal width. The 70 and 30
/// percent give the first vertical line of a new group.
pub const ARRANGEMENTS: [Arrangement; 10] = [
    arrangement(&[even(LEFT), even(RIGHT)]),
    arrangement(&[even(TOP), even(BOTTOM)]),
    arrangement(&[
        quarters(LEFT, Lines::First(0.7)),
        quarters(RIGHT, Lines::First(0.7)),
    ]),
    arrangement(&[
        quarters(LEFT, Lines::First(0.3)),
        quarters(RIGHT, Lines::First(0.3)),
    ]),
    arrangement(&[even(LEFT), even(UR), even(LR)]),
    arrangement(&[even(RIGHT), even(UL), even(LL)]),
    arrangement(&[even(TOP), even(LL), even(LR)]),
    arrangement(&[even(BOTTOM), even(UL), even(UR)]),
    arrangement(&[even(UL), even(UR), even(LL), even(LR)]),
    arrangement(&[thirds(0), thirds(1), thirds(2)]),
];

/// The intent that a release over, or a click on, the slot `slot` of the
/// arrangement `arrangement` gives (MIKSPEC-0110.R21).
pub fn slot_intent(arrangement: usize, slot: usize) -> Option<Intent> {
    let want = ARRANGEMENTS.get(arrangement)?.slots.get(slot)?;
    Some(Intent::Place(*want))
}

/// The slots that the picker shows for `window`: for each arrangement, the
/// numbers of the slots that the solver gives a valid placement. An
/// arrangement with no such slot is left out (MIKSPEC-0110.R2,
/// MIKSPEC-0110.R21).
pub fn shown_slots(state: &State, window: WindowId) -> Vec<(usize, Vec<usize>)> {
    let valid = |arrangement, slot| {
        slot_intent(arrangement, slot).is_some_and(|i| solve::solve(state, window, i).is_some())
    };
    (0..ARRANGEMENTS.len())
        .map(|a| {
            let slots = (0..ARRANGEMENTS[a].slots.len()).filter(|&s| valid(a, s));
            (a, slots.collect::<Vec<_>>())
        })
        .filter(|(_, slots)| !slots.is_empty())
        .collect()
}

/// How long the pointer must rest on the maximize button of a window before
/// the picker shows, in the units of the server's clock
/// (MIKSPEC-0110.R21).
const REST: u64 = 1000;

/// What the picker was shown for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    /// A window is moved and the pointer is at the part of the top edge that
    /// maximizes.
    Move,
    /// The pointer has rested on the maximize button.
    Button,
}

/// Where the pointer is, and whether a window is moved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Input {
    pub moving: bool,
    /// The pointer is at the part of the top edge that gives the
    /// maximization.
    pub at_top: bool,
    pub over_picker: bool,
    pub over_button: bool,
}

impl Input {
    /// Whether the picker that `cause` showed stays.
    fn keeps(&self, cause: Cause) -> bool {
        match cause {
            Cause::Move => self.moving && (self.at_top || self.over_picker),
            Cause::Button => !self.moving && (self.over_button || self.over_picker),
        }
    }
}

/// Whether the picker shows (MIKSPEC-0110.R21): it shows while a window is
/// moved and the pointer is at the part of the top edge that maximizes, and
/// stays while the pointer is over it; and it shows when the pointer has
/// rested on a maximize button for `REST`, and stays while the pointer is
/// over the button or it. It goes when the pointer has left both, and when
/// the move ends.
#[derive(Debug, Default)]
pub struct Visibility {
    cause: Option<Cause>,
    resting_since: Option<u64>,
}

impl Visibility {
    /// Takes the state of the pointer at `now` and says whether the picker
    /// shows.
    pub fn step(&mut self, input: Input, now: u64) -> bool {
        let rests = input.over_button && !input.moving;
        self.resting_since = match (rests, self.resting_since) {
            (true, since) => since.or(Some(now)),
            (false, _) => None,
        };
        self.cause = self.cause.filter(|&c| input.keeps(c));
        if self.cause.is_none() {
            let rested = self
                .resting_since
                .is_some_and(|s| now.saturating_sub(s) >= REST);
            self.cause = if input.moving && input.at_top {
                Some(Cause::Move)
            } else {
                rested.then_some(Cause::Button)
            };
        }
        self.cause.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::super::preview::preview_of;
    use super::super::solve::{Group, Limits, Seat, WindowState};
    use super::super::{Rect, grid::Grid};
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
                x: 50,
                y: 50,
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

    fn free() -> State {
        State {
            area: AREA,
            groups: Vec::new(),
            stack: vec![window(1, None)],
        }
    }

    fn width_of(state: &State, arrangement: usize, slot: usize) -> i32 {
        let intent = slot_intent(arrangement, slot).unwrap();
        preview_of(state, 1, intent).unwrap().frames[0].width
    }

    #[test]
    fn the_picker_has_the_arrangements_with_their_slots() {
        let counts: Vec<usize> = ARRANGEMENTS.iter().map(|a| a.slots.len()).collect();
        assert_eq!(counts, [2, 2, 2, 2, 3, 3, 3, 3, 4, 3]);
        // The half with two quarters has the quarters beside it, whole.
        for a in &ARRANGEMENTS[4..8] {
            let all = a.slots.iter().fold(0, |all, w| all | w.cells);
            assert_eq!(all, 0b1111);
        }
        assert_eq!(slot_intent(0, 2), None);
        assert_eq!(slot_intent(10, 0), None);
    }

    #[test]
    fn the_slots_of_70_and_30_percent_give_the_lines_of_a_new_group() {
        let state = free();
        // Columns of 70 and 30 percent of 988 pixels, and 30 and 70.
        assert_eq!(width_of(&state, 0, 0), 491);
        assert_eq!(width_of(&state, 2, 0), 687);
        assert_eq!(width_of(&state, 2, 1), 295);
        assert_eq!(width_of(&state, 3, 0), 294);
        assert_eq!(width_of(&state, 9, 1), 325);
    }

    #[test]
    fn the_lines_of_a_group_that_exists_stay() {
        let grid = Grid::new(Kind::Quarters, AREA);
        let seat = Seat {
            window: 2,
            cells: LEFT,
        };
        let mut state = free();
        state.groups = vec![Group {
            id: 1,
            grid,
            seats: vec![seat],
        }];
        state.stack.push(window(2, Some(1)));
        // The window joins the group, whose first line is at the middle.
        assert_eq!(width_of(&state, 2, 1), 491);
    }

    #[test]
    fn a_slot_that_breaks_the_limits_of_the_window_is_not_shown() {
        let mut state = free();
        assert_eq!(shown_slots(&state, 1).len(), ARRANGEMENTS.len());
        // At least 600 wide: only the two rows and the top half keep it.
        state.stack[0].limits.min = (600, 0);
        let shown = shown_slots(&state, 1);
        assert!(shown.contains(&(1, vec![0, 1])));
        assert!(!shown.iter().any(|(a, _)| *a == 0));
        assert!(shown.contains(&(2, vec![0])));
        assert!(!shown.iter().any(|(a, _)| *a == 8 || *a == 9));
        assert!(shown.contains(&(6, vec![0])));
    }

    fn input(moving: bool, at_top: bool, over_picker: bool, over_button: bool) -> Input {
        Input {
            moving,
            at_top,
            over_picker,
            over_button,
        }
    }

    #[test]
    fn the_picker_shows_at_the_top_while_moving_and_stays_over_it() {
        let mut picker = Visibility::default();
        assert!(!picker.step(input(true, false, false, false), 0));
        assert!(picker.step(input(true, true, false, false), 10));
        // Away from the top part and over the picker it stays.
        assert!(picker.step(input(true, false, true, false), 20));
        // Over neither, it goes, and does not come back below the top.
        assert!(!picker.step(input(true, false, false, false), 30));
        assert!(!picker.step(input(true, false, true, false), 40));
    }

    #[test]
    fn the_picker_goes_when_the_move_ends() {
        let mut picker = Visibility::default();
        assert!(picker.step(input(true, true, false, false), 0));
        assert!(!picker.step(input(false, true, true, false), 10));
    }

    #[test]
    fn the_picker_shows_after_the_rest_on_the_button_and_goes_when_left() {
        let mut picker = Visibility::default();
        assert!(!picker.step(input(false, false, false, true), 100));
        assert!(!picker.step(input(false, false, false, true), 1099));
        assert!(picker.step(input(false, false, false, true), 1100));
        // Over the picker it stays, and over neither it goes.
        assert!(picker.step(input(false, false, true, false), 1200));
        assert!(!picker.step(input(false, false, false, false), 1300));
    }

    #[test]
    fn leaving_the_button_before_the_rest_starts_it_again() {
        let mut picker = Visibility::default();
        picker.step(input(false, false, false, true), 0);
        picker.step(input(false, false, false, false), 600);
        assert!(!picker.step(input(false, false, false, true), 700));
        assert!(!picker.step(input(false, false, false, true), 1500));
        assert!(picker.step(input(false, false, false, true), 1700));
    }
}
