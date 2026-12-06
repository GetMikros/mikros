//! The layouts of the work area of an output (MIKSPEC-0110.R24): a tree of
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
    /// Two rows of equal height.
    Rows,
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
    pub const ALL: [Preset; 8] = [
        Preset::Halves,
        Preset::Rows,
        Preset::WideNarrow,
        Preset::NarrowWide,
        Preset::Thirds,
        Preset::BigLeft,
        Preset::BigRight,
        Preset::Quarters,
    ];
}

/// Where a slot lies in a layout, in the terms of MIKSPEC-0110.R24: the left
/// or right half, which is the first or the second part of a vertical split
/// at the root when that part is a slot, the top or bottom half, which is
/// the first or the second part of a horizontal split at the root when that
/// part is a slot, or a quarter, which touches a corner of the rectangle
/// that the root divides and spans neither its width nor its height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Left,
    Right,
    Top,
    Bottom,
    UpperLeft,
    LowerLeft,
    UpperRight,
    LowerRight,
}

impl Place {
    /// The preset that a window snapped to this place gets a new layout of,
    /// and the number of its slot there (MIKSPEC-0110.R7).
    pub fn slot(self) -> (Preset, usize) {
        match self {
            Place::Left => (Preset::Halves, 0),
            Place::Right => (Preset::Halves, 1),
            Place::Top => (Preset::Rows, 0),
            Place::Bottom => (Preset::Rows, 1),
            Place::UpperLeft => (Preset::Quarters, 0),
            Place::LowerLeft => (Preset::Quarters, 1),
            Place::UpperRight => (Preset::Quarters, 2),
            Place::LowerRight => (Preset::Quarters, 3),
        }
    }

    /// The half on the side of this place: a half is its own half.
    pub fn half(self) -> Place {
        match self {
            Place::Left | Place::UpperLeft | Place::LowerLeft => Place::Left,
            Place::Right | Place::UpperRight | Place::LowerRight => Place::Right,
            Place::Top | Place::Bottom => self,
        }
    }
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
            Preset::Rows => halves(H),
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

    /// The bounds of a group of default bounds for a work area of `area`:
    /// the area inset by the gap at its edges (MIKSPEC-0110.R24).
    pub fn bounds(area: Rect) -> Rect {
        let (gx, gy) = (gap_in(area.width), gap_in(area.height));
        Rect {
            x: area.x + gx,
            y: area.y + gy,
            width: area.width - 2 * gx,
            height: area.height - 2 * gy,
        }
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

    /// Where the slot number `index` lies for a work area of `area`.
    pub fn place_of(&self, index: usize, area: Rect) -> Option<Place> {
        let placed = self.rects(area);
        let rect = placed.get(index)?.rect;
        if let Node::Split {
            direction,
            first,
            second,
            ..
        } = &self.root
        {
            let path = &placed[index].path;
            if path.len() == 1 && matches!(**if path[0] { second } else { first }, Node::Slot) {
                return Some(match (direction, path[0]) {
                    (Direction::Vertical, false) => Place::Left,
                    (Direction::Vertical, true) => Place::Right,
                    (Direction::Horizontal, false) => Place::Top,
                    (Direction::Horizontal, true) => Place::Bottom,
                });
            }
        }

        // The rectangle that the root divides.
        let (gx, gy) = (gap_in(area.width), gap_in(area.height));
        let (left, top) = (area.x + gx, area.y + gy);
        let (right, bottom) = (area.x + area.width - gx, area.y + area.height - gy);
        let (edge_x, edge_y) = (rect.x == left, rect.y == top);
        let (far_x, far_y) = (rect.x + rect.width == right, rect.y + rect.height == bottom);

        let spans_width = edge_x && far_x;
        let spans_height = edge_y && far_y;
        if spans_width || spans_height {
            return None;
        }
        match (edge_x, far_x, edge_y, far_y) {
            (true, _, true, _) => Some(Place::UpperLeft),
            (true, _, _, true) => Some(Place::LowerLeft),
            (_, true, true, _) => Some(Place::UpperRight),
            (_, true, _, true) => Some(Place::LowerRight),
            _ => None,
        }
    }

    /// Divides the slot number `index` in two at the ratio 1/2, side by side
    /// or one above the other, which makes the slots `index` and `index + 1`
    /// of it (MIKSPEC-0110.R25). It says whether a slot was divided.
    pub fn split_slot(&mut self, index: usize, direction: Direction) -> bool {
        fn find(node: &mut Node, index: &mut usize, direction: Direction) -> bool {
            match node {
                Node::Slot if *index == 0 => {
                    *node = split(direction, 0.5, Node::Slot, Node::Slot);
                    true
                }
                Node::Slot => {
                    *index -= 1;
                    false
                }
                Node::Split { first, second, .. } => {
                    find(first, index, direction) || find(second, index, direction)
                }
            }
        }
        let mut left = index;
        self.slots() < MAX_SLOTS && find(&mut self.root, &mut left, direction)
    }

    /// The path from the root to the slot number `index`.
    fn slot_path(&self, index: usize) -> Option<Path> {
        fn find(node: &Node, index: &mut usize, path: &mut Path) -> Option<Path> {
            match node {
                Node::Slot if *index == 0 => Some(path.clone()),
                Node::Slot => {
                    *index -= 1;
                    None
                }
                Node::Split { first, second, .. } => {
                    path.push(false);
                    let found = find(first, index, path);
                    path.pop();
                    if found.is_some() {
                        return found;
                    }

                    path.push(true);
                    let found = find(second, index, path);
                    path.pop();
                    found
                }
            }
        }
        let mut left = index;
        find(&self.root, &mut left, &mut Vec::new())
    }

    /// The number of the slot that is the other part of the split that the
    /// slot number `index` is a part of, when that part is a slot too and
    /// the split is not the root.
    pub fn sibling_of(&self, index: usize) -> Option<usize> {
        let path = self.slot_path(index)?;
        let (last, parent) = path.split_last()?;
        if parent.is_empty() {
            return None;
        }
        let Some(Node::Split { first, second, .. }) = self.node_at(parent) else {
            return None;
        };
        let other = if *last { first } else { second };
        match **other {
            Node::Slot => Some(if *last { index - 1 } else { index + 1 }),
            Node::Split { .. } => None,
        }
    }

    /// Merges the slot number `index` and the slot that is the other part
    /// of its split (`sibling_of`) into one slot, which becomes the slot of
    /// the lower number of the two, and says that number.
    pub fn collapse(&mut self, index: usize) -> Option<usize> {
        let other = self.sibling_of(index)?;
        let mut path = self.slot_path(index)?;
        path.pop();
        *self.node_at_mut(&path)? = Node::Slot;
        Some(index.min(other))
    }

    /// The extent of the node at `path`, in logical pixels, and the gap
    /// of the two dimensions, for a work area of `area`.
    fn extent_at(&self, path: &[bool], area: Rect) -> Option<Extent> {
        let (gx, gy) = (gap_in(area.width), gap_in(area.height));
        let start = (f64::from(area.x + gx), f64::from(area.y + gy));
        let size = (
            f64::from(area.width - 2 * gx),
            f64::from(area.height - 2 * gy),
        );
        let mut found = None;

        walk(
            &self.root,
            (start, size),
            (f64::from(gx), f64::from(gy)),
            &mut Vec::new(),
            &mut |_, extent, at| {
                if at == path {
                    found = Some(extent);
                }
            },
        );
        found
    }

    /// Moves the gap of the split at `path` so that the middle of it is at
    /// `to`, along the axis of the split, as far as every window keeps the
    /// minimum size that `min` gives for the slot at a path
    /// (MIKSPEC-0110.R25). It says whether the ratio changed.
    pub fn drag_split(
        &mut self,
        path: &[bool],
        to: f64,
        area: Rect,
        min: &dyn Fn(&[bool]) -> (i32, i32),
    ) -> bool {
        let Some(((x, y), (w, h))) = self.extent_at(path, area) else {
            return false;
        };

        let (gx, gy) = (
            f64::from(gap_in(area.width)),
            f64::from(gap_in(area.height)),
        );
        let Some(Node::Split {
            direction,
            first,
            second,
            ..
        }) = self.node_at(path)
        else {
            return false;
        };

        let (start, length, gap) = match direction {
            Direction::Vertical => (x, w, gx),
            Direction::Horizontal => (y, h, gy),
        };
        let total = length - gap;
        let (mut first_path, mut second_path) = (path.to_vec(), path.to_vec());
        first_path.push(false);
        second_path.push(true);

        let low = min_extent(first, *direction, &mut first_path, gx, gy, min);
        let high = total - min_extent(second, *direction, &mut second_path, gx, gy, min);
        if total <= 0.0 || low > high {
            return false;
        }

        let size = (to - gap / 2.0 - start).clamp(low, high);
        let ratio = size / total;
        let Some(Node::Split { ratio: r, .. }) = self.node_at_mut(path) else {
            return false;
        };
        let changed = (*r - ratio).abs() > f64::EPSILON;
        *r = ratio;
        changed
    }

    /// The path of the innermost split of direction `direction` that has
    /// the slot at `slot` in one of its parts.
    pub fn innermost_split(&self, slot: &[bool], direction: Direction) -> Option<Path> {
        (0..slot.len())
            .rev()
            .find_map(|k| match self.node_at(&slot[..k]) {
                Some(Node::Split { direction: d, .. }) if *d == direction => {
                    Some(slot[..k].to_vec())
                }
                _ => None,
            })
    }

    fn node_at(&self, path: &[bool]) -> Option<&Node> {
        let mut node = &self.root;
        for &side in path {
            match node {
                Node::Split { first, second, .. } => node = if side { second } else { first },
                Node::Slot => return None,
            }
        }
        Some(node)
    }

    fn node_at_mut(&mut self, path: &[bool]) -> Option<&mut Node> {
        let mut node = &mut self.root;
        for &side in path {
            match node {
                Node::Split { first, second, .. } => node = if side { second } else { first },
                Node::Slot => return None,
            }
        }
        Some(node)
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

/// The least extent along `direction` that the part `node`, at `path`,
/// needs for every window in it to keep its minimum size.
fn min_extent(
    node: &Node,
    direction: Direction,
    path: &mut Path,
    gx: f64,
    gy: f64,
    min: &dyn Fn(&[bool]) -> (i32, i32),
) -> f64 {
    match node {
        Node::Slot => {
            let (w, h) = min(path);
            f64::from(match direction {
                Direction::Vertical => w,
                Direction::Horizontal => h,
            })
        }

        Node::Split {
            direction: own,
            first,
            second,
            ..
        } => {
            path.push(false);
            let a = min_extent(first, direction, path, gx, gy, min);
            path.pop();
            path.push(true);
            let b = min_extent(second, direction, path, gx, gy, min);
            path.pop();

            if *own == direction {
                let gap = if direction == Direction::Vertical {
                    gx
                } else {
                    gy
                };
                a + gap + b
            } else {
                a.max(b)
            }
        }
    }
}

/// The rectangle of a logical position and size, with each edge at the
/// pixel nearest to it (MIKSPEC-0110.R24).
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
