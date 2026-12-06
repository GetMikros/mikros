//! The slots of tile groups (MIKSPEC-0110.R24, MIKSPEC-0110.R25): which window
//! holds which region of which grid, and the snapping of a window to a region
//! by the shortcuts of Super and an arrow and by a drag to an edge or a
//! corner of the output.

use super::grid::{Cells, Grid};
use super::solve::{self, Limits, cell};
use super::stretch::{self, HandleLine};
use super::{Rect, Server, SurfaceId};
use std::cell::{Cell, RefCell};

/// The depth of the zones along the edges of an output in which a moved
/// window has a snap target, in logical pixels (MIKSPEC-0110.R21).
const ZONE: i32 = 8;

/// The region that a window holds in a group: the number of the group and
/// the cells of the region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub group: u32,
    pub cells: Cells,
}

/// A grid and the windows in its regions.
#[derive(Debug)]
struct Group {
    id: u32,
    grid: Grid,
    seats: Vec<(SurfaceId, Cells)>,
}

/// The tile groups of an output.
#[derive(Debug, Default)]
pub(super) struct Tiles {
    groups: RefCell<Vec<Group>>,
    next: Cell<u32>,
    /// What the fill over a gap is doing.
    pub(super) hover: RefCell<super::handles::Hover>,
    /// What the ghosts of pending intents are doing.
    pub(super) preview: RefCell<super::preview::Shown>,
}

impl Tiles {
    /// A new group with `grid`, whose regions are all empty.
    pub(super) fn create(&self, grid: Grid) -> u32 {
        let id = self.next.get() + 1;
        self.next.set(id);

        self.groups.borrow_mut().push(Group {
            id,
            grid,
            seats: Vec::new(),
        });
        id
    }

    /// The number of groups that exist.
    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.groups.borrow().len()
    }

    /// The window `surface` holds the region of `slot`, and no other region
    /// of its group. It says whether the group exists.
    pub(super) fn put(&self, slot: Slot, surface: SurfaceId) -> bool {
        let mut groups = self.groups.borrow_mut();
        let Some(group) = groups.iter_mut().find(|g| g.id == slot.group) else {
            return false;
        };
        group.seats.retain(|(s, _)| *s != surface);
        group.seats.push((surface, slot.cells));
        true
    }

    /// The window `surface` gives up the region that it holds in the group of
    /// `slot`; a group without a window ends (MIKSPEC-0110.R25).
    pub(super) fn vacate(&self, slot: Slot, surface: SurfaceId) {
        let mut groups = self.groups.borrow_mut();
        if let Some(group) = groups.iter_mut().find(|g| g.id == slot.group) {
            group.seats.retain(|(s, _)| *s != surface);
        }
        groups.retain(|g| !g.seats.is_empty());
    }

    /// The grid of the group `group`.
    pub(super) fn grid(&self, group: u32) -> Option<Grid> {
        let groups = self.groups.borrow();
        groups.iter().find(|g| g.id == group).map(|g| g.grid)
    }

    /// Gives the group `group` another grid.
    pub(super) fn set_grid(&self, group: u32, grid: Grid) {
        let mut groups = self.groups.borrow_mut();
        if let Some(found) = groups.iter_mut().find(|g| g.id == group) {
            found.grid = grid;
        }
    }

    /// The windows of the group `group` with the cells they hold, the one
    /// of the first cells first.
    pub(super) fn seats(&self, group: u32) -> Vec<(SurfaceId, Cells)> {
        let groups = self.groups.borrow();
        let mut seats = groups
            .iter()
            .find(|g| g.id == group)
            .map_or_else(Vec::new, |g| g.seats.clone());
        seats.sort_by_key(|(_, cells)| cells.trailing_zeros());
        seats
    }

    /// The windows in the regions of the group `group`.
    pub(super) fn members(&self, group: u32) -> Vec<SurfaceId> {
        self.seats(group).into_iter().map(|(s, _)| s).collect()
    }

    /// Every group as the solver sees it.
    pub(super) fn solver_groups(&self) -> Vec<solve::Group> {
        let groups = self.groups.borrow();
        groups
            .iter()
            .map(|g| solve::Group {
                id: g.id,
                grid: g.grid,
                seats: g
                    .seats
                    .iter()
                    .map(|&(window, cells)| solve::Seat { window, cells })
                    .collect(),
            })
            .collect()
    }

    /// The lines of every group that have a handle, with the number of the
    /// group (MIKSPEC-0110.R25).
    pub(super) fn handles(&self, area: Rect) -> Vec<(u32, HandleLine)> {
        let groups = self.groups.borrow();
        let mut out = Vec::new();
        for group in groups.iter() {
            let lines = stretch::handles(&group.grid, &group.seats, area);
            out.extend(lines.into_iter().map(|l| (group.id, l)));
        }
        out
    }

    /// The bounds of the group `group` for a work area of `area` and the
    /// rectangle of the region of each of its windows, the window of the
    /// first cells first.
    pub(super) fn member_rects(&self, group: u32, area: Rect) -> Option<GroupRects> {
        let grid = self.grid(group)?;
        let rects = self
            .seats(group)
            .into_iter()
            .map(|(window, cells)| (window, grid.region_rect(cells, area)))
            .collect();
        Some((grid.bounds(area), rects))
    }

    /// The rectangle of `slot` for a work area of `area`.
    pub(super) fn rect(&self, slot: Slot, area: Rect) -> Option<Rect> {
        Some(self.grid(slot.group)?.region_rect(slot.cells, area))
    }
}

/// The bounds of a group and the rectangles of the regions of its windows.
pub(super) type GroupRects = (Rect, Vec<(SurfaceId, Rect)>);

/// The frame of a window in the slot `slot`: the region itself, or, in a
/// dimension in which the region is smaller than the minimum size or larger
/// than the maximum size that the client set (zero is no limit), that size.
/// The frame has the upper left corner of the region and may extend beyond the
/// work area (MIKSPEC-0110.R2).
pub(super) fn frame_in(region: Rect, min: (i32, i32), max: (i32, i32)) -> Rect {
    let fit = |size: i32, lo: i32, hi: i32| {
        if size < lo {
            lo
        } else if hi > 0 && size > hi {
            hi
        } else {
            size
        }
    };
    Rect {
        width: fit(region.width, min.0, max.0),
        height: fit(region.height, min.1, max.1),
        ..region
    }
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
    /// The region of a layout of Quarters with these cells.
    Place(Cells),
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
/// the bottom edge gives no other target (MIKSPEC-0110.R21).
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
        return Some(Target::Place(cell::UL));
    }
    if (top && last_x) || (right && first_y) {
        return Some(Target::Place(cell::UR));
    }
    if (bottom && first_x) || (left && last_y) {
        return Some(Target::Place(cell::LL));
    }
    if (bottom && last_x) || (right && last_y) {
        return Some(Target::Place(cell::LR));
    }

    if left {
        Some(Target::Place(cell::LEFT))
    } else if right {
        Some(Target::Place(cell::RIGHT))
    } else if top {
        Some(Target::Top)
    } else {
        None
    }
}

impl Server {
    /// Takes the window of `surface` out of its slot, so that it is no longer
    /// snapped (MIKSPEC-0110.R24).
    pub(super) fn unsnap(&self, surface: SurfaceId) {
        if let Some(slot) = self.with_window(surface, |w| w.place.untile()).flatten() {
            self.windows.tiles.vacate(slot, surface);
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
    /// (MIKSPEC-0110.R25).
    pub(super) fn group_mates(&self, surface: SurfaceId) -> Vec<SurfaceId> {
        let Some(slot) = self.with_window(surface, |w| w.place.slot()).flatten() else {
            return Vec::new();
        };
        let mut members = self.windows.tiles.members(slot.group);
        members.retain(|&m| m != surface);
        members
    }

    /// Minimizes or restores the window of `surface` and every window of its
    /// tile group (MIKSPEC-0110.R25).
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
            {
                let mut order = self.windows.minimized.borrow_mut();
                order.retain(|&m| m != id);
                if minimized {
                    order.push(id);
                }
            }
            if !minimized {
                self.refit_if_held(id);
            }
        }
    }

    /// Restores the window that was minimized last of those that still are,
    /// with every window of its tile group, raises it and gives it the
    /// keyboard focus, and says whether there was one (MIKSPEC-0110.R7).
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

    /// The frame that the slot `slot` gives a window whose client set the
    /// sizes `limits`.
    pub(super) fn slot_frame(&self, slot: Slot, limits: Limits) -> Option<Rect> {
        let rect = self.windows.tiles.rect(slot, self.work_area())?;
        Some(frame_in(rect, limits.min, limits.max))
    }

    /// The cells of the region that the window of `surface` holds, when it
    /// holds one.
    #[cfg(test)]
    pub(super) fn cells_of(&self, surface: SurfaceId) -> Option<Cells> {
        self.with_window(surface, |w| w.place.slot())
            .flatten()
            .map(|s| s.cells)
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
            let limits = self.limits_of(surface);

            if let Some(frame) = self.slot_frame(slot, limits) {
                self.set_frame(surface, frame);
                self.configure_now(surface, Some((frame.width, frame.height)));
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::grid::Kind;
    use super::super::solve::Want;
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
        assert_eq!(target_at((0, 400), SCREEN), place(cell::LEFT));
        assert_eq!(target_at((7, 400), SCREEN), place(cell::LEFT));
        assert_eq!(target_at((8, 400), SCREEN), None);
        assert_eq!(target_at((1279, 400), SCREEN), place(cell::RIGHT));
        assert_eq!(target_at((1272, 400), SCREEN), place(cell::RIGHT));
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
        assert_eq!(target_at((3, 0), SCREEN), place(cell::UL));
        assert_eq!(target_at((3, 199), SCREEN), place(cell::UL));
        assert_eq!(target_at((3, 200), SCREEN), place(cell::LEFT));
        assert_eq!(target_at((3, 599), SCREEN), place(cell::LEFT));
        assert_eq!(target_at((3, 600), SCREEN), place(cell::LL));
        assert_eq!(target_at((3, 799), SCREEN), place(cell::LL));

        // The right edge, the same.
        assert_eq!(target_at((1276, 199), SCREEN), place(cell::UR));
        assert_eq!(target_at((1276, 200), SCREEN), place(cell::RIGHT));
        assert_eq!(target_at((1276, 599), SCREEN), place(cell::RIGHT));
        assert_eq!(target_at((1276, 600), SCREEN), place(cell::LR));

        // Along the top edge they end at 320 and 960, and the corner's
        // quarter takes precedence over the maximization there.
        assert_eq!(target_at((0, 3), SCREEN), place(cell::UL));
        assert_eq!(target_at((319, 3), SCREEN), place(cell::UL));
        assert_eq!(target_at((320, 3), SCREEN), Some(Target::Top));
        assert_eq!(target_at((960, 3), SCREEN), place(cell::UR));
        assert_eq!(target_at((1279, 3), SCREEN), place(cell::UR));

        // Along the bottom edge only the quarters at the corners are targets.
        assert_eq!(target_at((0, 799), SCREEN), place(cell::LL));
        assert_eq!(target_at((319, 799), SCREEN), place(cell::LL));
        assert_eq!(target_at((960, 799), SCREEN), place(cell::LR));
        assert_eq!(target_at((1279, 799), SCREEN), place(cell::LR));
        assert_eq!(target_at((319, 792), SCREEN), place(cell::LL));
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
        assert_eq!(target_at((250, 3), screen), place(cell::UL));
        assert_eq!(target_at((251, 3), screen), Some(Target::Top));
        assert_eq!(target_at((750, 3), screen), Some(Target::Top));
        assert_eq!(target_at((751, 3), screen), place(cell::UR));
        // On a screen as small as the zones the corners still win.
        assert_eq!(target_at((3, 6), (16, 16)), place(cell::UL));
        assert_eq!(target_at((12, 6), (16, 16)), place(cell::UR));
    }

    #[test]
    fn a_frame_keeps_the_region_unless_a_limit_of_the_client_excludes_its_size() {
        let slot = rect(6, 6, 631, 740);
        let none = (0, 0);
        assert_eq!(frame_in(slot, (100, 100), none), slot);
        // Smaller than the minimum in one dimension only: that one grows.
        assert_eq!(frame_in(slot, (700, 100), none), rect(6, 6, 700, 740));
        // Larger than the maximum: that one shrinks, and zero is no limit.
        assert_eq!(frame_in(slot, none, (500, 0)), rect(6, 6, 500, 740));
        assert_eq!(frame_in(slot, none, (0, 300)), rect(6, 6, 631, 300));
        // The region at the right edge keeps its corner and passes the work
        // area (1280 wide) instead of moving.
        let right = rect(643, 6, 631, 740);
        assert_eq!(frame_in(right, (800, 100), none), rect(643, 6, 800, 740));
        assert_eq!(frame_in(right, (2000, 100), none), rect(643, 6, 2000, 740));
    }

    #[test]
    fn a_group_ends_when_its_last_window_leaves() {
        let tiles = Tiles::default();
        let area = rect(0, 0, 1280, 752);
        let group = tiles.create(Grid::new(Kind::Quarters, area));
        let (a, b) = (
            Slot {
                group,
                cells: cell::LEFT,
            },
            Slot {
                group,
                cells: cell::RIGHT,
            },
        );
        tiles.put(a, 4);
        tiles.put(b, 5);
        assert_eq!(tiles.rect(b, area), Some(rect(643, 6, 631, 740)));

        tiles.vacate(a, 4);
        assert_eq!(tiles.rect(b, area), Some(rect(643, 6, 631, 740)));
        tiles.vacate(b, 5);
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
        let group = server.windows.tiles.create(Grid::new(Kind::Quarters, area));
        for (id, cells) in [(1, cell::LEFT), (3, cell::RIGHT)] {
            let slot = Slot { group, cells };
            server.windows.tiles.put(slot, id);
            server.with_window(id, |w| w.place.tile(slot, w.frame));
        }
        server
    }

    #[test]
    fn a_group_local_maximization_ends_when_the_focus_moves_to_another_window_of_the_group() {
        let mut server = grouped();
        for id in [1, 3] {
            server.fit_to_slot(id);
        }
        let slot = |server: &Server| server.windows().into_iter().find(|w| w.surface == 1);
        let region = slot(&server).unwrap().frame;
        server.focus_keyboard(Some(1));
        server.maximize_window(1);
        let maximized = |server: &Server, id| server.surfaces[&id].xdg.as_ref().unwrap().maximized;
        assert!(maximized(&server, 1));

        // The focus moving to a window outside the group changes nothing.
        server.focus_keyboard(Some(2));
        assert!(maximized(&server, 1));

        server.focus_keyboard(Some(3));
        assert!(!maximized(&server, 1));
        assert_eq!(slot(&server).unwrap().frame, region);
        assert!(
            server
                .with_window(1, |w| w.place.slot())
                .flatten()
                .is_some()
        );
    }

    #[test]
    fn put_says_whether_the_group_exists() {
        let server = grouped();
        let tiles = &server.windows.tiles;
        let cells = cell::LEFT;
        assert!(!tiles.put(Slot { group: 99, cells }, 2));
        let group = tiles.create(Grid::new(Kind::Quarters, server.work_area()));
        assert!(tiles.put(Slot { group, cells }, 2));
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
        server.snap(1, cell::LEFT);
        server.snap(2, cell::RIGHT);
        assert_eq!(server.windows.tiles.count(), 1);

        // The gap lies at 637 to 643, and its handle takes the press.
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(0x110, true, 2);
        assert!(server.pointer.handle().is_some());
        server.pointer_button(0x110, false, 3);
    }

    #[test]
    fn a_press_on_the_edge_of_a_tile_moves_its_line_and_keeps_the_window_in_its_slot() {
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
        server.snap_window(1, Want::quarters(cell::LEFT));
        server.snap_window(2, Want::quarters(cell::UR));
        server.snap(3, cell::LR);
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
        // a movement: nothing changes (MIKSPEC-0110.R25).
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

        // The first movement moves the line along the edge, and the window
        // stays in its slot and its group (MIKSPEC-0110.R25).
        let slot = server.with_window(2, |w| w.place.slot()).flatten();
        server.pointer_button(0x110, true, 4);
        server.pointer_motion(600.0, 300.0, 5);
        assert_eq!(server.with_window(2, |w| w.place.slot()).flatten(), slot);
        server.pointer_button(0x110, false, 6);
        assert_eq!(frame(&server, 2).x, 603);
        assert_eq!(frame(&server, 3).x, 603);
        assert_eq!(server.windows.tiles.count(), 2);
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
        // Last focus 3, 2, 1: each window is an entry (MIKSPEC-0110.R7).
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
