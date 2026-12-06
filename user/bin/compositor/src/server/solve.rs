//! The solver of the placement of windows in tile groups
//! (MIKSPEC-0110.R13): it works on plain data, so that what it decides can be
//! tested without a server. This part holds the cells and the shapes of the
//! regions that windows hold.

use super::grid::{Cells, Grid, Kind};
use super::{Rect, SurfaceId};

pub type WindowId = SurfaceId;
pub type GroupId = u32;

/// The regions of a group of the type Quarters, as sets of cells, the cell
/// of the row `r` and the column `c` being the bit `2 * r + c`.
pub mod cell {
    use super::Cells;

    pub const UL: Cells = 0b0001;
    pub const UR: Cells = 0b0010;
    pub const LL: Cells = 0b0100;
    pub const LR: Cells = 0b1000;
    pub const LEFT: Cells = UL | LL;
    pub const RIGHT: Cells = UR | LR;
    pub const TOP: Cells = UL | UR;
    pub const BOTTOM: Cells = LL | LR;
    /// The one region of the type Maximized.
    pub const WHOLE: Cells = 0b0001;

    /// The region of the column `column` of the type Thirds.
    pub const fn third(column: usize) -> Cells {
        1 << column
    }
}

/// What a region looks like, whatever its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Whole,
    Quarter,
    /// A half of two cells one above the other.
    Column,
    /// A half of two cells side by side.
    Row,
    Third,
}

/// The shape of the region that holds `cells` in a group of the type `kind`,
/// or none when that is not a region of it.
pub fn shape(kind: Kind, cells: Cells) -> Option<Shape> {
    use cell::*;
    match kind {
        Kind::Maximized => (cells == WHOLE).then_some(Shape::Whole),
        Kind::Quarters => match cells {
            UL | UR | LL | LR => Some(Shape::Quarter),
            LEFT | RIGHT => Some(Shape::Column),
            TOP | BOTTOM => Some(Shape::Row),
            _ => None,
        },
        Kind::Thirds => matches!(cells, 0b001 | 0b010 | 0b100).then_some(Shape::Third),
    }
}

/// Whether `a` and `b` are regions of the same shape.
pub fn equivalent(kind: Kind, a: Cells, b: Cells) -> bool {
    let (a, b) = (shape(kind, a), shape(kind, b));
    a.is_some() && a == b
}

/// The number of columns of a group of the type `kind`.
fn columns(kind: Kind) -> i32 {
    match kind {
        Kind::Maximized => 1,
        Kind::Quarters => 2,
        Kind::Thirds => 3,
    }
}

/// The column and the row of the first cell of `cells`.
pub fn first_cell(kind: Kind, cells: Cells) -> (i32, i32) {
    let n = cells.trailing_zeros() as i32;
    (n % columns(kind), n / columns(kind))
}

/// The region that `cells` give when every cell moves by `columns` columns
/// and `rows` rows, or none when one of them would leave the grid.
pub fn shift(kind: Kind, cells: Cells, by_columns: i32, by_rows: i32) -> Option<Cells> {
    let (width, height) = (columns(kind), if kind == Kind::Quarters { 2 } else { 1 });
    let mut out = 0;
    for n in (0..8).filter(|n| cells & (1 << n) != 0) {
        let (column, row) = (n % width + by_columns, n / width + by_rows);
        if column < 0 || column >= width || row < 0 || row >= height {
            return None;
        }
        out |= 1 << (row * width + column);
    }
    Some(out)
}

/// Whether `regions` can be the regions of the windows of a group of the type
/// `kind`: each is a region of it, none shares a cell with another, and
/// there are at most as many as the group has cells.
pub fn arrangement_valid(kind: Kind, regions: &[Cells]) -> bool {
    let mut used: Cells = 0;
    for region in regions {
        if shape(kind, *region).is_none() || used & region != 0 {
            return false;
        }
        used |= region;
    }
    true
}

/// The least and the greatest size that a window takes for its frame, where
/// zero is no limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub min: (i32, i32),
    pub max: (i32, i32),
}

impl Limits {
    pub const NONE: Limits = Limits {
        min: (0, 0),
        max: (0, 0),
    };

    /// Whether a window with these limits can have `rect` for its frame
    /// (MIKSPEC-0110.R2).
    pub fn allows(&self, rect: Rect) -> bool {
        let within = |size: i32, min: i32, max: i32| size >= min && (max == 0 || size <= max);
        within(rect.width, self.min.0, self.max.0) && within(rect.height, self.min.1, self.max.1)
    }
}

/// The region that a window holds in a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seat {
    pub window: WindowId,
    pub cells: Cells,
}

/// A tile group of an output: its grid and the regions that windows hold.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: GroupId,
    pub grid: Grid,
    pub seats: Vec<Seat>,
}

impl Group {
    /// Whether the regions that the windows hold can be held together.
    pub fn valid(&self) -> bool {
        let regions: Vec<Cells> = self.seats.iter().map(|s| s.cells).collect();
        regions.len() <= 4 && arrangement_valid(self.grid.kind, &regions)
    }

    /// The region that `window` holds.
    pub fn cells_of(&self, window: WindowId) -> Option<Cells> {
        self.seats
            .iter()
            .find(|s| s.window == window)
            .map(|s| s.cells)
    }

    /// The cells that the windows other than `window` hold.
    pub fn held_except(&self, window: WindowId) -> Cells {
        self.seats
            .iter()
            .filter(|s| s.window != window)
            .fold(0, |all, s| all | s.cells)
    }
}

/// What the solver needs to know of a window.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowState {
    pub id: WindowId,
    pub frame: Rect,
    pub limits: Limits,
    /// The group whose region the window holds, which can be one that lies
    /// on another output and is not in `State::groups`.
    pub group: Option<GroupId>,
    pub minimized: bool,
    pub maximized: bool,
    pub fullscreen: bool,
}

/// One output: its work area, its tile groups and its windows, lowest first.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub area: Rect,
    pub groups: Vec<Group>,
    pub stack: Vec<WindowState>,
}

impl State {
    pub fn window(&self, id: WindowId) -> Option<&WindowState> {
        self.stack.iter().find(|w| w.id == id)
    }

    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }
}

/// How a change of the placement of a window is classified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// The window is where the intent puts it.
    Keep,
    Initial,
    Expansion,
    Contraction,
    Relocation,
    Exchange,
    Transition,
    Maximization,
}

/// The form of a maximization (MIKSPEC-0110.R24).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Standalone,
    Local,
}

/// The group in which a window ends.
#[derive(Clone, Debug, PartialEq)]
pub enum Home {
    /// A group as it is, which the window joins or already is in.
    Group(GroupId),
    /// A new group with this grid.
    New(Grid),
    /// The group that the window is alone in, with another grid.
    Remake(GroupId, Grid),
}

/// What a change of placement does, worked out in full before it is done.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub class: Class,
    pub window: WindowId,
    /// The group whose region the window gives up, which ends when no window
    /// is left in it.
    pub leaves: Option<GroupId>,
    pub home: Home,
    /// Every region of the home group that changes, the window's first.
    pub seats: Vec<Seat>,
    pub maximize: Option<Form>,
}

impl Plan {
    /// Whether the window is neither maximized nor fullscreen after it.
    pub fn ends_covering(&self) -> bool {
        self.maximize.is_none()
    }
}

/// A key of the arrows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrow {
    Left,
    Right,
    Up,
    Down,
}

/// Where the lines of a new group lie.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lines {
    /// Equal divisions.
    Even,
    /// The first vertical line at this fraction of the width after the
    /// gaps.
    First(f64),
}

/// A region of a layout that a window is to hold.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Want {
    pub kind: Kind,
    pub cells: Cells,
    pub lines: Lines,
}

impl Want {
    pub const fn quarters(cells: Cells) -> Want {
        Want {
            kind: Kind::Quarters,
            cells,
            lines: Lines::Even,
        }
    }

    pub const fn thirds(column: usize) -> Want {
        Want {
            kind: Kind::Thirds,
            cells: cell::third(column),
            lines: Lines::Even,
        }
    }

    /// The grid of a new group that is made for this want.
    pub fn grid(&self, area: Rect) -> Grid {
        match self.lines {
            Lines::Even => Grid::new(self.kind, area),
            Lines::First(ratio) => Grid::with_first_line(self.kind, area, ratio),
        }
    }
}

/// What a window is to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Intent {
    Place(Want),
    Maximize,
}

/// What a window holds, which the keys go by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub kind: Kind,
    pub cells: Cells,
    /// Whether it is the only window of its group.
    pub alone: bool,
}

/// What the window `window` holds, or none when it is floating, maximized as
/// a standalone or in a group that is not on this output.
pub fn held_of(state: &State, window: WindowId) -> Option<Held> {
    let group = state.group(state.window(window)?.group?)?;
    if group.grid.kind == Kind::Maximized {
        return None;
    }
    Some(Held {
        kind: group.grid.kind,
        cells: group.cells_of(window)?,
        alone: group.seats.len() == 1,
    })
}

/// The intent that an arrow gives to a window that holds `held`
/// (MIKSPEC-0110.R8), or none when the key does nothing.
pub fn key_intent(held: Option<Held>, key: Arrow) -> Option<Intent> {
    use cell::*;
    let place = |cells| Some(Intent::Place(Want::quarters(cells)));
    let Some(held) = held else {
        return place(match key {
            Arrow::Up => TOP,
            Arrow::Down => BOTTOM,
            Arrow::Left => LEFT,
            Arrow::Right => RIGHT,
        });
    };
    match held.kind {
        Kind::Thirds => thirds_key(held.cells.trailing_zeros() as usize, key),
        _ => quarters_key(held, key),
    }
}

/// The keys of a window in a group of the type Thirds, which move it from
/// one column to the next, and out of the group at the ends.
fn thirds_key(column: usize, key: Arrow) -> Option<Intent> {
    let place = |want| Some(Intent::Place(want));
    match key {
        Arrow::Up | Arrow::Down => None,
        Arrow::Left if column == 0 => place(Want::quarters(cell::LEFT)),
        Arrow::Left => place(Want::thirds(column - 1)),
        Arrow::Right if column == 2 => place(Want::quarters(cell::RIGHT)),
        Arrow::Right => place(Want::thirds(column + 1)),
    }
}

/// The keys of a window in a group of the type Quarters.
fn quarters_key(held: Held, key: Arrow) -> Option<Intent> {
    use Arrow::*;
    use cell::*;
    let place = |cells| Some(Intent::Place(Want::quarters(cells)));
    // The columns of the group to the left and right of the whole bounds
    // become the ends of a group of the type Thirds, when it is alone.
    let thirds = |column| held.alone.then_some(Intent::Place(Want::thirds(column)));
    match (held.cells, key) {
        (LEFT, Up) => place(UL),
        (LEFT, Down) => place(LL),
        (LEFT, Left) => thirds(0),
        (LEFT, Right) => place(RIGHT),
        (RIGHT, Up) => place(UR),
        (RIGHT, Down) => place(LR),
        (RIGHT, Left) => place(LEFT),
        (RIGHT, Right) => thirds(2),

        (TOP, Up) | (BOTTOM, Down) => None,
        (TOP, Down) => place(BOTTOM),
        (BOTTOM, Up) => place(TOP),
        (TOP, Left) => place(UL),
        (TOP, Right) => place(UR),
        (BOTTOM, Left) => place(LL),
        (BOTTOM, Right) => place(LR),

        (UL, Up) | (UR, Up) => place(TOP),
        (LL, Down) | (LR, Down) => place(BOTTOM),
        (UL, Down) => place(LL),
        (UR, Down) => place(LR),
        (LL, Up) => place(UL),
        (LR, Up) => place(UR),

        (UL, Left) | (LL, Left) => place(LEFT),
        (UR, Right) | (LR, Right) => place(RIGHT),
        (UL, Right) => place(UR),
        (UR, Left) => place(UL),
        (LL, Right) => place(LR),
        (LR, Left) => place(LL),
        _ => None,
    }
}

/// The intent that an arrow gives to `window`, or none when the window is
/// fullscreen or the key does nothing.
pub fn for_key(state: &State, window: WindowId, key: Arrow) -> Option<Intent> {
    if state.window(window)?.fullscreen {
        return None;
    }
    key_intent(held_of(state, window), key)
}

/// The intent that two arrows held together give to `window`, which is the
/// quarter at that corner for a window that holds no slot, and nothing for
/// any other (MIKSPEC-0110.R22).
pub fn corner_intent(held: Option<Held>, horizontal: Arrow, vertical: Arrow) -> Option<Intent> {
    use cell::*;
    held.is_none().then_some(())?;
    let cells = match (horizontal, vertical) {
        (Arrow::Left, Arrow::Up) => UL,
        (Arrow::Right, Arrow::Up) => UR,
        (Arrow::Left, Arrow::Down) => LL,
        (Arrow::Right, Arrow::Down) => LR,
        _ => return None,
    };
    Some(Intent::Place(Want::quarters(cells)))
}

#[cfg(test)]
mod tests {
    use super::cell::*;
    use super::*;

    #[test]
    fn the_regions_of_each_type_have_a_shape() {
        assert_eq!(shape(Kind::Quarters, UL), Some(Shape::Quarter));
        assert_eq!(shape(Kind::Quarters, RIGHT), Some(Shape::Column));
        assert_eq!(shape(Kind::Quarters, BOTTOM), Some(Shape::Row));
        assert_eq!(shape(Kind::Quarters, UL | LR), None);
        assert_eq!(shape(Kind::Quarters, 0b1111), None);
        assert_eq!(shape(Kind::Quarters, 0), None);
        assert_eq!(shape(Kind::Thirds, third(1)), Some(Shape::Third));
        assert_eq!(shape(Kind::Thirds, 0b011), None);
        assert_eq!(shape(Kind::Maximized, WHOLE), Some(Shape::Whole));
    }

    #[test]
    fn regions_of_one_shape_are_equivalent() {
        assert!(equivalent(Kind::Quarters, UL, LR));
        assert!(equivalent(Kind::Quarters, LEFT, RIGHT));
        assert!(!equivalent(Kind::Quarters, LEFT, TOP));
        assert!(!equivalent(Kind::Quarters, UL | LR, UL | LR));
        assert!(equivalent(Kind::Thirds, third(0), third(2)));
    }

    #[test]
    fn the_first_cell_gives_a_column_and_a_row() {
        assert_eq!(first_cell(Kind::Quarters, LR), (1, 1));
        assert_eq!(first_cell(Kind::Quarters, BOTTOM), (0, 1));
        assert_eq!(first_cell(Kind::Quarters, RIGHT), (1, 0));
        assert_eq!(first_cell(Kind::Thirds, third(2)), (2, 0));
    }

    #[test]
    fn a_shift_moves_every_cell_or_none() {
        assert_eq!(shift(Kind::Quarters, UL, 1, 1), Some(LR));
        assert_eq!(shift(Kind::Quarters, LEFT, 1, 0), Some(RIGHT));
        assert_eq!(shift(Kind::Quarters, TOP, 0, 1), Some(BOTTOM));
        assert_eq!(shift(Kind::Quarters, RIGHT, 1, 0), None);
        assert_eq!(shift(Kind::Quarters, UL, 0, -1), None);
        assert_eq!(shift(Kind::Thirds, third(0), 2, 0), Some(third(2)));
        assert_eq!(shift(Kind::Thirds, third(2), 1, 0), None);
    }

    #[test]
    fn an_arrangement_has_regions_that_share_no_cell() {
        assert!(arrangement_valid(Kind::Quarters, &[UL, UR, LL, LR]));
        assert!(arrangement_valid(Kind::Quarters, &[LEFT, UR]));
        assert!(arrangement_valid(Kind::Quarters, &[]));
        assert!(!arrangement_valid(Kind::Quarters, &[LEFT, UL]));
        assert!(!arrangement_valid(Kind::Quarters, &[UL | LR]));
        assert!(arrangement_valid(Kind::Thirds, &[third(0), third(2)]));
        assert!(!arrangement_valid(Kind::Thirds, &[third(1), third(1)]));
    }

    fn rect(width: i32, height: i32) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    #[test]
    fn limits_allow_a_frame_that_is_within_them() {
        let limits = Limits {
            min: (100, 50),
            max: (400, 0),
        };
        assert!(limits.allows(rect(100, 50)));
        assert!(limits.allows(rect(400, 5000)));
        assert!(!limits.allows(rect(99, 60)));
        assert!(!limits.allows(rect(401, 60)));
        assert!(!limits.allows(rect(200, 49)));
        assert!(Limits::NONE.allows(rect(1, 1)));
    }

    #[test]
    fn a_group_knows_what_its_windows_hold() {
        let group = Group {
            id: 1,
            grid: Grid::new(Kind::Quarters, rect(1000, 600)),
            seats: vec![
                Seat {
                    window: 10,
                    cells: LEFT,
                },
                Seat {
                    window: 11,
                    cells: UR,
                },
            ],
        };
        assert!(group.valid());
        assert_eq!(group.cells_of(11), Some(UR));
        assert_eq!(group.cells_of(12), None);
        assert_eq!(group.held_except(10), UR);
        assert_eq!(group.held_except(12), LEFT | UR);

        let mut overlap = group.clone();
        overlap.seats[1].cells = UL;
        assert!(!overlap.valid());
    }

    fn held(cells: Cells, alone: bool) -> Option<Held> {
        Some(Held {
            kind: Kind::Quarters,
            cells,
            alone,
        })
    }

    fn goes_to(held: Option<Held>, key: Arrow, cells: Cells) {
        let want = Want::quarters(cells);
        assert_eq!(key_intent(held, key), Some(Intent::Place(want)), "{key:?}");
    }

    #[test]
    fn a_window_that_holds_nothing_goes_to_the_half_of_the_key() {
        goes_to(None, Arrow::Up, TOP);
        goes_to(None, Arrow::Down, BOTTOM);
        goes_to(None, Arrow::Left, LEFT);
        goes_to(None, Arrow::Right, RIGHT);
    }

    #[test]
    fn the_keys_of_a_half_go_to_a_quarter_or_the_other_half() {
        goes_to(held(LEFT, false), Arrow::Up, UL);
        goes_to(held(LEFT, false), Arrow::Down, LL);
        goes_to(held(LEFT, false), Arrow::Right, RIGHT);
        goes_to(held(RIGHT, false), Arrow::Left, LEFT);
        goes_to(held(TOP, false), Arrow::Down, BOTTOM);
        goes_to(held(TOP, false), Arrow::Left, UL);
        goes_to(held(BOTTOM, false), Arrow::Right, LR);
        assert_eq!(key_intent(held(TOP, false), Arrow::Up), None);
        assert_eq!(key_intent(held(LEFT, false), Arrow::Left), None);
    }

    #[test]
    fn the_keys_of_a_quarter_expand_it_or_move_it_to_the_next() {
        goes_to(held(UL, false), Arrow::Up, TOP);
        goes_to(held(UL, false), Arrow::Left, LEFT);
        goes_to(held(UL, false), Arrow::Right, UR);
        goes_to(held(UL, false), Arrow::Down, LL);
        goes_to(held(LR, false), Arrow::Down, BOTTOM);
        goes_to(held(LR, false), Arrow::Right, RIGHT);
        goes_to(held(LR, false), Arrow::Left, LL);
        goes_to(held(LR, false), Arrow::Up, UR);
        goes_to(held(UR, false), Arrow::Left, UL);
        goes_to(held(LL, false), Arrow::Up, UL);
    }

    #[test]
    fn a_half_that_is_alone_goes_to_the_thirds_past_the_edge() {
        let thirds = |column| Some(Intent::Place(Want::thirds(column)));
        assert_eq!(key_intent(held(LEFT, true), Arrow::Left), thirds(0));
        assert_eq!(key_intent(held(RIGHT, true), Arrow::Right), thirds(2));
        assert_eq!(key_intent(held(LEFT, false), Arrow::Left), None);
    }

    #[test]
    fn the_keys_of_thirds_move_to_the_next_column_or_out_to_a_half() {
        let at = |column: usize| {
            Some(Held {
                kind: Kind::Thirds,
                cells: cell::third(column),
                alone: false,
            })
        };
        let thirds = |column| Some(Intent::Place(Want::thirds(column)));
        assert_eq!(key_intent(at(1), Arrow::Left), thirds(0));
        assert_eq!(key_intent(at(1), Arrow::Right), thirds(2));
        goes_to(at(0), Arrow::Left, LEFT);
        goes_to(at(2), Arrow::Right, RIGHT);
        assert_eq!(key_intent(at(1), Arrow::Up), None);
    }

    #[test]
    fn two_arrows_give_a_quarter_to_a_window_that_holds_nothing() {
        let quarter = Some(Intent::Place(Want::quarters(LR)));
        assert_eq!(corner_intent(None, Arrow::Right, Arrow::Down), quarter);
        assert_eq!(corner_intent(None, Arrow::Left, Arrow::Right), None);
        assert_eq!(
            corner_intent(held(UL, false), Arrow::Right, Arrow::Down),
            None
        );
    }

    #[test]
    fn a_new_group_has_its_lines_where_the_want_says() {
        let area = rect(1000, 600);
        let even = Want::quarters(LEFT).grid(area);
        assert_eq!(even.column_spans(area)[0].1, 491);
        let wide = Want {
            lines: Lines::First(0.7),
            ..Want::quarters(LEFT)
        };
        assert_eq!(wide.grid(area).column_spans(area)[0].1, 687);
    }
}
