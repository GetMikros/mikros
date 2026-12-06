//! The solver of the placement of windows in tile groups
//! (MIKSPEC-0110.R13): it works on plain data, so that what it decides can be
//! tested without a server. This part holds the cells and the shapes of the
//! regions that windows hold.

use super::grid::{Cells, Kind};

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
}
