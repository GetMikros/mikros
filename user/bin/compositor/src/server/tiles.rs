//! The slots of tile groups (MIKSPEC-0074.R65, MIKSPEC-0074.R63): which window
//! holds which slot of which layout, and the snapping of a window to a slot
//! by the shortcuts of Super and an arrow and by a drag to an edge or a
//! corner of the output.

use super::layout::{Layout, Place};
use super::windows::Placement;
use super::{Rect, Server, SurfaceId};
use std::cell::{Cell, RefCell};

/// The depth of the zones along the edges of an output in which a moved
/// window has a snap target, in logical pixels (MIKSPEC-0110.R10).
const ZONE: i32 = 8;

/// A slot of a group: the number of the group and of the slot in the order
/// of the layout's slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub group: u32,
    pub index: usize,
}

/// A layout and the windows in its slots.
#[derive(Debug)]
struct Group {
    id: u32,
    layout: Layout,
    slots: Vec<Option<SurfaceId>>,
}

/// The tile groups of an output.
#[derive(Debug, Default)]
pub(super) struct Tiles {
    groups: RefCell<Vec<Group>>,
    next: Cell<u32>,
    /// What the fill over a gap is doing.
    pub(super) hover: RefCell<super::handles::Hover>,
}

impl Tiles {
    /// A new group of `layout`, whose slots are all empty.
    pub(super) fn create(&self, layout: Layout) -> u32 {
        let id = self.next.get() + 1;
        self.next.set(id);
        let slots = vec![None; layout.slots()];

        self.groups.borrow_mut().push(Group { id, layout, slots });
        id
    }

    /// The number of groups that exist.
    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.groups.borrow().len()
    }

    pub(super) fn put(&self, slot: Slot, surface: SurfaceId) {
        let mut groups = self.groups.borrow_mut();
        if let Some(entry) = groups
            .iter_mut()
            .find(|g| g.id == slot.group)
            .and_then(|g| g.slots.get_mut(slot.index))
        {
            *entry = Some(surface);
        }
    }

    /// Empties `slot`; a group without a window ends (MIKSPEC-0074.R63).
    pub(super) fn vacate(&self, slot: Slot) {
        let mut groups = self.groups.borrow_mut();
        if let Some(group) = groups.iter_mut().find(|g| g.id == slot.group)
            && let Some(entry) = group.slots.get_mut(slot.index)
        {
            *entry = None;
        }
        groups.retain(|g| g.slots.iter().any(Option::is_some));
    }

    /// The gaps of every group, with the number of the group.
    pub(super) fn gaps(&self, area: Rect) -> Vec<(u32, super::layout::Gap)> {
        let groups = self.groups.borrow();
        let mut out = Vec::new();
        for group in groups.iter() {
            out.extend(group.layout.gaps(area).into_iter().map(|g| (group.id, g)));
        }
        out
    }

    /// The gaps of every group that have a handle: those whose two parts
    /// both hold a window in some slot, with the number of the group. A gap
    /// that lies next to nothing but empty slots has none
    /// (MIKSPEC-0074.R63).
    pub(super) fn handle_gaps(&self, area: Rect) -> Vec<(u32, super::layout::Gap)> {
        let groups = self.groups.borrow();
        let mut out = Vec::new();
        for group in groups.iter() {
            let placed = group.layout.rects(area);
            let holds = |part: &[bool]| {
                placed.iter().enumerate().any(|(i, p)| {
                    p.path.starts_with(part) && group.slots.get(i).copied().flatten().is_some()
                })
            };

            for gap in group.layout.gaps(area) {
                let (mut first, mut second) = (gap.path.clone(), gap.path.clone());
                first.push(false);
                second.push(true);
                if holds(&first) && holds(&second) {
                    out.push((group.id, gap));
                }
            }
        }
        out
    }

    /// Drags the gap of the split at `path` of the group `group` to `to`,
    /// as far as every window keeps the minimum size that `min` gives for it
    /// (MIKSPEC-0074.R63). It says whether the layout changed.
    pub(super) fn drag(
        &self,
        group: u32,
        path: &[bool],
        to: f64,
        area: Rect,
        min: &dyn Fn(SurfaceId) -> (i32, i32),
    ) -> bool {
        let mut groups = self.groups.borrow_mut();
        let Some(group) = groups.iter_mut().find(|g| g.id == group) else {
            return false;
        };
        let placed = group.layout.rects(area);
        let of_slot = |at: &[bool]| {
            let index = placed.iter().position(|p| p.path == at);
            let window = index.and_then(|i| group.slots.get(i).copied().flatten());
            window.map_or((0, 0), min)
        };

        let mut layout = group.layout.clone();
        let changed = layout.drag_split(path, to, area, &of_slot);
        group.layout = layout;
        changed
    }

    /// Moves the gap of the innermost split of direction `direction` around
    /// the slot `slot` by `delta` pixels, as far as every window keeps the
    /// minimum size that `min` gives (MIKSPEC-0074.R63). It returns the group
    /// when the layout changed.
    pub(super) fn nudge(
        &self,
        slot: Slot,
        direction: super::layout::Direction,
        delta: i32,
        area: Rect,
        min: &dyn Fn(SurfaceId) -> (i32, i32),
    ) -> Option<(u32, Vec<bool>)> {
        let (path, to) = {
            let groups = self.groups.borrow();

            let group = groups.iter().find(|g| g.id == slot.group)?;
            let placed = group.layout.rects(area);
            let at = placed.get(slot.index)?.path.clone();
            let split = group.layout.innermost_split(&at, direction)?;
            let gap = group
                .layout
                .gaps(area)
                .into_iter()
                .find(|g| g.path == split)?;
            let middle = match direction {
                super::layout::Direction::Vertical => gap.rect.x + gap.rect.width / 2,
                super::layout::Direction::Horizontal => gap.rect.y + gap.rect.height / 2,
            };
            (split, f64::from(middle + delta))
        };

        self.drag(slot.group, &path, to, area, min)
            .then_some((slot.group, path))
    }

    /// The window in `slot`, if there is one.
    pub(super) fn occupant(&self, slot: Slot) -> Option<SurfaceId> {
        let groups = self.groups.borrow();
        let group = groups.iter().find(|g| g.id == slot.group)?;
        (*group.slots.get(slot.index)?)?.into()
    }

    /// The slots of every group, with their rectangles for a work area of
    /// `area`, those of the group most recently made last.
    pub(super) fn all(&self, area: Rect) -> Vec<(Slot, Rect)> {
        let groups = self.groups.borrow();
        let mut out = Vec::new();
        for group in groups.iter() {
            for (index, placed) in group.layout.rects(area).into_iter().enumerate() {
                out.push((
                    Slot {
                        group: group.id,
                        index,
                    },
                    placed.rect,
                ));
            }
        }
        out
    }

    /// How many slots the group `group` has.
    pub(super) fn slot_count(&self, group: u32) -> usize {
        let groups = self.groups.borrow();
        groups
            .iter()
            .find(|g| g.id == group)
            .map_or(0, |g| g.slots.len())
    }

    /// Divides the slot `slot` in two (`Layout::split_slot`), which makes the
    /// slots `index` and `index + 1`, and moves the windows of the later
    /// slots on by one. It returns the windows with their new slots.
    pub(super) fn split(
        &self,
        slot: Slot,
        direction: super::layout::Direction,
    ) -> Option<Vec<(SurfaceId, Slot)>> {
        let mut groups = self.groups.borrow_mut();
        let group = groups.iter_mut().find(|g| g.id == slot.group)?;
        if !group.layout.split_slot(slot.index, direction) {
            return None;
        }
        group.slots.insert(slot.index + 1, None);

        Some(
            group
                .slots
                .iter()
                .enumerate()
                .filter_map(|(index, s)| {
                    Some((
                        (*s)?,
                        Slot {
                            group: slot.group,
                            index,
                        },
                    ))
                })
                .collect(),
        )
    }

    /// What the rules for a snap see of every group, for a work area of
    /// `area` (MIKSPEC-0074.R68).
    pub(super) fn infos(&self, area: Rect) -> Vec<super::snaps::GroupInfo> {
        use super::snaps::{GroupInfo, SlotInfo};
        let groups = self.groups.borrow();
        groups
            .iter()
            .map(|g| GroupInfo {
                id: g.id,
                slots: g
                    .slots
                    .iter()
                    .enumerate()
                    .map(|(index, holder)| SlotInfo {
                        index,
                        role: g.layout.place_of(index, area),
                        holder: *holder,
                        sibling: g.layout.sibling_of(index),
                    })
                    .collect(),
            })
            .collect()
    }

    /// Merges the slot `slot` and the other part of its split into one slot
    /// (`Layout::collapse`), when that other part holds no window. The window
    /// of `slot`, if any, holds the merged slot, and the windows of the later
    /// slots move on by one. It returns the windows with their new slots.
    pub(super) fn collapse(&self, slot: Slot) -> Option<Vec<(SurfaceId, Slot)>> {
        let mut groups = self.groups.borrow_mut();
        let group = groups.iter_mut().find(|g| g.id == slot.group)?;
        let other = group.layout.sibling_of(slot.index)?;
        if group.slots.get(other)?.is_some() {
            return None;
        }
        let merged = group.layout.collapse(slot.index)?;

        let held = group.slots[slot.index];
        group.slots[merged] = held;
        group.slots.remove(merged + 1);
        Some(
            group
                .slots
                .iter()
                .enumerate()
                .filter_map(|(index, s)| {
                    Some((
                        (*s)?,
                        Slot {
                            group: slot.group,
                            index,
                        },
                    ))
                })
                .collect(),
        )
    }

    /// The windows in the slots of the group `group`.
    pub(super) fn members(&self, group: u32) -> Vec<SurfaceId> {
        let groups = self.groups.borrow();
        let found = groups.iter().find(|g| g.id == group);
        found.map_or_else(Vec::new, |g| g.slots.iter().flatten().copied().collect())
    }

    /// The slots of the group `group` for a work area of `area`: the window
    /// in each, if any, and its rectangle.
    pub(super) fn slots_of(&self, group: u32, area: Rect) -> Vec<(Option<SurfaceId>, Rect)> {
        let groups = self.groups.borrow();
        let Some(group) = groups.iter().find(|g| g.id == group) else {
            return Vec::new();
        };
        let placed = group.layout.rects(area);
        placed
            .into_iter()
            .enumerate()
            .map(|(i, p)| (group.slots.get(i).copied().flatten(), p.rect))
            .collect()
    }

    /// The rectangle of `slot` for a work area of `area`.
    fn rect(&self, slot: Slot, area: Rect) -> Option<Rect> {
        let groups = self.groups.borrow();
        let group = groups.iter().find(|g| g.id == slot.group)?;
        Some(group.layout.rects(area).get(slot.index)?.rect)
    }

    fn place(&self, slot: Slot, area: Rect) -> Option<Place> {
        let groups = self.groups.borrow();
        let group = groups.iter().find(|g| g.id == slot.group)?;
        group.layout.place_of(slot.index, area)
    }
}

/// The frame of a window in the slot `slot`: the slot itself, or, when the
/// minimum size that the client set is larger, as large as that in each
/// dimension in which it is, with the slot's upper left corner, moved toward
/// the upper left as far as it needs so that it stays in `area`
/// (MIKSPEC-0074.R65).
pub(super) fn frame_in(slot: Rect, min: (i32, i32), area: Rect) -> Rect {
    let mut frame = Rect {
        width: slot.width.max(min.0),
        height: slot.height.max(min.1),
        ..slot
    };
    let over_x = frame.x + frame.width - (area.x + area.width);
    if over_x > 0 {
        frame.x = (frame.x - over_x).max(area.x);
    }
    let over_y = frame.y + frame.height - (area.y + area.height);
    if over_y > 0 {
        frame.y = (frame.y - over_y).max(area.y);
    }
    frame
}

/// The smallest rectangle that holds all of `rects`.
pub(super) fn bounds_of(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
    let mut rects = rects.into_iter();
    let first = rects.next()?;
    let (mut left, mut top) = (first.x, first.y);
    let (mut right, mut bottom) = (first.x + first.width, first.y + first.height);

    for r in rects {
        left = left.min(r.x);
        top = top.min(r.y);
        right = right.max(r.x + r.width);
        bottom = bottom.max(r.y + r.height);
    }
    Some(Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

/// `rect`, in thousandths of `area`, as x, y, width and height.
fn thousandths(rect: Rect, area: Rect) -> [u32; 4] {
    let of = |v: i32, total: i32| (i64::from(v) * 1000 / i64::from(total.max(1))).max(0) as u32;
    [
        of(rect.x - area.x, area.width),
        of(rect.y - area.y, area.height),
        of(rect.width, area.width),
        of(rect.height, area.height),
    ]
}

/// What a window released at a place of an output snaps to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Place(Place),
    /// The top edge away from the corners.
    Top,
}

/// Where along an edge of `length` pixels a place at `at` lies: in its first
/// quarter, its last quarter or the half between them.
#[derive(PartialEq)]
enum Along {
    First,
    Middle,
    Last,
}

fn along(at: i64, length: i64) -> Along {
    if 4 * at < length {
        Along::First
    } else if 4 * at >= 3 * length {
        Along::Last
    } else {
        Along::Middle
    }
}

/// The snap target at `point` of an output of `screen` size, in the zones of
/// `ZONE` pixels along its edges: along the left and the right edge the half
/// between the first and the last quarter, along the top edge the maximization
/// in the same part, and the quarter of a corner along the first or the last
/// quarter of each of the two edges that meet there, which takes precedence;
/// the bottom edge gives no other target (MIKSPEC-0110.R10).
pub fn target_at(point: (i32, i32), screen: (i32, i32)) -> Option<Target> {
    let (x, y) = (i64::from(point.0), i64::from(point.1));
    let (width, height) = (i64::from(screen.0), i64::from(screen.1));
    if width <= 0 || height <= 0 {
        return None;
    }

    let zone = i64::from(ZONE);
    let (left, right) = (x < zone, x >= width - zone);
    let (top, bottom) = (y < zone, y >= height - zone);
    let (across, down) = (along(x, width), along(y, height));
    let (first_x, last_x) = (across == Along::First, across == Along::Last);
    let (first_y, last_y) = (down == Along::First, down == Along::Last);

    if (top && first_x) || (left && first_y) {
        return Some(Target::Place(Place::UpperLeft));
    }
    if (top && last_x) || (right && first_y) {
        return Some(Target::Place(Place::UpperRight));
    }
    if (bottom && first_x) || (left && last_y) {
        return Some(Target::Place(Place::LowerLeft));
    }
    if (bottom && last_x) || (right && last_y) {
        return Some(Target::Place(Place::LowerRight));
    }

    if left {
        Some(Target::Place(Place::Left))
    } else if right {
        Some(Target::Place(Place::Right))
    } else if top {
        Some(Target::Top)
    } else {
        None
    }
}

impl Server {
    /// Takes the window of `surface` out of its slot, so that it is no longer
    /// snapped (MIKSPEC-0074.R65).
    pub(super) fn unsnap(&self, surface: SurfaceId) {
        if let Some(slot) = self.with_window(surface, |w| w.place.untile()).flatten() {
            self.windows.tiles.vacate(slot);
        }
    }

    /// The rectangle of `slot`, in thousandths of the work area: x, y, width
    /// and height (MIKSPEC-0076.R27).
    pub(super) fn slot_in_thousandths(&self, slot: Slot) -> [u32; 4] {
        let area = self.work_area();
        let Some(rect) = self.windows.tiles.rect(slot, area) else {
            return [0; 4];
        };
        thousandths(rect, area)
    }

    /// The other windows of the tile group of the window of `surface`
    /// (MIKSPEC-0074.R63).
    pub(super) fn group_mates(&self, surface: SurfaceId) -> Vec<SurfaceId> {
        let Some(slot) = self.with_window(surface, |w| w.place.slot()).flatten() else {
            return Vec::new();
        };
        let mut members = self.windows.tiles.members(slot.group);
        members.retain(|&m| m != surface);
        members
    }

    /// Minimizes or restores the window of `surface` and every window of its
    /// tile group (MIKSPEC-0074.R63).
    pub fn set_minimized(&mut self, surface: SurfaceId, minimized: bool) {
        let mut all = self.group_mates(surface);
        all.push(surface);

        for id in all {
            if let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) {
                xdg.minimized = minimized;
            }
            // A probe ends when its window is minimized (MIKSPEC-0074.R70).
            if minimized {
                self.end_probe(id);
            }
            let mut order = self.windows.minimized.borrow_mut();
            order.retain(|&m| m != id);
            if minimized {
                order.push(id);
            }
        }
    }

    /// Restores the window that was minimized last of those that still are,
    /// with every window of its tile group, raises it and gives it the
    /// keyboard focus, and says whether there was one (MIKSPEC-0074.R68).
    pub(super) fn restore_last_minimized(&mut self) -> bool {
        let last = self
            .windows
            .minimized
            .borrow()
            .iter()
            .rev()
            .copied()
            .find(|&id| {
                self.surfaces
                    .get(&id)
                    .and_then(|s| s.xdg.as_ref())
                    .is_some_and(|x| x.minimized)
            });
        let Some(last) = last else {
            return false;
        };

        self.set_minimized(last, false);
        self.raise(last);
        self.focus_keyboard(Some(last));
        true
    }

    /// The frame that the slot `slot` gives a window that its client asked to
    /// be at least `min` large.
    pub(super) fn slot_frame(&self, slot: Slot, min: (i32, i32)) -> Option<Rect> {
        let area = self.work_area();
        let rect = self.windows.tiles.rect(slot, area)?;
        Some(frame_in(rect, min, area))
    }

    /// Where the window of `surface` lies in its layout, when it holds a
    /// slot.
    pub(super) fn place_of(&self, surface: SurfaceId) -> Option<Place> {
        let slot = self.with_window(surface, |w| w.place.slot()).flatten()?;
        self.windows.tiles.place(slot, self.work_area())
    }

    /// Snaps the window of `surface` to `place`, a slot of a new layout of
    /// two columns or of four quarters, which keeps the frame it had to
    /// restore (MIKSPEC-0074.R65, MIKSPEC-0074.R68). It leaves the group it
    /// was in.
    pub fn snap_window(&mut self, surface: SurfaceId, place: Place) {
        self.snap_to_layout(surface, place);
    }

    /// Snaps the window of `surface` to `place` of a layout of a preset,
    /// which forms a new group.
    pub(super) fn snap_to_layout(&mut self, surface: SurfaceId, place: Place) {
        let (preset, index) = place.slot();
        let area = self.work_area();
        let layout = Layout::new(preset, area);

        let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) else {
            return;
        };
        let min = xdg.min_size;
        let Some(rect) = layout.rects(area).get(index).map(|p| p.rect) else {
            return;
        };

        if rect.width < 1 || rect.height < 1 {
            return;
        }
        let was_maximized = xdg.maximized || xdg.fullscreen;

        // What it had before it was maximized or snapped is what it goes
        // back to. It is read while the window is still maximized: the window
        // layer gives a window that is no longer maximized its old place and
        // forgets the frame whenever it looks.
        // A window that appeared maximized or fullscreen has none, which it
        // keeps in its slot (MIKSPEC-0074.R70).
        let kept = self.with_window(surface, |w| {
            if was_maximized || w.place.slot().is_some() {
                w.place.free()
            } else {
                Some(w.frame)
            }
        });
        let Some(kept) = kept else {
            return;
        };
        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.maximized = false;
            xdg.fullscreen = false;
            xdg.fullscreen_from_maximized = false;
        }
        self.forget_restore_probe(surface);

        self.unsnap(surface);
        let group = self.windows.tiles.create(layout);
        let slot = Slot { group, index };
        self.windows.tiles.put(slot, surface);
        self.with_window(surface, |w| w.place = Placement::Tiled { slot, free: kept });

        let frame = self
            .slot_frame(slot, min)
            .unwrap_or_else(|| frame_in(rect, min, area));
        self.set_frame(surface, frame);
        // A configure that drops the maximized state goes out at once
        // (MIKSPEC-0074.R30).
        if was_maximized {
            self.configure_now(surface, Some((frame.width, frame.height)));
        } else {
            self.ask_size(surface, (frame.width, frame.height));
        }
    }

    /// Gives the windows that hold slots their frames again, as for a
    /// maximized window, when the work area changed.
    pub(super) fn sync_slots(&mut self) {
        let snapped: Vec<(SurfaceId, Slot)> = self
            .windows()
            .into_iter()
            .filter_map(|w| Some((w.surface, w.place.slot()?)))
            .collect();

        for (surface, slot) in snapped {
            let covering = self
                .surfaces
                .get(&surface)
                .and_then(|s| s.xdg.as_ref())
                .is_some_and(|x| x.maximized || x.fullscreen);
            if covering {
                continue;
            }
            let min = self
                .surfaces
                .get(&surface)
                .and_then(|s| s.xdg.as_ref())
                .map_or((0, 0), |x| x.min_size);

            if let Some(frame) = self.slot_frame(slot, min) {
                self.set_frame(surface, frame);
                self.configure_now(surface, Some((frame.width, frame.height)));
            }
        }
    }

    /// The half or the quarter that the window of `surface` is in, when it
    /// is in a slot and not maximized or fullscreen; for the shortcuts of
    /// Super and an arrow any other window is in none (MIKSPEC-0074.R68).
    fn role_for_keys(&self, surface: SurfaceId) -> Option<Place> {
        let state = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref())?;
        if state.maximized || state.fullscreen {
            return None;
        }
        self.place_of(surface)
    }

    /// The effect of Super and Up on the window of `surface`: nothing in the
    /// top half or an upper quarter, the upper quarter for a window in a
    /// half on a side, the half for one in a lower quarter, and the top
    /// half for any other window (MIKSPEC-0074.R68).
    pub(super) fn super_up(&mut self, surface: SurfaceId) {
        let target = match self.role_for_keys(surface) {
            Some(Place::Top | Place::UpperLeft | Place::UpperRight) => return,
            Some(Place::Left) => Place::UpperLeft,
            Some(Place::Right) => Place::UpperRight,
            Some(p @ (Place::LowerLeft | Place::LowerRight)) => p.half(),
            _ => Place::Top,
        };
        self.place_window(surface, target);
    }

    /// The effect of Super and Down: nothing in the bottom half or a lower
    /// quarter, the lower quarter for a window in a half on a side, the half
    /// for one in an upper quarter, and the bottom half for any other window
    /// (MIKSPEC-0074.R68).
    pub(super) fn super_down(&mut self, surface: SurfaceId) {
        let target = match self.role_for_keys(surface) {
            Some(Place::Bottom | Place::LowerLeft | Place::LowerRight) => return,
            Some(Place::Left) => Place::LowerLeft,
            Some(Place::Right) => Place::LowerRight,
            Some(p @ (Place::UpperLeft | Place::UpperRight)) => p.half(),
            _ => Place::Bottom,
        };
        self.place_window(surface, target);
    }

    /// The effect of Super and Left or Right: the window snaps to that half
    /// (MIKSPEC-0074.R68).
    pub(super) fn super_side(&mut self, surface: SurfaceId, place: Place) {
        self.place_window(surface, place);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const SCREEN: (i32, i32) = (1280, 800);

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn the_middle_half_of_an_edge_is_the_half_or_the_maximization() {
        let place = |p| Some(Target::Place(p));
        // The zone is 8 pixels deep along the left and the right edge.
        assert_eq!(target_at((0, 400), SCREEN), place(Place::Left));
        assert_eq!(target_at((7, 400), SCREEN), place(Place::Left));
        assert_eq!(target_at((8, 400), SCREEN), None);
        assert_eq!(target_at((1279, 400), SCREEN), place(Place::Right));
        assert_eq!(target_at((1272, 400), SCREEN), place(Place::Right));
        assert_eq!(target_at((1271, 400), SCREEN), None);
        // Along the top edge the middle half, from 320 to 959, maximizes.
        assert_eq!(target_at((640, 0), SCREEN), Some(Target::Top));
        assert_eq!(target_at((320, 7), SCREEN), Some(Target::Top));
        assert_eq!(target_at((959, 7), SCREEN), Some(Target::Top));
        assert_eq!(target_at((640, 8), SCREEN), None);
        // The bottom edge gives no target away from the corners.
        assert_eq!(target_at((640, 799), SCREEN), None);
        assert_eq!(target_at((320, 799), SCREEN), None);
        assert_eq!(target_at((959, 799), SCREEN), None);
    }

    #[test]
    fn the_first_and_the_last_quarter_of_an_edge_are_the_quarter_of_its_corner() {
        let place = |p| Some(Target::Place(p));
        // Along the left edge the quarters end at 200 and 600.
        assert_eq!(target_at((3, 0), SCREEN), place(Place::UpperLeft));
        assert_eq!(target_at((3, 199), SCREEN), place(Place::UpperLeft));
        assert_eq!(target_at((3, 200), SCREEN), place(Place::Left));
        assert_eq!(target_at((3, 599), SCREEN), place(Place::Left));
        assert_eq!(target_at((3, 600), SCREEN), place(Place::LowerLeft));
        assert_eq!(target_at((3, 799), SCREEN), place(Place::LowerLeft));

        // The right edge, the same.
        assert_eq!(target_at((1276, 199), SCREEN), place(Place::UpperRight));
        assert_eq!(target_at((1276, 200), SCREEN), place(Place::Right));
        assert_eq!(target_at((1276, 599), SCREEN), place(Place::Right));
        assert_eq!(target_at((1276, 600), SCREEN), place(Place::LowerRight));

        // Along the top edge they end at 320 and 960, and the corner's
        // quarter takes precedence over the maximization there.
        assert_eq!(target_at((0, 3), SCREEN), place(Place::UpperLeft));
        assert_eq!(target_at((319, 3), SCREEN), place(Place::UpperLeft));
        assert_eq!(target_at((320, 3), SCREEN), Some(Target::Top));
        assert_eq!(target_at((960, 3), SCREEN), place(Place::UpperRight));
        assert_eq!(target_at((1279, 3), SCREEN), place(Place::UpperRight));

        // Along the bottom edge only the quarters at the corners are targets.
        assert_eq!(target_at((0, 799), SCREEN), place(Place::LowerLeft));
        assert_eq!(target_at((319, 799), SCREEN), place(Place::LowerLeft));
        assert_eq!(target_at((960, 799), SCREEN), place(Place::LowerRight));
        assert_eq!(target_at((1279, 799), SCREEN), place(Place::LowerRight));
        assert_eq!(target_at((319, 792), SCREEN), place(Place::LowerLeft));
        assert_eq!(target_at((319, 791), SCREEN), None);
    }

    #[test]
    fn a_place_inside_the_output_is_no_target() {
        // The squares at the corners that the earlier rules had are gone: only
        // the 8 pixels along the edges count.
        assert_eq!(target_at((20, 20), SCREEN), None);
        assert_eq!(target_at((31, 31), SCREEN), None);
        assert_eq!(target_at((20, 790), SCREEN), None);
        assert_eq!(target_at((640, 400), SCREEN), None);
        assert_eq!(target_at((0, 0), (0, 0)), None);
    }

    #[test]
    fn the_quarters_of_an_edge_follow_its_length_also_where_it_does_not_divide() {
        let place = |p| Some(Target::Place(p));
        // 1001 wide: the first quarter is below 250.25 and the last starts at
        // 750.75.
        let screen = (1001, 801);
        assert_eq!(target_at((250, 3), screen), place(Place::UpperLeft));
        assert_eq!(target_at((251, 3), screen), Some(Target::Top));
        assert_eq!(target_at((750, 3), screen), Some(Target::Top));
        assert_eq!(target_at((751, 3), screen), place(Place::UpperRight));
        // On a screen as small as the zones the corners still win.
        assert_eq!(target_at((3, 6), (16, 16)), place(Place::UpperLeft));
        assert_eq!(target_at((12, 6), (16, 16)), place(Place::UpperRight));
    }

    #[test]
    fn a_frame_keeps_the_slot_unless_the_minimum_size_is_larger() {
        let area = rect(0, 0, 1280, 752);
        let slot = rect(6, 6, 631, 740);
        assert_eq!(frame_in(slot, (100, 100), area), slot);
        // Larger in one dimension only: that one grows.
        assert_eq!(frame_in(slot, (700, 100), area), rect(6, 6, 700, 740));
        // It stays in the work area by moving toward the upper left.
        let right = rect(643, 6, 631, 740);
        assert_eq!(frame_in(right, (800, 100), area), rect(480, 6, 800, 740));
        assert_eq!(frame_in(right, (2000, 100), area), rect(0, 6, 2000, 740));
    }

    #[test]
    fn a_group_ends_when_its_last_window_leaves() {
        let tiles = Tiles::default();
        let area = rect(0, 0, 1280, 752);
        let group = tiles.create(Layout::new(super::super::layout::Preset::Halves, area));
        let (a, b) = (Slot { group, index: 0 }, Slot { group, index: 1 });
        tiles.put(a, 4);
        tiles.put(b, 5);
        assert_eq!(tiles.rect(b, area), Some(rect(643, 6, 631, 740)));

        tiles.vacate(a);
        assert_eq!(tiles.rect(b, area), Some(rect(643, 6, 631, 740)));
        tiles.vacate(b);
        assert_eq!(tiles.rect(b, area), None);
    }

    /// A server with the windows 1, 2 and 3, the first and the last in the
    /// two slots of one group.
    pub(in super::super) fn grouped() -> Server {
        use super::super::windows::tests::toplevel;
        let mut server = Server::new();
        server.set_screen((1280, 800));
        for (id, buffer) in [(1, 10), (2, 11), (3, 12)] {
            toplevel(&mut server, id, buffer, (400, 300));
            let xdg = super::super::xdg::XdgState::windowed(None, false);
            server.surfaces.get_mut(&id).unwrap().xdg = Some(xdg);
        }
        let area = server.work_area();
        let group = server
            .windows
            .tiles
            .create(Layout::new(super::super::layout::Preset::Halves, area));
        for (id, index) in [(1, 0), (3, 1)] {
            let slot = Slot { group, index };
            server.windows.tiles.put(slot, id);
            server.with_window(id, |w| w.place.tile(slot, w.frame));
        }
        server
    }

    #[test]
    fn windows_snapped_to_the_two_halves_form_one_group_with_a_handle() {
        use super::super::windows::tests::toplevel;
        let mut server = Server::new();
        server.set_screen((1280, 800));
        for (id, buffer) in [(1, 10), (2, 11)] {
            toplevel(&mut server, id, buffer, (400, 300));
            let xdg = super::super::xdg::XdgState::windowed(None, false);
            server.surfaces.get_mut(&id).unwrap().xdg = Some(xdg);
        }
        server.place_window(1, Place::Left);
        server.place_window(2, Place::Right);
        assert_eq!(server.windows.tiles.count(), 1);

        // The gap lies at 637 to 643, and its handle takes the press.
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(0x110, true, 2);
        assert!(server.pointer.handle().is_some());
        server.pointer_button(0x110, false, 3);
    }

    #[test]
    fn collapsing_a_slot_with_an_empty_sibling_keeps_the_windows_in_order() {
        use super::super::layout::Preset;
        let tiles = Tiles::default();
        let area = Rect {
            x: 0,
            y: 0,
            width: 1280,
            height: 800,
        };
        let group = tiles.create(Layout::new(Preset::Quarters, area));
        // The upper left quarter and the upper right quarter hold windows.
        tiles.put(Slot { group, index: 0 }, 1);
        tiles.put(Slot { group, index: 2 }, 3);

        // The lower left quarter is empty: the left half is the merged slot.
        let moved = tiles.collapse(Slot { group, index: 0 }).unwrap();
        assert_eq!(
            moved,
            [(1, Slot { group, index: 0 }), (3, Slot { group, index: 1 })]
        );
        assert_eq!(tiles.slot_count(group), 3);
        // The lower right quarter is empty, and the window of its sibling
        // takes the right half; the other way round nothing is merged.
        assert!(tiles.collapse(Slot { group, index: 2 }).is_none());
        assert!(tiles.collapse(Slot { group, index: 1 }).is_some());
        assert_eq!(tiles.slot_count(group), 2);
        // The halves are the parts of the root, which is not merged.
        assert!(tiles.collapse(Slot { group, index: 0 }).is_none());
    }

    #[test]
    fn a_press_on_the_edge_of_a_tile_keeps_the_frame_of_the_window() {
        use super::super::windows::tests::toplevel;
        let mut server = Server::new();
        server.set_screen((1280, 800));
        for (id, buffer) in [(1, 10), (2, 11), (3, 12)] {
            toplevel(&mut server, id, buffer, (400, 300));
            let xdg = super::super::xdg::XdgState::windowed(None, false);
            server.surfaces.get_mut(&id).unwrap().xdg = Some(xdg);
        }

        // A half on the left and two quarters on the right: two groups,
        // and no gap between them that has a handle.
        server.snap_window(1, Place::Left);
        server.snap_window(2, Place::UpperRight);
        server.place_window(3, Place::LowerRight);
        assert_eq!(server.windows.tiles.count(), 2);

        let frame = |server: &Server, id| {
            server
                .windows()
                .iter()
                .find(|w| w.surface == id)
                .unwrap()
                .frame
        };
        let before = frame(&server, 2);

        // A press on the left edge of the window 2, and its release without
        // a movement: nothing changes (MIKSPEC-0074.R63).
        server.pointer_motion(640.0, 300.0, 1);
        server.pointer_button(0x110, true, 2);
        assert!(server.pointer.handle().is_none());
        server.pointer_button(0x110, false, 3);
        assert!(
            server
                .with_window(2, |w| w.place.slot())
                .flatten()
                .is_some()
        );
        assert_eq!(frame(&server, 2), before);

        // The first movement that changes the frame takes the window out of
        // its slot, and it stays where the resize left it.
        server.pointer_button(0x110, true, 4);
        assert!(
            server
                .with_window(2, |w| w.place.slot())
                .flatten()
                .is_some()
        );
        server.pointer_motion(600.0, 300.0, 5);
        assert_eq!(server.with_window(2, |w| w.place.slot()).flatten(), None);
        server.pointer_button(0x110, false, 6);
        assert_eq!(frame(&server, 2).x, 603);
    }

    fn order(server: &Server) -> Vec<SurfaceId> {
        server.windows().iter().map(|w| w.surface).collect()
    }

    #[test]
    fn the_windows_of_a_group_go_up_together_with_the_one_that_was_raised() {
        let mut server = grouped();
        assert_eq!(order(&server), [1, 2, 3]);
        server.raise(1);
        assert_eq!(order(&server), [2, 3, 1]);

        // A window that is not of a group goes up alone.
        server.raise(2);
        assert_eq!(order(&server), [3, 1, 2]);
        server.raise(3);
        assert_eq!(order(&server), [2, 1, 3]);
    }

    #[test]
    fn the_windows_of_a_group_are_minimized_and_restored_together() {
        let mut server = grouped();
        server.set_minimized(1, true);
        let minimized = |server: &Server, id| server.surfaces[&id].xdg.as_ref().unwrap().minimized;
        assert!([1, 3].iter().all(|&id| minimized(&server, id)));
        assert!(!minimized(&server, 2));

        server.set_minimized(3, false);
        assert!([1, 2, 3].iter().all(|&id| !minimized(&server, id)));
        // A window of no group is minimized alone.
        server.set_minimized(2, true);
        assert!(!minimized(&server, 1));
    }

    #[test]
    fn every_window_of_a_group_is_an_entry_of_the_switcher() {
        let mut server = grouped();
        for id in [1, 2, 3] {
            server.remember_focus(id);
        }
        // Last focus 3, 2, 1: each window is an entry (MIKSPEC-0074.R68).
        assert_eq!(server.switch_order(), [3, 2, 1]);
        server.remember_focus(1);
        assert_eq!(server.switch_order(), [1, 3, 2]);
    }

    #[test]
    fn the_members_of_a_group_have_their_slots_in_thousandths_of_the_group() {
        let server = fitted_group();
        let (members, own) = server.switcher_members(&[1, 2]);
        assert_eq!(members.len(), 2);
        assert_eq!(members[0].0, 0);
        assert_eq!(members[0].3, [0, 0, 497, 1000]);
        assert_eq!(members[1].3, [502, 0, 497, 1000]);
        // The window of the entry is the first of its members.
        assert_eq!(own, [(0, 0)]);
        // A window of no group has no members, and the other window of the
        // group is the second of them.
        assert!(server.switcher_members(&[2]).0.is_empty());
        assert_eq!(server.switcher_members(&[3]).1, [(0, 1)]);
    }

    fn fitted_group() -> Server {
        grouped()
    }
}
