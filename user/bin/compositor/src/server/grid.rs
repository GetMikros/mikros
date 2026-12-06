//! The grid of a tile group (MIKSPEC-0110.R24): up to three columns and two
//! rows of cells. Each line is stored as the fraction of the width or height
//! left after the gaps at which it lies, so that it keeps its place relative
//! to the area when the area changes. A window holds a region, which is a set
//! of cells. This module only works out rectangles and moves lines; which
//! window holds which region is the business of the server.

use super::Rect;

/// The gap between two slots and between a slot and an edge of the work
/// area, in logical pixels.
pub const GAP: i32 = 6;

/// A work area that is this many logical pixels or fewer in a dimension has
/// no gaps in that dimension.
const NO_GAP_UP_TO: i32 = 12;

/// The least width or height that a line leaves a column or a row, in
/// logical pixels.
pub const MIN_SLOT: i32 = 24;

/// The type of a layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One region, the whole bounds.
    Maximized,
    /// Two columns and two rows of cells.
    Quarters,
    /// Three columns of cells that span the full height.
    Thirds,
}

/// The direction in which a line runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// A line from top to bottom, which divides columns.
    Vertical,
    /// A line from left to right, which divides rows.
    Horizontal,
}

/// A set of cells, one bit for each, the cell of the row `r` and the column
/// `c` having the bit `2 * r + c` in Quarters, the cell of the column `c`
/// the bit `c` in Thirds, and the one cell of Maximized the bit 0.
pub type Cells = u8;

/// The grid of a group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub kind: Kind,
    /// The ratios of the extent after the gaps at which the vertical lines
    /// lie, counted from the left: one in Quarters, two in Thirds.
    vertical: [f64; 2],
    /// The ratio at which the horizontal line of Quarters lies, from the top.
    horizontal: f64,
}

/// The gap of a dimension of `length` pixels.
fn gap_in(length: i32) -> i32 {
    if length <= NO_GAP_UP_TO { 0 } else { GAP }
}

/// The pixel at which a line of ratio `ratio` lies in `total` pixels.
fn cut(total: i32, ratio: f64) -> i32 {
    ((f64::from(total) * ratio + 1e-6).floor() as i32).clamp(0, total.max(0))
}

impl Grid {
    /// The grid of `kind` for a work area of `area`, with columns and rows of
    /// equal whole-pixel size and the leftover pixels in the last one.
    pub fn new(kind: Kind, area: Rect) -> Grid {
        let (bounds, _, _) = Grid::bounds_of(area);
        let ratio = |total: i32, parts: i32| {
            if total <= 0 {
                1.0 / f64::from(parts)
            } else {
                f64::from(total / parts) / f64::from(total)
            }
        };

        let probe = |columns: i32| bounds.width - gap_in(area.width) * (columns - 1);
        let (v0, v1, h) = match kind {
            Kind::Maximized => (1.0, 1.0, 1.0),
            Kind::Quarters => {
                let rows = bounds.height - gap_in(area.height);
                (ratio(probe(2), 2), 1.0, ratio(rows, 2))
            }
            Kind::Thirds => {
                let r = ratio(probe(3), 3);
                (r, 2.0 * r, 1.0)
            }
        };

        Grid {
            kind,
            vertical: [v0, v1],
            horizontal: h,
        }
    }

    /// The grid of `kind` for `area` with the first vertical line at the
    /// fraction `ratio` of the width left after the gaps, kept so that no
    /// column is lower than `MIN_SLOT`.
    pub fn with_first_line(kind: Kind, area: Rect, ratio: f64) -> Grid {
        let mut grid = Grid::new(kind, area);
        let (bounds, gx, _) = Grid::bounds_of(area);
        let total = bounds.width - gx;
        if grid.columns() == 2 && total > 2 * MIN_SLOT {
            let cut_at = cut(total, ratio).clamp(MIN_SLOT, total - MIN_SLOT);
            grid.vertical[0] = f64::from(cut_at) / f64::from(total);
        }
        grid
    }

    /// The bounds of a group in a work area of `area`, which is the area
    /// inset by the gap, with the gap of each dimension.
    fn bounds_of(area: Rect) -> (Rect, i32, i32) {
        let (gx, gy) = (gap_in(area.width), gap_in(area.height));
        let bounds = Rect {
            x: area.x + gx,
            y: area.y + gy,
            width: area.width - 2 * gx,
            height: area.height - 2 * gy,
        };
        (bounds, gx, gy)
    }

    /// The bounds of the group in a work area of `area`.
    pub fn bounds(&self, area: Rect) -> Rect {
        Grid::bounds_of(area).0
    }

    /// The number of columns.
    pub fn columns(&self) -> usize {
        match self.kind {
            Kind::Maximized => 1,
            Kind::Quarters => 2,
            Kind::Thirds => 3,
        }
    }

    /// The number of rows.
    pub fn rows(&self) -> usize {
        if self.kind == Kind::Quarters { 2 } else { 1 }
    }

    /// The number of cells.
    pub fn cells(&self) -> usize {
        self.columns() * self.rows()
    }

    /// The ranges `(start, length)` of the columns, left to right, in a
    /// work area of `area`.
    pub fn column_spans(&self, area: Rect) -> Vec<(i32, i32)> {
        let (bounds, gx, _) = Grid::bounds_of(area);
        let n = self.columns();
        let total = bounds.width - gx * (n as i32 - 1);
        spans(bounds.x, gx, total, &self.vertical[..n - 1])
    }

    /// The ranges `(start, length)` of the rows, top to bottom.
    pub fn row_spans(&self, area: Rect) -> Vec<(i32, i32)> {
        let (bounds, _, gy) = Grid::bounds_of(area);
        let n = self.rows();
        let total = bounds.height - gy * (n as i32 - 1);
        let ratios = [self.horizontal];
        spans(bounds.y, gy, total, &ratios[..n - 1])
    }

    /// The rectangle of the region that holds the cells `cells`, which
    /// ought to be a rectangle of cells, in a work area of `area`.
    pub fn region_rect(&self, cells: Cells, area: Rect) -> Rect {
        let (columns, rows) = (self.column_spans(area), self.row_spans(area));
        let n = self.columns();

        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for cell in (0..self.cells()).filter(|c| cells & (1 << c) != 0) {
            let (c, r) = (cell % n, cell / n);
            x0 = x0.min(columns[c].0);
            y0 = y0.min(rows[r].0);
            x1 = x1.max(columns[c].0 + columns[c].1);
            y1 = y1.max(rows[r].0 + rows[r].1);
        }

        if x0 > x1 {
            return Rect {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            };
        }

        Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }

    /// The lines of the grid, as the axis and the number of the line.
    pub fn lines(&self) -> Vec<(Axis, usize)> {
        let mut lines: Vec<(Axis, usize)> = (0..self.columns() - 1)
            .map(|i| (Axis::Vertical, i))
            .collect();
        if self.rows() == 2 {
            lines.push((Axis::Horizontal, 0));
        }
        lines
    }

    /// The pixel offset from the start of the bounds, along the extent that
    /// the gaps leave, at which the line lies, and that extent.
    fn offset(&self, axis: Axis, index: usize, area: Rect) -> (i32, i32) {
        let (bounds, gx, gy) = Grid::bounds_of(area);
        match axis {
            Axis::Vertical => {
                let total = bounds.width - gx * (self.columns() as i32 - 1);
                (cut(total, self.vertical[index]), total)
            }
            Axis::Horizontal => {
                let total = bounds.height - gy;
                (cut(total, self.horizontal), total)
            }
        }
    }

    /// The position of the line in the coordinates of the output, which is
    /// where the slots after it start.
    pub fn line_position(&self, axis: Axis, index: usize, area: Rect) -> i32 {
        let (bounds, _, _) = Grid::bounds_of(area);
        let (offset, _) = self.offset(axis, index, area);
        let start = if axis == Axis::Vertical {
            bounds.x
        } else {
            bounds.y
        };
        let gap = if axis == Axis::Vertical {
            gap_in(area.width)
        } else {
            gap_in(area.height)
        };
        start + offset + gap * (index as i32 + 1)
    }

    /// Moves the line to `wanted`, in the coordinates of the output of the
    /// start of the slot after it. The line stays at least `MIN_SLOT` from
    /// its neighbours, and stops at the position nearest to `wanted` at
    /// which `fits` holds for the grid, looking from `wanted` back to the
    /// place where the line is. Says whether the line moved.
    pub fn move_line(
        &mut self,
        axis: Axis,
        index: usize,
        wanted: i32,
        area: Rect,
        fits: &dyn Fn(&Grid) -> bool,
    ) -> bool {
        let (current, total) = self.offset(axis, index, area);
        let (bounds, gx, gy) = Grid::bounds_of(area);
        let (start, gap) = match axis {
            Axis::Vertical => (bounds.x, gx),
            Axis::Horizontal => (bounds.y, gy),
        };
        // The offset along the extent of the line that the wanted place of
        // the first slot after it gives.
        let target = wanted - start - gap * (index as i32 + 1);
        let (lo, hi) = self.limits(axis, index, total);
        let mut at = target.clamp(lo, hi.max(lo));
        let step = if at > current { -1 } else { 1 };

        while at != current {
            let mut moved = *self;
            moved.set_offset(axis, index, at, total);
            if fits(&moved) {
                *self = moved;
                return true;
            }
            at += step;
        }
        false
    }

    /// The least and the greatest offset of a line along the extent that
    /// the gaps leave, between its neighbours.
    fn limits(&self, axis: Axis, index: usize, total: i32) -> (i32, i32) {
        let lines: Vec<i32> = match axis {
            Axis::Vertical => self.vertical[..self.columns() - 1]
                .iter()
                .map(|r| cut(total, *r))
                .collect(),
            Axis::Horizontal => vec![cut(total, self.horizontal)],
        };
        let before = if index == 0 { 0 } else { lines[index - 1] };
        let after = lines.get(index + 1).copied().unwrap_or(total);
        (before + MIN_SLOT, after - MIN_SLOT)
    }

    fn set_offset(&mut self, axis: Axis, index: usize, offset: i32, total: i32) {
        let ratio = f64::from(offset) / f64::from(total.max(1));
        match axis {
            Axis::Vertical => self.vertical[index] = ratio,
            Axis::Horizontal => self.horizontal = ratio,
        }
    }
}

/// The ranges of the parts of `total` pixels that the lines at `ratios`
/// divide, from `start` on with a gap of `gap` between two parts.
fn spans(start: i32, gap: i32, total: i32, ratios: &[f64]) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    let (mut at, mut used) = (start, 0);
    for ratio in ratios {
        let line = cut(total, *ratio);
        out.push((at, line - used));
        at += line - used + gap;
        used = line;
    }
    out.push((at, total - used));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 1000,
        height: 600,
    };

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn quarters_divide_the_bounds_in_two_columns_and_two_rows() {
        let grid = Grid::new(Kind::Quarters, AREA);
        // The bounds are 988 by 588, 982 and 582 after the gap between.
        assert_eq!(grid.region_rect(0b0001, AREA), rect(6, 6, 491, 291));
        assert_eq!(grid.region_rect(0b0010, AREA), rect(503, 6, 491, 291));
        assert_eq!(grid.region_rect(0b1000, AREA), rect(503, 303, 491, 291));
        // A column and a row are regions of two cells.
        assert_eq!(grid.region_rect(0b0101, AREA), rect(6, 6, 491, 588));
        assert_eq!(grid.region_rect(0b0011, AREA), rect(6, 6, 988, 291));
    }

    #[test]
    fn thirds_have_equal_widths_and_the_remainder_goes_to_the_last() {
        let area = rect(0, 0, 1001, 600);
        let grid = Grid::new(Kind::Thirds, area);
        let widths: Vec<i32> = grid.column_spans(area).iter().map(|c| c.1).collect();
        // 989 less two gaps of 6 is 977: 325, 325 and 327.
        assert_eq!(widths, [325, 325, 327]);
        assert_eq!(grid.rows(), 1);
        assert_eq!(grid.region_rect(0b111, area), rect(6, 6, 989, 588));
    }

    #[test]
    fn the_first_line_can_start_at_another_fraction() {
        let grid = Grid::with_first_line(Kind::Quarters, AREA, 0.7);
        let widths: Vec<i32> = grid.column_spans(AREA).iter().map(|c| c.1).collect();
        // 982 pixels remain after the gap: 687 and 295.
        assert_eq!(widths, [687, 295]);

        let narrow = rect(0, 0, 100, 600);
        let grid = Grid::with_first_line(Kind::Quarters, narrow, 0.01);
        assert_eq!(grid.column_spans(narrow)[0].1, MIN_SLOT);
    }

    #[test]
    fn maximized_is_the_bounds() {
        let grid = Grid::new(Kind::Maximized, AREA);
        assert_eq!(grid.region_rect(1, AREA), rect(6, 6, 988, 588));
    }

    #[test]
    fn a_dimension_of_twelve_pixels_or_less_has_no_gap() {
        let area = rect(0, 0, 12, 600);
        let grid = Grid::new(Kind::Quarters, area);
        assert_eq!(grid.column_spans(area), [(0, 6), (6, 6)]);
        assert_eq!(grid.row_spans(area), [(6, 291), (303, 291)]);
    }

    #[test]
    fn lines_keep_their_ratio_when_the_area_changes() {
        let mut grid = Grid::new(Kind::Quarters, AREA);
        assert!(grid.move_line(Axis::Vertical, 0, 303, AREA, &|_| true));
        let big = rect(0, 0, 2000, 600);
        // 291 of 982 pixels become about 587 of 1982.
        let first = grid.column_spans(big)[0].1;
        assert!((586..=589).contains(&first), "{first}");
    }

    #[test]
    fn a_line_stops_24_pixels_from_the_edge_and_from_the_other_line() {
        let area = rect(0, 0, 1001, 600);
        let mut grid = Grid::new(Kind::Thirds, area);
        // The first line cannot go past the second, 24 pixels away from it.
        assert!(grid.move_line(Axis::Vertical, 0, 990, area, &|_| true));
        let columns = grid.column_spans(area);
        assert_eq!(columns[1].1, MIN_SLOT);
        assert!(!grid.move_line(Axis::Vertical, 0, 990, area, &|_| true));
        // Nor into the edge.
        assert!(grid.move_line(Axis::Vertical, 0, -50, area, &|_| true));
        assert_eq!(grid.column_spans(area)[0].1, MIN_SLOT);
    }

    #[test]
    fn a_line_stops_at_the_nearest_place_where_the_constraints_hold() {
        let mut grid = Grid::new(Kind::Quarters, AREA);
        // The first column must stay at least 400 pixels wide.
        let wide = |g: &Grid| g.column_spans(AREA)[0].1 >= 400;
        assert!(grid.move_line(Axis::Vertical, 0, 100, AREA, &wide));
        assert_eq!(grid.column_spans(AREA)[0].1, 400);
    }

    #[test]
    fn a_line_that_cannot_move_stays_and_reports_it() {
        let mut grid = Grid::new(Kind::Quarters, AREA);
        let before = grid;
        assert!(
            !grid.move_line(Axis::Vertical, 0, 100, AREA, &|g| g.column_spans(AREA)[0].1
                >= 491)
        );
        assert_eq!(grid, before);
    }

    #[test]
    fn the_horizontal_line_moves_on_its_own() {
        let mut grid = Grid::new(Kind::Quarters, AREA);
        let columns = grid.column_spans(AREA);
        assert!(grid.move_line(Axis::Horizontal, 0, 6 + 200 + 6, AREA, &|_| true));
        assert_eq!(grid.row_spans(AREA)[0], (6, 200));
        assert_eq!(grid.column_spans(AREA), columns);
    }
}
