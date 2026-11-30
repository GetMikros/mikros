//! The layouts of the work area of an output (MIKSPEC-0074.R34): a tree of
//! splits that divides the work area into at most four slots, with a gap
//! between slots and at the edges. This module only works out rectangles;
//! which window holds which slot is the business of the server.

use super::Rect;

/// The gap between two slots and between a slot and an edge of the work
/// area, in logical pixels.
pub const GAP: i32 = 6;

/// A work area that is this many logical pixels or fewer in a dimension has
/// no gaps in that dimension.
const NO_GAP_UP_TO: i32 = 12;

/// A layout has at most this many slots.
pub const MAX_SLOTS: usize = 4;

/// The layouts that the compositor offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// Two columns of equal width.
    Halves,
    /// Two columns of 70 and 30 percent.
    WideNarrow,
    /// Two columns of 30 and 70 percent.
    NarrowWide,
    /// Three columns of equal width.
    Thirds,
    /// A slot of half the width on the left, two stacked on the right.
    BigLeft,
    /// Two stacked slots on the left, one of half the width on the right.
    BigRight,
    /// Four quarters.
    Quarters,
}

impl Preset {
    pub const ALL: [Preset; 7] = [
        Preset::Halves,
        Preset::WideNarrow,
        Preset::NarrowWide,
        Preset::Thirds,
        Preset::BigLeft,
        Preset::BigRight,
        Preset::Quarters,
    ];
}

/// The direction of a split: the parts of a vertical one are side by side
/// and those of a horizontal one one above the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Vertical,
    Horizontal,
}

/// A part of a layout: a slot or a split.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Slot,
    Split {
        direction: Direction,
        /// The share of the first part in the extent of the rectangle that
        /// remains after the gap between the parts.
        ratio: f64,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// The path from the root to a node: false for the first part of a split,
/// true for the second.
pub type Path = Vec<bool>;

/// A rectangle of a slot and the path of its node, in the order of the
/// slots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub rect: Rect,
    pub path: Path,
}

/// The gap between the two parts of a split, which holds its handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    /// The place of the gap, as wide as the gap and as long as the
    /// rectangle of the split.
    pub rect: Rect,
    pub direction: Direction,
    /// The path of the split that the gap belongs to.
    pub path: Path,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub root: Node,
}

fn split(direction: Direction, ratio: f64, first: Node, second: Node) -> Node {
    Node::Split {
        direction,
        ratio,
        first: Box::new(first),
        second: Box::new(second),
    }
}

/// The gap of a dimension of `length` pixels.
fn gap_in(length: i32) -> i32 {
    if length <= NO_GAP_UP_TO { 0 } else { GAP }
}

impl Layout {
    /// The layout of `preset` for a work area of `area`. The ratio of the
    /// first split of three columns depends on the width that is left for
    /// them.
    pub fn new(preset: Preset, area: Rect) -> Layout {
        use Direction::{Horizontal as H, Vertical as V};
        let halves = |direction| split(direction, 0.5, Node::Slot, Node::Slot);
        let root = match preset {
            Preset::Halves => halves(V),
            Preset::WideNarrow => split(V, 0.7, Node::Slot, Node::Slot),
            Preset::NarrowWide => split(V, 0.3, Node::Slot, Node::Slot),
            Preset::Thirds => {
                // The first slot has the width of each of the other two:
                // f = (r - 2g) / 3 of the inner width r, and the ratio is f
                // of what remains after one gap.
                let gap = f64::from(gap_in(area.width));
                let inner = f64::from(area.width) - 2.0 * gap;
                let first = (inner - 2.0 * gap) / 3.0;
                let ratio = if inner - gap > 0.0 {
                    (first / (inner - gap)).clamp(0.0, 1.0)
                } else {
                    1.0 / 3.0
                };
                split(V, ratio, Node::Slot, halves(V))
            }
            Preset::BigLeft => split(V, 0.5, Node::Slot, halves(H)),
            Preset::BigRight => split(V, 0.5, halves(H), Node::Slot),
            Preset::Quarters => split(V, 0.5, halves(H), halves(H)),
        };
        Layout { root }
    }

    /// The number of slots.
    pub fn slots(&self) -> usize {
        fn count(node: &Node) -> usize {
            match node {
                Node::Slot => 1,
                Node::Split { first, second, .. } => count(first) + count(second),
            }
        }
        count(&self.root)
    }

    /// The rectangles of the slots, in order, for a work area of `area`:
    /// the area inset by the gap at its edges, divided by the splits.
    pub fn rects(&self, area: Rect) -> Vec<Placed> {
        let (gx, gy) = (gap_in(area.width), gap_in(area.height));
        let root = Rect {
            x: area.x + gx,
            y: area.y + gy,
            width: area.width - 2 * gx,
            height: area.height - 2 * gy,
        };
        let mut out = Vec::new();
        let bounds = (f64::from(root.x), f64::from(root.y));
        let size = (f64::from(root.width), f64::from(root.height));
        walk(
            &self.root,
            (bounds, size),
            (f64::from(gx), f64::from(gy)),
            &mut Vec::new(),
            &mut |node, extent, path| match node {
                Node::Slot => out.push(Placed {
                    rect: round(extent),
                    path: path.to_vec(),
                }),
                Node::Split { .. } => {}
            },
        );
        out
    }

    /// The gaps between the parts of the splits, for a work area of `area`.
    pub fn gaps(&self, area: Rect) -> Vec<Gap> {
        let (gx, gy) = (gap_in(area.width), gap_in(area.height));
        let (x, y) = (f64::from(area.x + gx), f64::from(area.y + gy));
        let size = (
            f64::from(area.width - 2 * gx),
            f64::from(area.height - 2 * gy),
        );
        let mut out = Vec::new();

        walk(
            &self.root,
            ((x, y), size),
            (f64::from(gx), f64::from(gy)),
            &mut Vec::new(),
            &mut |node, ((x, y), (w, h)), path| {
                let Node::Split {
                    direction, ratio, ..
                } = node
                else {
                    return;
                };
                let (rect, g) = match direction {
                    Direction::Vertical => {
                        let g = f64::from(gx);
                        let first = (w - g) * ratio;
                        (((x + first, y), (g, h)), gx)
                    }
                    Direction::Horizontal => {
                        let g = f64::from(gy);
                        let first = (h - g) * ratio;
                        (((x, y + first), (w, g)), gy)
                    }
                };
                if g > 0 {
                    out.push(Gap {
                        rect: round(rect),
                        direction: *direction,
                        path: path.to_vec(),
                    });
                }
            },
        );
        out
    }
}

type Extent = ((f64, f64), (f64, f64));

/// The rectangle of a logical position and size, with each edge at the
/// pixel nearest to it (MIKSPEC-0074.R34).
fn round(((x, y), (w, h)): Extent) -> Rect {
    let (left, top) = (x.round(), y.round());
    let (right, bottom) = ((x + w).round(), (y + h).round());
    Rect {
        x: left as i32,
        y: top as i32,
        width: (right - left) as i32,
        height: (bottom - top) as i32,
    }
}

/// Calls `visit` for every node below `node`, which has `extent`, with its
/// extent and its path, the node before its parts. The gaps are those of
/// the two dimensions.
fn walk(
    node: &Node,
    extent: Extent,
    (gx, gy): (f64, f64),
    path: &mut Path,
    visit: &mut dyn FnMut(&Node, Extent, &[bool]),
) {
    visit(node, extent, path);
    let Node::Split {
        direction,
        ratio,
        first,
        second,
    } = node
    else {
        return;
    };
    let ((x, y), (w, h)) = extent;
    let (one, two) = match direction {
        Direction::Vertical => {
            let part = (w - gx) * ratio;
            (
                ((x, y), (part, h)),
                ((x + part + gx, y), (w - gx - part, h)),
            )
        }
        Direction::Horizontal => {
            let part = (h - gy) * ratio;
            (
                ((x, y), (w, part)),
                ((x, y + part + gy), (w, h - gy - part)),
            )
        }
    };
    for (child, extent, side) in [(first, one, false), (second, two, true)] {
        path.push(side);
        walk(child, extent, (gx, gy), path, visit);
        path.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: 0,
        y: 0,
        width: 1280,
        height: 752,
    };

    fn rects(preset: Preset, area: Rect) -> Vec<Rect> {
        let layout = Layout::new(preset, area);
        layout.rects(area).into_iter().map(|p| p.rect).collect()
    }

    fn at(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn two_columns_leave_a_gap_at_the_edges_and_between() {
        // 1280 - 2 * 6 = 1268, less a gap of 6: 1262 shared by two.
        assert_eq!(
            rects(Preset::Halves, AREA),
            [at(6, 6, 631, 740), at(643, 6, 631, 740)]
        );
    }

    #[test]
    fn two_columns_of_seventy_and_thirty_percent() {
        let wide = rects(Preset::WideNarrow, AREA);
        // 0.7 * 1262 = 883.4, so the second edge is at 6 + 883.4 = 889.4.
        assert_eq!(wide, [at(6, 6, 883, 740), at(895, 6, 379, 740)]);
        let narrow = rects(Preset::NarrowWide, AREA);
        assert_eq!(narrow[0].width + narrow[1].width + GAP, 1268);
        assert!(narrow[0].width < narrow[1].width);
    }

    #[test]
    fn three_columns_are_of_equal_width() {
        let columns = rects(Preset::Thirds, AREA);
        assert_eq!(columns.len(), 3);
        // (1268 - 2 * 6) / 3 = 418.67 each.
        for pair in columns.windows(2) {
            assert_eq!(pair[1].x - (pair[0].x + pair[0].width), GAP);
        }
        for c in &columns {
            assert!((c.width - 419).abs() <= 1, "{c:?}");
            assert_eq!((c.y, c.height), (6, 740));
        }
    }

    #[test]
    fn a_big_slot_and_two_stacked_ones() {
        let right = rects(Preset::BigLeft, AREA);
        assert_eq!(right[0], at(6, 6, 631, 740));
        assert_eq!(right[1], at(643, 6, 631, 367));
        assert_eq!(right[2], at(643, 379, 631, 367));
        let left = rects(Preset::BigRight, AREA);
        assert_eq!(left[0], at(6, 6, 631, 367));
        assert_eq!(left[1], at(6, 379, 631, 367));
        assert_eq!(left[2], at(643, 6, 631, 740));
    }

    #[test]
    fn four_quarters_in_the_order_upper_left_lower_left_upper_right() {
        let q = rects(Preset::Quarters, AREA);
        assert_eq!(q.len(), 4);
        assert_eq!(q[0], at(6, 6, 631, 367));
        assert_eq!(q[1], at(6, 379, 631, 367));
        assert_eq!(q[2], at(643, 6, 631, 367));
        assert_eq!(q[3], at(643, 379, 631, 367));
        assert_eq!(Layout::new(Preset::Quarters, AREA).slots(), 4);
    }

    #[test]
    fn every_preset_has_at_most_four_slots_inside_the_work_area() {
        for preset in Preset::ALL {
            let layout = Layout::new(preset, AREA);
            assert!(layout.slots() <= MAX_SLOTS, "{preset:?}");
            for r in layout.rects(AREA) {
                assert!(r.rect.x >= 6 && r.rect.y >= 6, "{preset:?} {r:?}");
                assert!(r.rect.x + r.rect.width <= 1274, "{preset:?} {r:?}");
                assert!(r.rect.y + r.rect.height <= 746, "{preset:?} {r:?}");
            }
        }
    }

    #[test]
    fn a_work_area_of_twelve_pixels_has_no_gap_in_that_dimension() {
        let thin = at(0, 0, 12, 400);
        assert_eq!(
            rects(Preset::Halves, thin),
            [at(0, 6, 6, 388), at(6, 6, 6, 388)]
        );
        let flat = at(0, 0, 400, 12);
        assert_eq!(
            rects(Preset::Quarters, flat)
                .iter()
                .map(|r| (r.y, r.height))
                .collect::<Vec<_>>(),
            [(0, 6), (6, 6), (0, 6), (6, 6)]
        );
        assert!(Layout::new(Preset::Halves, thin).gaps(thin).is_empty());
    }

    #[test]
    fn a_work_area_that_does_not_start_at_the_origin_is_offset() {
        let area = at(0, 36, 1280, 700);
        assert_eq!(rects(Preset::Halves, area)[0], at(6, 42, 631, 688));
    }

    #[test]
    fn the_gaps_lie_between_the_slots_with_the_path_of_their_split() {
        let layout = Layout::new(Preset::BigLeft, AREA);
        let gaps = layout.gaps(AREA);
        assert_eq!(gaps.len(), 2);
        assert_eq!(gaps[0].rect, at(637, 6, 6, 740));
        assert_eq!(gaps[0].direction, Direction::Vertical);
        assert!(gaps[0].path.is_empty());
        assert_eq!(gaps[1].rect, at(643, 373, 631, 6));
        assert_eq!(gaps[1].direction, Direction::Horizontal);
        assert_eq!(gaps[1].path, [true]);
    }

    #[test]
    fn the_slots_keep_the_paths_of_their_nodes() {
        let paths: Vec<_> = Layout::new(Preset::BigLeft, AREA)
            .rects(AREA)
            .into_iter()
            .map(|p| p.path)
            .collect();
        assert_eq!(paths, [vec![false], vec![true, false], vec![true, true]]);
    }
}
