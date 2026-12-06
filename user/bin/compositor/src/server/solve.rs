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
    /// A window that leaves the home group and becomes floating with this
    /// frame, which the window of the plan takes the place of
    /// (MIKSPEC-0110.R27).
    pub evicts: Option<(WindowId, Rect)>,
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
    /// Swap with the window `with`, which a floating window that is moved
    /// replaces by leaving that window where its own frame began, at `from`
    /// (MIKSPEC-0110.R27).
    Swap {
        with: WindowId,
        from: (i32, i32),
    },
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

/// The intent for `window` from the vector `(across, down)` of the arrows held
/// (MIKSPEC-0110.R22, MIKSPEC-0110.R7): the arrow intent when one axis is 0,
/// the corner quarter when neither is, and none when both are 0 or the window
/// is fullscreen.
pub fn vector_intent(
    state: &State,
    window: WindowId,
    horizontal: i32,
    vertical: i32,
) -> Option<Intent> {
    if state.window(window)?.fullscreen {
        return None;
    }
    let across = [Arrow::Left, Arrow::Right][usize::from(horizontal > 0)];
    let down = [Arrow::Up, Arrow::Down][usize::from(vertical > 0)];
    match (horizontal != 0, vertical != 0) {
        (false, false) => None,
        (true, false) => for_key(state, window, across),
        (false, true) => for_key(state, window, down),
        (true, true) => corner_intent(held_of(state, window), across, down),
    }
}

/// What the own group of a window makes of an intent.
#[derive(Debug, PartialEq)]
pub enum Resolved {
    /// The group does it, with this plan.
    Done(Plan),
    /// Nothing changes and the window stays in its group.
    Refused,
    /// The group cannot do it, and the window is resolved on its own.
    Pass,
}

impl Resolved {
    #[cfg(test)]
    fn is_done(&self) -> bool {
        matches!(self, Resolved::Done(_))
    }
}

/// Whether the window `window` can have `rect` for its frame.
pub fn fits(state: &State, window: WindowId, rect: Rect) -> bool {
    state.window(window).is_none_or(|w| w.limits.allows(rect))
}

/// Whether `window` fits the region `cells` of `group`, in its grid.
fn fits_in(state: &State, group: &Group, window: WindowId, cells: Cells) -> bool {
    fits(state, window, group.grid.region_rect(cells, state.area))
}

/// The seats that change when `window` takes the region `to`, which is
/// equivalent to the one it holds and has no cell in common with it, and the
/// windows that hold cells of `to` move into the region that it leaves
/// (MIKSPEC-0110.R9). The lines stay. It gives none when the exchange is not
/// valid.
pub fn exchange(state: &State, group: &Group, window: WindowId, to: Cells) -> Option<Vec<Seat>> {
    let kind = group.grid.kind;
    let from = group.cells_of(window)?;
    if !equivalent(kind, from, to) || from & to != 0 {
        return None;
    }
    let (a, b) = (first_cell(kind, from), first_cell(kind, to));

    let mut seats = vec![Seat { window, cells: to }];
    for seat in group.seats.iter().filter(|s| s.window != window) {
        if seat.cells & to == 0 {
            continue;
        }
        if seat.cells & !to != 0 {
            return None;
        }

        let cells = shift(kind, seat.cells, a.0 - b.0, a.1 - b.1)?;
        seats.push(Seat {
            window: seat.window,
            cells,
        });
    }
    seats
        .iter()
        .all(|s| fits_in(state, group, s.window, s.cells))
        .then_some(seats)
}

/// How an intent changes the regions that the windows of a group hold.
fn class_of(kind: Kind, from: Cells, to: Cells) -> Class {
    if from == to {
        Class::Keep
    } else if from & !to == 0 {
        Class::Expansion
    } else if to & !from == 0 {
        Class::Contraction
    } else if from & to == 0 && equivalent(kind, from, to) {
        Class::Relocation
    } else {
        Class::Initial
    }
}

/// A plan in which the window stays in `group` and its seats change.
fn plan_in(group: &Group, window: WindowId, class: Class, seats: Vec<Seat>) -> Plan {
    Plan {
        class,
        window,
        leaves: None,
        home: Home::Group(group.id),
        seats,
        maximize: None,
        evicts: None,
    }
}

/// What the group of the window `window` makes of the intent that it takes
/// the region `want` (MIKSPEC-0110.R13).
pub fn in_group(state: &State, group: &Group, window: WindowId, want: Want) -> Resolved {
    let Some(from) = group.cells_of(window) else {
        return Resolved::Pass;
    };
    let others = group.held_except(window);

    if others == 0 && (want.kind != group.grid.kind || want.lines != Lines::Even) {
        return remake(state, group, window, want);
    }
    if want.kind != group.grid.kind {
        return Resolved::Pass;
    }

    if want.cells == from {
        return Resolved::Done(plan_in(group, window, Class::Keep, Vec::new()));
    }
    if want.cells & others != 0 {
        return held_region(state, group, window, want.cells);
    }

    let class = class_of(group.grid.kind, from, want.cells);
    if !fits_in(state, group, window, want.cells) {
        return if class == Class::Relocation {
            Resolved::Refused
        } else {
            Resolved::Pass
        };
    }

    let seat = Seat {
        window,
        cells: want.cells,
    };
    Resolved::Done(plan_in(group, window, class, vec![seat]))
}

/// The window is alone in its group, which is made again with the type and
/// the lines that `want` gives, and keeps its identity.
fn remake(state: &State, group: &Group, window: WindowId, want: Want) -> Resolved {
    let grid = want.grid(state.area);
    if !fits(state, window, grid.region_rect(want.cells, state.area)) {
        return Resolved::Pass;
    }
    let class = if want.kind == group.grid.kind {
        Class::Initial
    } else {
        Class::Transition
    };
    let seat = Seat {
        window,
        cells: want.cells,
    };
    let mut plan = plan_in(group, window, class, vec![seat]);
    plan.home = Home::Remake(group.id, grid);
    Resolved::Done(plan)
}

/// The region that the window wants has cells that other windows hold: they
/// exchange, or nothing changes.
fn held_region(state: &State, group: &Group, window: WindowId, to: Cells) -> Resolved {
    let kind = group.grid.kind;
    let from = group.cells_of(window).unwrap_or(0);
    if !equivalent(kind, from, to) || from & to != 0 {
        return Resolved::Pass;
    }
    match exchange(state, group, window, to) {
        Some(seats) => Resolved::Done(plan_in(group, window, Class::Exchange, seats)),
        None => Resolved::Refused,
    }
}

/// Whether the frame `a` shares a pixel with `b`.
fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

/// The position in the stack of the highest window of `group`.
fn highest_in(state: &State, group: &Group) -> Option<usize> {
    let held = |w: &WindowState| group.cells_of(w.id).is_some();
    state.stack.iter().rposition(held)
}

/// Whether a window of `group` is minimized, maximized or fullscreen.
fn covered(state: &State, group: &Group) -> bool {
    let bad = |s: &Seat| {
        state
            .window(s.window)
            .is_some_and(|w| w.minimized || w.maximized || w.fullscreen)
    };
    group.seats.iter().any(bad)
}

/// The group on top, which a window that holds no slot joins when it can
/// (MIKSPEC-0110.R13): the tile group of another window whose highest window
/// is the highest of all, unless a window above that one covers a part of its
/// bounds. The window `window`, its own group and minimized windows do not
/// count as covering.
pub fn top_group(state: &State, window: WindowId) -> Option<&Group> {
    let own = state.window(window)?.group;
    let candidates = state.groups.iter().filter(|g| {
        g.grid.kind != Kind::Maximized
            && Some(g.id) != own
            && !g.seats.is_empty()
            && !covered(state, g)
    });
    let (top, at) = candidates
        .filter_map(|g| Some((g, highest_in(state, g)?)))
        .max_by_key(|(_, at)| *at)?;
    let bounds = top.grid.bounds(state.area);
    let covers = |w: &&WindowState| {
        w.id != window
            && (own.is_none() || w.group != own)
            && !w.minimized
            && overlaps(w.frame, bounds)
    };
    state.stack[at + 1..]
        .iter()
        .find(covers)
        .is_none()
        .then_some(top)
}

/// A plan for a window that ends in a group that it was not in.
fn plan_joining(state: &State, window: WindowId, home: Home, seat: Seat) -> Plan {
    Plan {
        class: Class::Initial,
        window,
        leaves: state.window(window).and_then(|w| w.group),
        home,
        seats: vec![seat],
        maximize: None,
        evicts: None,
    }
}

/// What a window that holds no slot in a group of its output makes of the
/// intent that it takes the region `want` (MIKSPEC-0110.R13): it joins the
/// group on top when that has the same type and the region is free, and
/// otherwise has a new group.
pub fn on_its_own(state: &State, window: WindowId, want: Want) -> Option<Plan> {
    let seat = Seat {
        window,
        cells: want.cells,
    };
    if let Some(top) = top_group(state, window) {
        let free = top.held_except(window) & want.cells == 0;
        if top.grid.kind == want.kind && free && fits_in(state, top, window, want.cells) {
            return Some(plan_joining(state, window, Home::Group(top.id), seat));
        }
    }
    let grid = want.grid(state.area);
    fits(state, window, grid.region_rect(want.cells, state.area))
        .then(|| plan_joining(state, window, Home::New(grid), seat))
}

/// What it takes for the window `window` to hold the region `cells` of the
/// group `group`, whatever lies above that group and whatever group or state
/// the window has (MIKSPEC-0110.R26): the window leaves its own group and
/// joins `group`, or moves within it, and no other window moves. It gives
/// none when the region is held or is not one of the group's type, or when
/// the window cannot have its frame (MIKSPEC-0110.R2).
pub fn into_slot(state: &State, window: WindowId, group: GroupId, cells: Cells) -> Option<Plan> {
    let target = state.group(group)?;
    let kind = target.grid.kind;
    let free = target.held_except(window) & cells == 0;
    if kind == Kind::Maximized || shape(kind, cells).is_none() || !free {
        return None;
    }
    if !fits_in(state, target, window, cells) {
        return None;
    }

    let seat = Seat { window, cells };
    match target.cells_of(window) {
        Some(from) => Some(plan_in(
            target,
            window,
            class_of(kind, from, cells),
            vec![seat],
        )),
        None => Some(plan_joining(state, window, Home::Group(group), seat)),
    }
}

/// What the maximization of a window makes (MIKSPEC-0110.R24).
pub fn maximize(state: &State, window: WindowId) -> Option<Plan> {
    let w = state.window(window)?;
    let grid = Grid::new(Kind::Maximized, state.area);
    if !fits(state, window, grid.region_rect(cell::WHOLE, state.area)) {
        return None;
    }

    let held = held_of(state, window);
    let own = w.group.and_then(|id| state.group(id));

    let (home, form, seats, leaves) = match (held, own) {
        (Some(_), Some(g)) => (Home::Group(g.id), Form::Local, Vec::new(), None),
        (None, Some(g)) if g.grid.kind == Kind::Maximized => {
            (Home::Group(g.id), Form::Standalone, Vec::new(), None)
        }
        _ => {
            let seat = Seat {
                window,
                cells: cell::WHOLE,
            };
            (Home::New(grid), Form::Standalone, vec![seat], w.group)
        }
    };

    Some(Plan {
        class: Class::Maximization,
        window,
        leaves,
        home,
        seats,
        maximize: Some(form),
        evicts: None,
    })
}

/// The plan of swapping the moved `window` with `with` (MIKSPEC-0110.R27).
/// Within one group the two exchange regions, as `exchange` does; a floating
/// window takes the region of a window of the top group, and that window
/// becomes floating with its own size and its upper left corner at `from`.
/// It gives none when a frame would break its limits (MIKSPEC-0110.R2) or
/// the group is not one that can swap.
pub fn swap(state: &State, window: WindowId, with: WindowId, from: (i32, i32)) -> Option<Plan> {
    let other = state.window(with)?;
    let group = state.group(other.group?)?;
    let maximized = |s: &Seat| state.window(s.window).is_some_and(|w| w.maximized);
    if window == with || group.grid.kind == Kind::Maximized || group.seats.iter().any(maximized) {
        return None;
    }
    let cells = group.cells_of(with)?;
    let moved = state.window(window)?;
    if moved.group.is_some() {
        let seats =
            exchange(state, group, window, cells).filter(|_| moved.group == Some(group.id))?;
        return Some(plan_in(group, window, Class::Exchange, seats));
    }

    if top_group(state, window)?.id != group.id || !fits_in(state, group, window, cells) {
        return None;
    }
    let frame = Rect {
        x: from.0,
        y: from.1,
        ..other.frame
    };
    other.limits.allows(frame).then_some(())?;
    let mut plan = plan_in(group, window, Class::Exchange, vec![Seat { window, cells }]);
    plan.evicts = Some((with, frame));
    Some(plan)
}

/// What the intent `intent` of the window `window` does (MIKSPEC-0110.R13),
/// worked out in full before anything changes, or none when it has no valid
/// placement.
pub fn solve(state: &State, window: WindowId, intent: Intent) -> Option<Plan> {
    let want = match intent {
        Intent::Maximize => return maximize(state, window),
        Intent::Swap { with, from } => return swap(state, window, with, from),
        Intent::Place(want) => want,
    };
    let own = state.window(window)?.group.and_then(|id| state.group(id));
    let Some(group) = own.filter(|g| g.grid.kind != Kind::Maximized) else {
        return on_its_own(state, window, want);
    };
    match in_group(state, group, window, want) {
        Resolved::Done(plan) => Some(plan),
        Resolved::Refused => None,
        Resolved::Pass => on_its_own(state, window, want),
    }
}

impl Plan {
    /// The frames that the windows of the home group that change get in a
    /// work area of `state`.
    pub fn frames(&self, state: &State) -> Vec<(WindowId, Rect)> {
        let grid = match &self.home {
            Home::Group(id) => state.group(*id).map(|g| g.grid),
            Home::New(grid) | Home::Remake(_, grid) => Some(*grid),
        };
        let Some(grid) = grid else {
            return Vec::new();
        };
        let evicted = self.evicts.iter().map(|&(window, frame)| (window, frame));
        self.seats
            .iter()
            .map(|s| (s.window, grid.region_rect(s.cells, state.area)))
            .chain(evicted)
            .collect()
    }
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
    fn arrows_held_together_are_a_vector_per_axis() {
        let state = state_of(group_of(&[seat(1, UL)]));
        let mut free = state.clone();
        free.stack[0].group = None;
        let quarters = |cells| Some(Intent::Place(Want::quarters(cells)));

        // One axis gives the intent of its arrow, opposite arrows cancel.
        assert_eq!(
            vector_intent(&free, 1, -1, 0),
            key_intent(None, Arrow::Left)
        );
        assert_eq!(vector_intent(&free, 1, 0, 1), key_intent(None, Arrow::Down));
        assert_eq!(vector_intent(&free, 1, 0, 0), None);
        // Two axes give the corner quarter for a free window.
        assert_eq!(vector_intent(&free, 1, 1, 1), quarters(LR));
        assert_eq!(vector_intent(&free, 1, -1, -1), quarters(UL));
        // A window that holds a slot has none for two axes.
        assert_eq!(vector_intent(&state, 1, 1, 1), None);
        assert_eq!(
            vector_intent(&state, 1, 1, 0),
            key_intent(held_of(&state, 1), Arrow::Right)
        );
        // A fullscreen window has none, and so has a window that is not there.
        free.stack[0].fullscreen = true;
        assert_eq!(vector_intent(&free, 1, 1, 0), None);
        assert_eq!(vector_intent(&free, 9, 1, 0), None);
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

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 1000,
        height: 600,
    };

    fn seat(window: WindowId, cells: Cells) -> Seat {
        Seat { window, cells }
    }

    fn group_of(seats: &[Seat]) -> Group {
        Group {
            id: 1,
            grid: Grid::new(Kind::Quarters, AREA),
            seats: seats.to_vec(),
        }
    }

    fn window(id: WindowId, limits: Limits) -> WindowState {
        WindowState {
            id,
            frame: rect(300, 300),
            limits,
            group: Some(1),
            minimized: false,
            maximized: false,
            fullscreen: false,
        }
    }

    /// The group with a window for each of its seats.
    fn state_of(group: Group) -> State {
        let stack = group
            .seats
            .iter()
            .map(|s| window(s.window, Limits::NONE))
            .collect();
        State {
            area: AREA,
            groups: vec![group],
            stack,
        }
    }

    fn wants(state: &State, window: WindowId, want: Want) -> Resolved {
        in_group(state, &state.groups[0], window, want)
    }

    fn done(resolved: Resolved) -> Plan {
        match resolved {
            Resolved::Done(plan) => plan,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_window_that_takes_the_region_of_its_mate_exchanges_with_it() {
        let state = state_of(group_of(&[seat(1, UL), seat(2, UR)]));
        let plan = done(wants(&state, 1, Want::quarters(UR)));
        assert_eq!(plan.class, Class::Exchange);
        assert_eq!(plan.seats, [seat(1, UR), seat(2, UL)]);
        assert_eq!(plan.leaves, None);
        assert_eq!(plan.home, Home::Group(1));
    }

    #[test]
    fn the_windows_of_a_half_move_together_into_the_region_left_behind() {
        let state = state_of(group_of(&[seat(1, LEFT), seat(2, UR), seat(3, LR)]));
        let plan = done(wants(&state, 1, Want::quarters(RIGHT)));
        assert_eq!(plan.seats, [seat(1, RIGHT), seat(2, UL), seat(3, LL)]);
    }

    #[test]
    fn an_exchange_with_a_window_that_is_not_wholly_in_the_region_is_refused() {
        let state = state_of(group_of(&[seat(1, UL), seat(2, RIGHT)]));
        assert_eq!(wants(&state, 1, Want::quarters(UR)), Resolved::Refused);
    }

    #[test]
    fn an_exchange_that_breaks_the_limits_of_a_window_is_refused() {
        let mut state = state_of(group_of(&[seat(1, UL), seat(2, LR)]));
        state.stack[1].limits.min = (600, 0);
        // The window 2 does not fit the upper left quarter, 491 wide.
        assert_eq!(wants(&state, 1, Want::quarters(LR)), Resolved::Refused);
    }

    #[test]
    fn an_intent_that_changes_nothing_is_kept() {
        let state = state_of(group_of(&[seat(1, LEFT), seat(2, UR)]));
        let plan = done(wants(&state, 1, Want::quarters(LEFT)));
        assert_eq!((plan.class, plan.seats.len()), (Class::Keep, 0));
        assert!(plan.ends_covering());
    }

    #[test]
    fn a_window_takes_a_free_region_by_the_class_of_the_change() {
        let state = state_of(group_of(&[seat(1, UL), seat(2, LR)]));
        let class = |window, cells| done(wants(&state, window, Want::quarters(cells))).class;
        assert_eq!(class(1, TOP), Class::Expansion);
        assert_eq!(class(1, LL), Class::Relocation);
        assert_eq!(class(2, UR), Class::Relocation);

        let state = state_of(group_of(&[seat(1, LEFT)]));
        let class = |cells| done(wants(&state, 1, Want::quarters(cells))).class;
        assert_eq!(class(UL), Class::Contraction);
        assert_eq!(class(RIGHT), Class::Relocation);
        assert_eq!(class(UR), Class::Initial);
    }

    #[test]
    fn an_expansion_over_a_held_cell_is_not_done_in_the_group() {
        let state = state_of(group_of(&[seat(1, UL), seat(2, UR)]));
        assert_eq!(wants(&state, 1, Want::quarters(TOP)), Resolved::Pass);
        assert_eq!(wants(&state, 1, Want::quarters(RIGHT)), Resolved::Pass);
    }

    #[test]
    fn limits_stop_a_relocation_but_pass_an_expansion_on() {
        let mut state = state_of(group_of(&[seat(1, UL)]));
        state.stack[0].limits.max = (500, 0);
        assert_eq!(wants(&state, 1, Want::quarters(TOP)), Resolved::Pass);
        assert!(wants(&state, 1, Want::quarters(LL)).is_done());

        state.stack[0].limits.min = (600, 0);
        state.stack[0].limits.max = (0, 0);
        assert_eq!(wants(&state, 1, Want::quarters(LR)), Resolved::Refused);
    }

    #[test]
    fn a_window_alone_changes_the_type_of_its_group() {
        let state = state_of(group_of(&[seat(1, LEFT)]));
        let plan = done(wants(&state, 1, Want::thirds(0)));
        assert_eq!(plan.class, Class::Transition);
        let Home::Remake(1, grid) = plan.home else {
            panic!("{:?}", plan.home);
        };
        assert_eq!(grid.kind, Kind::Thirds);
        assert_eq!(plan.seats, [seat(1, cell::third(0))]);

        let state = state_of(group_of(&[seat(1, LEFT), seat(2, UR)]));
        assert_eq!(wants(&state, 1, Want::thirds(0)), Resolved::Pass);
    }

    #[test]
    fn a_window_alone_makes_its_group_again_with_the_lines_of_a_layout() {
        let state = state_of(group_of(&[seat(1, LEFT)]));
        let want = Want {
            lines: Lines::First(0.7),
            ..Want::quarters(LEFT)
        };
        let plan = done(wants(&state, 1, want));
        let Home::Remake(1, grid) = plan.home else {
            panic!("{:?}", plan.home);
        };
        assert_eq!(grid.column_spans(AREA)[0].1, 687);
    }

    /// Two groups, 1 with the windows 1 and 2 and 2 with the window 3, a
    /// floating window 4 and a window 5 above them all, as a stack.
    fn two_groups() -> State {
        let mut state = state_of(group_of(&[seat(1, LEFT), seat(2, UR)]));
        let mut other = group_of(&[seat(3, LEFT)]);
        other.id = 2;
        state.groups.push(other);
        state.stack.push(window(3, Limits::NONE));
        state.stack[2].group = Some(2);
        let mut floating = window(4, Limits::NONE);
        floating.group = None;
        floating.frame = Rect {
            x: 900,
            y: 500,
            width: 50,
            height: 50,
        };
        state.stack.insert(0, floating);
        state
    }

    #[test]
    fn the_group_with_the_highest_window_is_on_top() {
        let state = two_groups();
        assert_eq!(top_group(&state, 4).map(|g| g.id), Some(2));
        // The window 3 is in the group 2 itself, so the group 1 is on top.
        assert_eq!(top_group(&state, 3).map(|g| g.id), Some(1));
    }

    #[test]
    fn a_window_above_the_group_over_its_bounds_means_no_group_on_top() {
        let mut state = two_groups();
        assert_eq!(top_group(&state, 3).map(|g| g.id), Some(1));
        let mut other = window(5, Limits::NONE);
        other.group = None;
        other.frame = rect(100, 100);
        state.stack.push(other);
        assert_eq!(top_group(&state, 4), None);

        state.stack[4].minimized = true;
        assert_eq!(top_group(&state, 4).map(|g| g.id), Some(2));
    }

    #[test]
    fn a_group_with_a_maximized_window_is_not_on_top() {
        let mut state = two_groups();
        state.stack[3].maximized = true;
        // The group 1 is covered by the maximized window above it.
        assert_eq!(top_group(&state, 4), None);
        assert_eq!(top_group(&state, 3).map(|g| g.id), Some(1));
    }

    #[test]
    fn a_floating_window_takes_the_free_region_of_the_group_on_top() {
        let state = two_groups();
        let plan = on_its_own(&state, 4, Want::quarters(RIGHT)).unwrap();
        assert_eq!(plan.home, Home::Group(2));
        assert_eq!(plan.seats, [seat(4, RIGHT)]);
        assert_eq!(plan.leaves, None);
        assert_eq!(plan.frames(&state)[0].1, rect_at(503, 6, 491, 588));
    }

    fn rect_at(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_region_that_is_not_free_gives_a_new_group() {
        let state = two_groups();
        let plan = on_its_own(&state, 4, Want::quarters(LEFT)).unwrap();
        let Home::New(grid) = plan.home else {
            panic!("{:?}", plan.home);
        };
        assert_eq!(grid.kind, Kind::Quarters);

        let plan = on_its_own(&state, 4, Want::thirds(1)).unwrap();
        assert!(matches!(plan.home, Home::New(_)));
    }

    #[test]
    fn a_window_that_does_not_fit_the_region_has_no_placement() {
        let mut state = two_groups();
        state.stack[0].limits.min = (1200, 0);
        assert_eq!(on_its_own(&state, 4, Want::quarters(RIGHT)), None);
        assert_eq!(maximize(&state, 4), None);
    }

    #[test]
    fn a_window_of_a_group_that_asks_for_a_region_of_another_leaves_its_group() {
        let state = two_groups();
        // The window 1 asks for the upper right quarter, which the window 2
        // holds, and it goes to the group 2, which is on top of it.
        let plan = solve(&state, 1, Intent::Place(Want::quarters(UR))).unwrap();
        assert_eq!(plan.leaves, Some(1));
        assert_eq!(plan.home, Home::Group(2));
        assert_eq!(plan.class, Class::Initial);
    }

    #[test]
    fn a_window_in_its_group_does_what_the_group_makes_of_it() {
        let state = two_groups();
        let plan = solve(&state, 1, Intent::Place(Want::quarters(UL))).unwrap();
        assert_eq!(
            (plan.class, plan.home),
            (Class::Contraction, Home::Group(1))
        );

        // A refused exchange changes nothing and does not take it out.
        let state = state_of(group_of(&[seat(1, UL), seat(2, RIGHT)]));
        assert_eq!(solve(&state, 1, Intent::Place(Want::quarters(UR))), None);
    }

    #[test]
    fn a_window_of_a_group_on_another_output_holds_no_slot_here() {
        let mut state = two_groups();
        state.stack[0].group = Some(9);
        let plan = solve(&state, 4, Intent::Place(Want::quarters(RIGHT))).unwrap();
        assert_eq!(plan.leaves, Some(9));
    }

    #[test]
    fn maximizing_has_two_forms() {
        let state = two_groups();
        let local = solve(&state, 1, Intent::Maximize).unwrap();
        assert_eq!((local.maximize, local.seats.len()), (Some(Form::Local), 0));
        assert_eq!(local.home, Home::Group(1));

        let alone = solve(&state, 4, Intent::Maximize).unwrap();
        assert_eq!(alone.maximize, Some(Form::Standalone));
        assert_eq!(alone.seats, [seat(4, cell::WHOLE)]);
        assert_eq!(alone.frames(&state)[0].1, rect_at(6, 6, 988, 588));
        assert!(!alone.ends_covering());
    }

    fn thirds_state(held: &[(WindowId, usize)]) -> State {
        let seats: Vec<Seat> = held.iter().map(|&(w, c)| seat(w, cell::third(c))).collect();
        let mut group = group_of(&seats);
        group.grid = Grid::new(Kind::Thirds, AREA);
        state_of(group)
    }

    #[test]
    fn a_window_takes_a_free_slot_of_a_group_whatever_group_or_state_it_has() {
        let mut state = thirds_state(&[(1, 0)]);
        // 2 floats, 3 is maximized with no group, 4 is alone in another group.
        let mut floating = window(2, Limits::NONE);
        floating.group = None;
        let mut covering = window(3, Limits::NONE);
        covering.group = None;
        covering.maximized = true;
        let mut other = window(4, Limits::NONE);
        other.group = Some(2);
        state.stack.extend([floating, covering, other]);
        let own = Group {
            id: 2,
            grid: Grid::new(Kind::Quarters, AREA),
            seats: vec![seat(4, cell::LEFT)],
        };
        state.groups.push(own);

        for window in [2, 3, 4] {
            let plan = into_slot(&state, window, 1, cell::third(2)).unwrap();
            assert_eq!(plan.home, Home::Group(1));
            assert_eq!(plan.seats, [seat(window, cell::third(2))]);
            assert_eq!(plan.evicts, None);
            assert_eq!(plan.leaves, state.window(window).and_then(|w| w.group));
        }
        // A held slot, a region of another type and a group that is not there are not
        // slots to take.
        assert!(into_slot(&state, 2, 1, cell::third(0)).is_none());
        assert!(into_slot(&state, 2, 1, cell::UL).is_none());
        assert!(into_slot(&state, 2, 7, cell::third(1)).is_none());
    }

    #[test]
    fn a_window_that_does_not_fit_a_slot_does_not_take_it_and_a_member_relocates() {
        let mut state = thirds_state(&[(1, 0), (2, 1)]);
        state.stack[1].limits = Limits {
            min: (0, 0),
            max: (10, 0),
        };
        assert!(into_slot(&state, 2, 1, cell::third(2)).is_none());

        let state = thirds_state(&[(1, 0), (2, 1)]);
        let plan = into_slot(&state, 2, 1, cell::third(2)).unwrap();
        assert_eq!(plan.class, Class::Relocation);
        assert_eq!(plan.leaves, None);
    }

    #[test]
    fn a_window_of_thirds_swaps_with_the_one_in_the_middle_slot() {
        let state = thirds_state(&[(1, 0), (2, 1), (3, 2)]);
        let plan = done(wants(&state, 1, Want::thirds(1)));
        assert_eq!(plan.class, Class::Exchange);
        assert_eq!(
            plan.seats,
            [seat(1, cell::third(1)), seat(2, cell::third(0))]
        );

        // The window in the middle takes the last slot, the same way.
        let plan = done(wants(&state, 2, Want::thirds(2)));
        assert_eq!(plan.class, Class::Exchange);
        assert_eq!(
            plan.seats,
            [seat(2, cell::third(2)), seat(3, cell::third(1))]
        );
    }

    #[test]
    fn a_window_of_thirds_moves_into_an_empty_slot_and_leaves_its_own_empty() {
        let state = thirds_state(&[(1, 0), (2, 1)]);
        let plan = done(wants(&state, 1, Want::thirds(2)));
        assert_eq!(plan.class, Class::Relocation);
        assert_eq!(plan.seats, [seat(1, cell::third(2))]);
        assert_eq!(plan.home, Home::Group(1));

        let plan = done(wants(&state, 2, Want::thirds(2)));
        assert_eq!(plan.seats, [seat(2, cell::third(2))]);
    }

    // Does what a plan says to the state, as the server does: the window
    // leaves the group that it gives up, the home group is made or changes,
    // and the windows of the plan hold their regions.
    impl State {
        /// The number of the group that `home` names, made when it is new.
        fn home_group(&mut self, home: &Home) -> GroupId {
            match home {
                Home::Group(id) => *id,
                Home::Remake(id, grid) => {
                    self.groups.iter_mut().find(|g| g.id == *id).unwrap().grid = *grid;
                    *id
                }
                Home::New(grid) => {
                    let id = self.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
                    let seats = Vec::new();
                    self.groups.push(Group {
                        id,
                        grid: *grid,
                        seats,
                    });
                    id
                }
            }
        }

        fn apply(&mut self, plan: &Plan) {
            let home = self.home_group(&plan.home);
            let left = plan.leaves.filter(|&id| id != home);
            for g in self.groups.iter_mut().filter(|g| Some(g.id) == left) {
                g.seats.retain(|s| s.window != plan.window);
            }

            let group = self.groups.iter_mut().find(|g| g.id == home).unwrap();
            for seat in &plan.seats {
                group.seats.retain(|s| s.window != seat.window);
                group.seats.push(*seat);
            }
            for seat in &plan.seats {
                let held = self.stack.iter_mut().find(|w| w.id == seat.window);
                held.unwrap().group = Some(home);
            }

            if plan.maximize.is_some() {
                self.stack
                    .iter_mut()
                    .find(|w| w.id == plan.window)
                    .unwrap()
                    .maximized = true;
            }
            self.groups.retain(|g| !g.seats.is_empty());
        }
    }

    /// Every ordered choice of up to four regions of Quarters that share no
    /// cell, as the regions that the windows 1, 2, 3 and 4 hold.
    fn arrangements() -> Vec<Vec<Cells>> {
        let masks: Vec<Cells> = (1..16)
            .filter(|&m| shape(Kind::Quarters, m).is_some())
            .collect();
        let mut out = Vec::new();
        let mut stack = vec![Vec::new()];
        while let Some(chosen) = stack.pop() {
            if !chosen.is_empty() {
                out.push(chosen.clone());
            }
            if chosen.len() == 4 {
                continue;
            }
            for &m in &masks {
                if chosen.iter().all(|c| c & m == 0) {
                    let mut next = chosen.clone();
                    next.push(m);
                    stack.push(next);
                }
            }
        }
        out
    }

    /// Whether every group of `state` is valid, no window is in two groups
    /// and each window's group is the one that holds its seat.
    fn consistent(state: &State) -> bool {
        let valid = state.groups.iter().all(|g| g.valid());
        let seated = state.stack.iter().all(|w| {
            let holding: Vec<&Group> = state
                .groups
                .iter()
                .filter(|g| g.cells_of(w.id).is_some())
                .collect();
            match w.group {
                Some(id) => holding.len() == 1 && holding[0].id == id,
                None => holding.is_empty(),
            }
        });
        valid && seated
    }

    #[test]
    fn no_key_intent_breaks_a_valid_quarters_arrangement() {
        let mut solved = 0;
        for regions in arrangements() {
            let seats: Vec<Seat> = regions
                .iter()
                .enumerate()
                .map(|(i, &c)| seat(i as WindowId + 1, c))
                .collect();
            let mut state = state_of(group_of(&seats));
            // A floating window, which every key can place as well.
            let mut floating = window(9, Limits::NONE);
            floating.group = None;
            state.stack.push(floating);
            assert!(consistent(&state), "{regions:?}");

            let ids: Vec<WindowId> = state.stack.iter().map(|w| w.id).collect();
            for id in ids {
                for key in [Arrow::Left, Arrow::Right, Arrow::Up, Arrow::Down] {
                    let Some(intent) = for_key(&state, id, key) else {
                        continue;
                    };
                    let Some(plan) = solve(&state, id, intent) else {
                        continue;
                    };
                    let mut after = state.clone();
                    after.apply(&plan);
                    assert!(consistent(&after), "{regions:?} {id} {key:?} {plan:?}");
                    solved += 1;
                }
            }
        }
        assert!(solved > 1000, "{solved}");
    }

    /// A floating window 9 and the group 1 with the windows of `seats`.
    fn with_floating(seats: &[Seat]) -> State {
        let mut state = state_of(group_of(seats));
        let mut floating = window(9, Limits::NONE);
        floating.group = None;
        floating.frame = Rect {
            x: 900,
            y: 500,
            width: 50,
            height: 50,
        };
        state.stack.push(floating);
        state
    }

    fn swapped(state: &State, window: WindowId, with: WindowId) -> Option<Plan> {
        swap(state, window, with, (40, 30))
    }

    #[test]
    fn a_swap_in_one_group_is_the_exchange_of_the_solver() {
        let state = state_of(group_of(&[seat(1, UL), seat(2, UR), seat(3, BOTTOM)]));
        let plan = swapped(&state, 1, 2).unwrap();
        let group = &state.groups[0];
        assert_eq!(plan.class, Class::Exchange);
        assert_eq!(Some(plan.seats.clone()), exchange(&state, group, 1, UR));
        assert_eq!((plan.evicts, plan.leaves), (None, None));
        // A region that is not equivalent to the one held gives no swap.
        assert_eq!(swapped(&state, 1, 3), None);
        assert_eq!(swapped(&state, 1, 1), None);
    }

    #[test]
    fn a_swap_that_breaks_a_limit_or_meets_a_maximized_window_is_not_valid() {
        let mut state = state_of(group_of(&[seat(1, UL), seat(2, LR)]));
        assert!(swapped(&state, 1, 2).is_some());
        state.stack[1].limits.min = (600, 0);
        assert_eq!(swapped(&state, 1, 2), None);
        state.stack[1].limits.min = (0, 0);
        state.stack[0].maximized = true;
        assert_eq!(swapped(&state, 1, 2), None);
    }

    #[test]
    fn a_floating_window_takes_the_slot_and_the_other_leaves_the_group() {
        let state = with_floating(&[seat(1, LEFT), seat(2, UR)]);
        let plan = swapped(&state, 9, 2).unwrap();
        assert_eq!(plan.seats, [seat(9, UR)]);
        assert_eq!(plan.home, Home::Group(1));
        let frame = Rect {
            x: 40,
            y: 30,
            ..rect(300, 300)
        };
        assert_eq!(plan.evicts, Some((2, frame)));
        let frames = plan.frames(&state);
        assert_eq!(frames[1], (2, frame));
        assert_eq!(frames[0].0, 9);
    }

    #[test]
    fn a_floating_swap_needs_the_top_group_and_frames_within_the_limits() {
        let mut state = with_floating(&[seat(1, LEFT), seat(2, UR)]);
        state.stack[2].limits.min = (700, 0);
        assert_eq!(swapped(&state, 9, 2), None);
        state.stack[2].limits.min = (0, 0);
        // The other window must be allowed its own size at the new place.
        state.stack[1].limits.max = (200, 0);
        assert_eq!(swapped(&state, 9, 2), None);
        state.stack[1].limits.max = (0, 0);
        state.stack[0].maximized = true;
        assert_eq!(swapped(&state, 9, 2), None);
        // A window of another group is not swapped by a window of this one.
        let mut grouped = state_of(group_of(&[seat(1, UL)]));
        grouped.groups[0].id = 2;
        grouped.stack[0].group = Some(2);
        let mut third = window(3, Limits::NONE);
        third.group = Some(1);
        grouped.stack.push(third);
        assert_eq!(swapped(&grouped, 3, 1), None);
    }

    #[test]
    fn solve_resolves_a_swap_intent() {
        let state = state_of(group_of(&[seat(1, UL), seat(2, UR)]));
        let intent = Intent::Swap {
            with: 2,
            from: (0, 0),
        };
        assert_eq!(solve(&state, 1, intent), swapped(&state, 1, 2));
    }
}
