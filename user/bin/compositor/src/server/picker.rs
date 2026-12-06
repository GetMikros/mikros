//! The arrangements of the layout picker and the slots in them
//! (MIKSPEC-0110.R21): which a window can be placed in, and the intent that a
//! slot gives, which the solver resolves like any other intent
//! (MIKSPEC-0110.R13) and which the ghost of a hovered slot shows through
//! `preview::preview_of` (MIKSPEC-0110.R22).

use super::Rect;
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

/// The arrangements that the picker shows, in this order: two columns, two
/// rows, 70/30 and 30/70 columns, a half with two quarters in each of its
/// four positions, four quarters, and three columns.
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

/// How far below the top edge of the output the panel is, its padding, and
/// the radius of its corners, in logical pixels (MIKSPEC-0110.R29).
const PANEL_TOP: i32 = 8;
const PADDING: i32 = 8;
pub const PANEL_RADIUS: i32 = 12;

/// The size of a thumbnail, and the space between thumbnails and between the
/// slots in one (MIKSPEC-0110.R29).
const THUMB: (i32, i32) = (64, 40);
const THUMB_GAP: i32 = 8;
const SLOT_GAP: i32 = 2;

/// How far a point may lie outside a slot and still be over it.
const SLOP: i32 = 1;

// TODO(MIKSPEC-0110.R29): this radius is a placeholder.
pub const SLOT_RADIUS: i32 = 3;

/// A slot of the picker as drawn: its number in its arrangement and where it
/// is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotRect {
    pub slot: usize,
    pub rect: Rect,
}

/// A thumbnail of the picker: its arrangement, where it is and the slots in
/// it that the window can have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumb {
    pub arrangement: usize,
    pub rect: Rect,
    pub slots: Vec<SlotRect>,
}

/// The panel of the picker: where it is, and its thumbnails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panel {
    pub rect: Rect,
    pub thumbs: Vec<Thumb>,
}

/// Where the column and row edges of an arrangement of `kind` lie in a
/// thumbnail of `size`, by cell numbers: the edges across and down.
fn edges(want: &Want, size: (i32, i32)) -> (Vec<i32>, Vec<i32>) {
    let cut = |total: i32, ratio: f64| (f64::from(total) * ratio).round() as i32;
    match want.kind {
        Kind::Thirds => (
            vec![0, cut(size.0, 1.0 / 3.0), cut(size.0, 2.0 / 3.0), size.0],
            vec![0, size.1],
        ),
        _ => {
            let first = match want.lines {
                Lines::First(f) => f,
                Lines::Even => 0.5,
            };
            (
                vec![0, cut(size.0, first), size.0],
                vec![0, size.1 / 2, size.1],
            )
        }
    }
}

/// The rectangle of the slot `want` in the thumbnail at `thumb`, which has
/// `SLOT_GAP` pixels to the slots beside it and none to the thumbnail's edge.
pub fn slot_rect(thumb: Rect, want: &Want) -> Rect {
    let (across, down) = edges(want, (thumb.width, thumb.height));
    let columns = across.len() - 1;
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for c in (0..columns * (down.len() - 1)).filter(|c| want.cells & (1 << c) != 0) {
        let (column, row) = (c % columns, c / columns);
        x0 = x0.min(across[column]);
        x1 = x1.max(across[column + 1]);
        y0 = y0.min(down[row]);
        y1 = y1.max(down[row + 1]);
    }

    // Half of the gap is taken from each side that another slot lies on.
    let half = SLOT_GAP / 2;
    let (left, top) = (if x0 > 0 { half } else { 0 }, if y0 > 0 { half } else { 0 });
    let right = if x1 < thumb.width { half } else { 0 };
    let bottom = if y1 < thumb.height { half } else { 0 };
    Rect {
        x: thumb.x + x0 + left,
        y: thumb.y + y0 + top,
        width: (x1 - x0 - left - right).max(1),
        height: (y1 - y0 - top - bottom).max(1),
    }
}

/// The panel for the arrangements `shown` (see `shown_slots`) in an output of
/// `output` size, which has no thumbnails when nothing is shown: centered, `PANEL_TOP` below
/// the top edge, with the thumbnails in a row that wraps when the panel would
/// be wider than 80 percent of the output (MIKSPEC-0110.R29).
pub fn panel(output: (i32, i32), shown: &[(usize, Vec<usize>)]) -> Option<Panel> {
    if output.0 <= 0 {
        return None;
    }
    let limit = output.0 * 4 / 5;
    let per_row = ((limit - 2 * PADDING + THUMB_GAP) / (THUMB.0 + THUMB_GAP)).max(1) as usize;
    let (columns, rows) = (
        shown.len().min(per_row) as i32,
        shown.len().div_ceil(per_row) as i32,
    );
    let between = |n: i32| (n - 1).max(0);
    // TODO(MIKSPEC-0110.R29): the gap between rows is a placeholder, and a
    // short last row starts at the left.
    let width = 2 * PADDING + columns * THUMB.0 + between(columns) * THUMB_GAP;
    let height = 2 * PADDING + rows * THUMB.1 + between(rows) * THUMB_GAP;
    // TODO(MIKSPEC-0110.R29): a panel wider than the output is not handled
    // here.
    let rect = Rect {
        x: (output.0 - width) / 2,
        y: PANEL_TOP,
        width,
        height,
    };

    let thumbs = shown
        .iter()
        .enumerate()
        .map(|(n, (arrangement, slots))| {
            let (column, row) = ((n % per_row) as i32, (n / per_row) as i32);
            let at = Rect {
                x: rect.x + PADDING + column * (THUMB.0 + THUMB_GAP),
                y: rect.y + PADDING + row * (THUMB.1 + THUMB_GAP),
                width: THUMB.0,
                height: THUMB.1,
            };
            thumb_of(*arrangement, slots, at)
        })
        .collect();
    Some(Panel { rect, thumbs })
}

/// The thumbnail of `arrangement` at `at`, with the slots `slots` of it.
fn thumb_of(arrangement: usize, slots: &[usize], at: Rect) -> Thumb {
    let wants = ARRANGEMENTS[arrangement].slots;
    let slots = slots.iter().map(|&slot| SlotRect {
        slot,
        rect: slot_rect(at, &wants[slot]),
    });
    Thumb {
        arrangement,
        rect: at,
        slots: slots.collect(),
    }
}

impl Panel {
    /// Whether `point` is over the panel.
    pub fn contains(&self, point: (i32, i32)) -> bool {
        within(self.rect, point, 0)
    }

    /// The arrangement and slot that `point` is over: within the rectangle of
    /// a slot widened by `SLOP` (MIKSPEC-0110.R29).
    pub fn slot_at(&self, point: (i32, i32)) -> Option<(usize, usize)> {
        self.thumbs.iter().find_map(|thumb| {
            let hit = thumb.slots.iter().find(|s| within(s.rect, point, SLOP));
            hit.map(|s| (thumb.arrangement, s.slot))
        })
    }
}

/// Whether `point` is within `rect` widened by `by` on every side.
fn within(rect: Rect, point: (i32, i32), by: i32) -> bool {
    point.0 >= rect.x - by
        && point.0 < rect.x + rect.width + by
        && point.1 >= rect.y - by
        && point.1 < rect.y + rect.height + by
}

/// How long the pointer rests on the maximize button before the picker
/// shows, in the units of the server's clock (MIKSPEC-0110.R21).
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

/// Whether the picker shows (MIKSPEC-0110.R21). A `Cause` starts it, either
/// the top edge during a move or a rest of `REST` on the button, and `keeps`
/// decides whether it stays; it goes when its cause no longer holds.
#[derive(Debug, Default)]
pub struct Visibility {
    cause: Option<Cause>,
    resting_since: Option<u64>,
}

impl Visibility {
    /// Hides the picker, and starts the rest on the button again.
    pub fn dismiss(&mut self) {
        self.cause = None;
        self.resting_since = None;
    }

    /// When the rest on the button that is under way shows the picker, in
    /// the units of the server's clock.
    pub fn rest_ends(&self) -> Option<u64> {
        self.resting_since
            .filter(|_| self.cause.is_none())
            .map(|since| since + REST)
    }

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

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn all_shown() -> Vec<(usize, Vec<usize>)> {
        (0..ARRANGEMENTS.len())
            .map(|a| (a, (0..ARRANGEMENTS[a].slots.len()).collect()))
            .collect()
    }

    #[test]
    fn the_panel_is_centered_8_pixels_below_the_top_with_a_padding_of_8() {
        let panel = panel((1280, 800), &all_shown()).unwrap();
        // Ten thumbnails of 64 with 8 between and 8 padding on both sides.
        assert_eq!(panel.rect, rect(276, 8, 728, 56));
        assert_eq!(panel.thumbs[0].rect, rect(284, 16, 64, 40));
        assert_eq!(panel.thumbs[1].rect, rect(356, 16, 64, 40));
        assert_eq!(panel.thumbs[9].rect, rect(284 + 9 * 72, 16, 64, 40));
        assert_eq!(super::super::picker::panel((0, 800), &all_shown()), None);
    }

    #[test]
    fn a_panel_with_nothing_to_show_is_the_padding_box_with_no_hit_area() {
        let empty = panel((1280, 800), &[]).unwrap();
        assert_eq!(empty.rect, rect(632, 8, 16, 16));
        assert!(empty.thumbs.is_empty());
        assert!(empty.contains((640, 16)));
        assert_eq!(empty.slot_at((640, 16)), None);
    }

    #[test]
    fn the_row_wraps_when_the_panel_would_be_wider_than_80_percent_of_the_output() {
        // 80 percent of 800 is 640: eight thumbnails fit, two go below.
        let panel = panel((800, 600), &all_shown()).unwrap();
        assert_eq!(panel.rect, rect(108, 8, 584, 104));
        assert_eq!(panel.thumbs[7].rect.y, 16);
        assert_eq!(panel.thumbs[8].rect, rect(116, 64, 64, 40));
        assert_eq!(panel.thumbs[9].rect, rect(188, 64, 64, 40));
        // A panel of exactly 80 percent does not wrap: 16 + 8 * 64 + 7 * 8.
        let eight: Vec<_> = all_shown().into_iter().take(8).collect();
        assert_eq!(
            super::super::picker::panel((730, 600), &eight)
                .unwrap()
                .rect
                .height,
            56
        );
        assert_eq!(
            super::super::picker::panel((729, 600), &eight)
                .unwrap()
                .rect
                .height,
            104
        );
    }

    #[test]
    fn the_slots_of_a_thumbnail_are_2_pixels_apart_and_fill_its_edges() {
        let thumb = rect(100, 50, 64, 40);
        let at = |a: usize, s: usize| slot_rect(thumb, &ARRANGEMENTS[a].slots[s]);
        assert_eq!(at(0, 0), rect(100, 50, 31, 40));
        assert_eq!(at(0, 1), rect(133, 50, 31, 40));
        assert_eq!(at(1, 0), rect(100, 50, 64, 19));
        assert_eq!(at(1, 1), rect(100, 71, 64, 19));
        // 70 percent of 64 is at 45.
        assert_eq!(at(2, 0), rect(100, 50, 44, 40));
        assert_eq!(at(2, 1), rect(146, 50, 18, 40));
        // Four quarters.
        assert_eq!(at(8, 0), rect(100, 50, 31, 19));
        assert_eq!(at(8, 3), rect(133, 71, 31, 19));
        // Thirds: cuts at 21 and 43.
        assert_eq!(at(9, 0), rect(100, 50, 20, 40));
        assert_eq!(at(9, 1), rect(122, 50, 20, 40));
        assert_eq!(at(9, 2), rect(144, 50, 20, 40));
    }

    #[test]
    fn a_slot_is_hit_within_one_pixel_of_its_rectangle() {
        let panel = panel((1280, 800), &all_shown()).unwrap();
        let first = panel.thumbs[0].slots[0].rect;
        assert_eq!(panel.slot_at((first.x, first.y)), Some((0, 0)));
        assert_eq!(panel.slot_at((first.x - 1, first.y - 1)), Some((0, 0)));
        assert_eq!(panel.slot_at((first.x - 2, first.y)), None);
        // The right edge is one pixel past the slot, and the gap's other
        // half belongs to the slot on the right.
        let edge = first.x + first.width;
        assert_eq!(panel.slot_at((edge, first.y + 5)), Some((0, 0)));
        assert_eq!(panel.slot_at((edge + 1, first.y + 5)), Some((0, 1)));
        assert!(panel.contains((first.x, first.y)));
        assert!(!panel.contains((panel.rect.x - 1, first.y)));
        assert_eq!(panel.slot_at((0, 0)), None);
    }

    #[test]
    fn a_thumbnail_has_only_the_slots_that_are_shown() {
        let shown = vec![(2, vec![1]), (8, vec![0, 3])];
        let panel = panel((1280, 800), &shown).unwrap();
        assert_eq!(panel.thumbs.len(), 2);
        assert_eq!(panel.thumbs[0].slots.len(), 1);
        assert_eq!(panel.thumbs[0].slots[0].slot, 1);
        assert_eq!(panel.thumbs[1].slots.len(), 2);
        let point = (panel.thumbs[1].rect.x + 60, panel.thumbs[1].rect.y + 35);
        assert_eq!(panel.slot_at(point), Some((8, 3)));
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
    fn a_dismissed_picker_goes_and_the_rest_starts_again() {
        let mut picker = Visibility::default();
        picker.step(input(false, false, false, true), 0);
        assert_eq!(picker.rest_ends(), Some(1000));
        assert!(picker.step(input(false, false, false, true), 1000));
        assert_eq!(picker.rest_ends(), None);
        picker.dismiss();
        assert!(!picker.step(input(false, false, true, false), 1100));
        assert!(!picker.step(input(false, false, false, true), 1200));
        assert_eq!(picker.rest_ends(), Some(2200));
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
