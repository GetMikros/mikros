//! What a tile group's grid gives the handles and the resize of its windows
//! (MIKSPEC-0110.R25): the stretches of the lines that have a window on both
//! sides, the lines along the edges of a region, and the check that a window
//! keeps its size constraints when a line moves. It works on plain data.

use super::grid::{Axis, Cells, Grid};
use super::solve::Limits;
use super::{Rect, SurfaceId};

/// The part of a line of a group that has a handle: the rectangle of its gap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandleLine {
    pub axis: Axis,
    pub index: usize,
    pub rect: Rect,
}

/// The window that holds the cell `cell` of `grid`, if one does.
fn holder(seats: &[(SurfaceId, Cells)], cell: usize) -> Option<SurfaceId> {
    seats
        .iter()
        .find(|(_, cells)| cells & (1 << cell) != 0)
        .map(|(window, _)| *window)
}

/// The smallest rectangle that holds `a` and `b`.
fn join(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    Rect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    }
}

/// The lines of `grid` that have a handle, for the windows in `seats` in a
/// work area of `area`: each stretch of a line that separates the regions of
/// two different windows has one, and the stretches of a line that no window
/// crosses between them make one handle.
pub fn handles(grid: &Grid, seats: &[(SurfaceId, Cells)], area: Rect) -> Vec<HandleLine> {
    let columns = grid.column_spans(area);
    let rows = grid.row_spans(area);
    let n = grid.columns();
    let mut out = Vec::new();

    for (axis, index) in grid.lines() {
        let mut rect: Option<Rect> = None;
        let along = if axis == Axis::Vertical {
            rows.len()
        } else {
            columns.len()
        };

        for part in 0..along {
            // The cells on the two sides of the stretch.
            let (before, after) = match axis {
                Axis::Vertical => (part * n + index, part * n + index + 1),
                Axis::Horizontal => (part, n + part),
            };
            let (Some(a), Some(b)) = (holder(seats, before), holder(seats, after)) else {
                continue;
            };
            if a == b {
                continue;
            }

            let stretch = match axis {
                Axis::Vertical => {
                    let gap = columns[index + 1].0 - (columns[index].0 + columns[index].1);
                    Rect {
                        x: columns[index + 1].0 - gap,
                        y: rows[part].0,
                        width: gap,
                        height: rows[part].1,
                    }
                }
                Axis::Horizontal => {
                    let gap = rows[1].0 - (rows[0].0 + rows[0].1);
                    Rect {
                        x: columns[part].0,
                        y: rows[1].0 - gap,
                        width: columns[part].1,
                        height: gap,
                    }
                }
            };
            rect = Some(rect.map_or(stretch, |r| join(r, stretch)));
        }

        if let Some(rect) = rect {
            out.push(HandleLine { axis, index, rect });
        }
    }
    out
}

/// The gap that the line `index` of `axis` leaves between its two slots in
/// a work area of `area`.
pub fn gap_of(grid: &Grid, axis: Axis, index: usize, area: Rect) -> i32 {
    let spans = match axis {
        Axis::Vertical => grid.column_spans(area),
        Axis::Horizontal => grid.row_spans(area),
    };
    spans[index + 1].0 - (spans[index].0 + spans[index].1)
}

/// The first and the last column and row of the region of `cells`.
fn extent(grid: &Grid, cells: Cells) -> (usize, usize, usize, usize) {
    let n = grid.columns();
    let held: Vec<usize> = (0..grid.cells())
        .filter(|c| cells & (1 << c) != 0)
        .collect();
    let columns = held.iter().map(|c| c % n);
    let rows = held.iter().map(|c| c / n);
    (
        columns.clone().min().unwrap_or(0),
        columns.max().unwrap_or(0),
        rows.clone().min().unwrap_or(0),
        rows.max().unwrap_or(0),
    )
}

/// Whether the region of `cells` has an edge on the line `index` of `axis`,
/// so that the region changes when the line moves.
pub fn has_edge_on(grid: &Grid, cells: Cells, axis: Axis, index: usize) -> bool {
    let (left, right, top, bottom) = extent(grid, cells);
    match axis {
        Axis::Vertical => right == index || left == index + 1,
        Axis::Horizontal => bottom == index || top == index + 1,
    }
}

/// The line that lies along the left edge of the region of `cells`, none
/// when that edge is an edge of the bounds.
pub fn line_left(grid: &Grid, cells: Cells) -> Option<(Axis, usize)> {
    let (first, ..) = extent(grid, cells);
    first.checked_sub(1).map(|i| (Axis::Vertical, i))
}

/// The line along the right edge of the region of `cells`.
pub fn line_right(grid: &Grid, cells: Cells) -> Option<(Axis, usize)> {
    let (_, last, ..) = extent(grid, cells);
    (last + 1 < grid.columns()).then_some((Axis::Vertical, last))
}

/// The line along the top edge of the region of `cells`.
pub fn line_top(grid: &Grid, cells: Cells) -> Option<(Axis, usize)> {
    let (_, _, first, _) = extent(grid, cells);
    first.checked_sub(1).map(|i| (Axis::Horizontal, i))
}

/// The line along the bottom edge of the region of `cells`.
pub fn line_bottom(grid: &Grid, cells: Cells) -> Option<(Axis, usize)> {
    let (.., last) = extent(grid, cells);
    (last + 1 < grid.rows()).then_some((Axis::Horizontal, last))
}

/// Whether a window with `limits` may have the frame `after` when it has
/// `before`: each of its sizes is within the limits, or no further outside
/// them than it was (MIKSPEC-0110.R25).
pub fn limits_ok(limits: Limits, before: Rect, after: Rect) -> bool {
    let away = |size: i32, min: i32, max: i32| {
        let over = if max > 0 { (size - max).max(0) } else { 0 };
        (min - size).max(0) + over
    };
    away(after.width, limits.min.0, limits.max.0) <= away(before.width, limits.min.0, limits.max.0)
        && away(after.height, limits.min.1, limits.max.1)
            <= away(before.height, limits.min.1, limits.max.1)
}

#[cfg(test)]
mod tests {
    use super::super::grid::Kind;
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 1000,
        height: 600,
    };

    #[test]
    fn a_line_has_a_handle_only_where_two_windows_meet() {
        let grid = Grid::new(Kind::Quarters, AREA);
        // Two windows in the columns: the vertical line has one handle that
        // covers it all, and the horizontal line has none.
        let seats = [(1, 0b0101), (2, 0b1010)];
        let lines = handles(&grid, &seats, AREA);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].axis, Axis::Vertical);
        assert_eq!(lines[0].rect.height, 588);

        // A window alone, or next to empty cells, gives none.
        assert!(handles(&grid, &[(1, 0b0101)], AREA).is_empty());
        assert!(handles(&grid, &[(1, 0b0001), (2, 0b0100)], AREA).len() == 1);
    }

    #[test]
    fn a_window_that_crosses_a_line_splits_its_handle() {
        let grid = Grid::new(Kind::Quarters, AREA);
        // The window 1 holds the top row: the vertical line has a handle in
        // the bottom row only, and the horizontal line one below the window 1
        // for the windows 2 and 3.
        let seats = [(1, 0b0011), (2, 0b0100), (3, 0b1000)];
        let lines = handles(&grid, &seats, AREA);
        let vertical = lines.iter().find(|l| l.axis == Axis::Vertical).unwrap();
        assert_eq!(vertical.rect.y, 303);
        assert_eq!(vertical.rect.height, 291);

        let horizontal = lines.iter().find(|l| l.axis == Axis::Horizontal).unwrap();
        assert_eq!(horizontal.rect.width, 988);
    }

    #[test]
    fn thirds_have_a_handle_for_each_line_with_two_windows() {
        let grid = Grid::new(Kind::Thirds, AREA);
        let lines = handles(&grid, &[(1, 0b001), (2, 0b010)], AREA);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].index, 0);
    }

    #[test]
    fn the_edges_of_the_bounds_have_no_line() {
        let grid = Grid::new(Kind::Quarters, AREA);
        assert_eq!(line_left(&grid, 0b0001), None);
        assert_eq!(line_right(&grid, 0b0001), Some((Axis::Vertical, 0)));
        assert_eq!(line_top(&grid, 0b0100), Some((Axis::Horizontal, 0)));
        assert_eq!(line_bottom(&grid, 0b0100), None);
        // A column touches no line above or below.
        assert_eq!(line_top(&grid, 0b0101), None);
        assert_eq!(line_bottom(&grid, 0b0101), None);

        let thirds = Grid::new(Kind::Thirds, AREA);
        assert_eq!(line_left(&thirds, 0b010), Some((Axis::Vertical, 0)));
        assert_eq!(line_right(&thirds, 0b010), Some((Axis::Vertical, 1)));
    }

    #[test]
    fn a_window_outside_its_limits_may_only_get_nearer() {
        let limits = Limits {
            min: (300, 0),
            max: (0, 0),
        };
        let rect = |width| Rect {
            x: 0,
            y: 0,
            width,
            height: 100,
        };
        assert!(limits_ok(limits, rect(400), rect(300)));
        assert!(!limits_ok(limits, rect(400), rect(299)));
        assert!(limits_ok(limits, rect(200), rect(250)));
        assert!(!limits_ok(limits, rect(200), rect(150)));

        let capped = Limits {
            min: (0, 0),
            max: (500, 0),
        };
        assert!(limits_ok(capped, rect(400), rect(500)));
        assert!(!limits_ok(capped, rect(400), rect(501)));
        assert!(limits_ok(capped, rect(700), rect(600)));
    }
}
