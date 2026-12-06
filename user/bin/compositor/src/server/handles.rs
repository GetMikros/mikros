//! The handles on the lines of tile groups (MIKSPEC-0110.R25): a press at a
//! gap, or within a few pixels of it, drags the handle, which moves the line
//! that the gap belongs to, so that the windows beside it are resized
//! together.

use super::grabs::{BOTTOM, LEFT, RIGHT, TOP};
use super::grid::{Axis, GAP, Grid};
use super::seat::Grab;
use super::stretch;
use super::{Rect, Server, SurfaceId};

/// How wide the area of a handle is across its gap, in logical pixels
/// (MIKSPEC-0110.R25).
pub(super) const AREA: i32 = 20;

/// How wide the fill over a gap is across it, in logical pixels
/// (MIKSPEC-0110.R25).
const FILL: i32 = 16;

/// How near to a gap a press starts the drag of its handle: the distance
/// that widens a gap to `AREA` across, on each side of it.
const NEAR: i32 = (AREA - GAP) / 2;

/// How far a keyboard move of a split goes, in logical pixels.
const STEP: i32 = 24;

/// How long a pointer must stay near a gap before the fill over it fades in,
/// the time of the fade, and how long a keyboard rearrangement of a split
/// lasts after its last key, in milliseconds (MIKSPEC-0110.R25,
/// MIKSPEC-0074.R24).
const DELAY: u64 = 200;
pub(super) const FADE: u64 = 200;
const KEYBOARD: u64 = 1_000;

/// The evdev code of the primary button.
const BTN_LEFT: u32 = 0x110;

/// The line that a fill covers: the group, the axis and the number of the
/// line.
pub(super) type Key = (u32, Axis, usize);

/// What the fill over a gap is doing: which gap it is over, whether the
/// trigger holds, and the fade between not shown and shown.
#[derive(Debug, Default)]
pub(super) struct Hover {
    key: Option<Key>,
    trigger: bool,
    since: u64,
    target: bool,
    changed_at: u64,
    from: f32,
    /// The gap of a keyboard rearrangement and when it ends.
    pub(super) keyboard: Option<(Key, u64)>,
    animating: bool,
}

/// The ease-out curve of MIKSPEC-0074.R24 at `t`, from 0 to 1.
pub(super) fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

impl Hover {
    /// How much of the fill shows at `now`.
    fn opacity(&self, now: u64) -> f32 {
        let t = now.saturating_sub(self.changed_at) as f32 / FADE as f32;
        let to = if self.target { 1.0 } else { 0.0 };
        self.from + (to - self.from) * ease_out(t)
    }

    /// Takes the trigger of the frame at `now`: the gap that it is at, if it
    /// is at one, and whether it shows at once (the drag of the handle or a
    /// keyboard rearrangement), and returns how much of the fill shows and
    /// for which gap.
    fn step(&mut self, trigger: Option<(Key, bool)>, now: u64) -> Option<(Key, f32)> {
        let mut immediate = false;
        match trigger {
            Some((key, now_at_once)) => {
                immediate = now_at_once;
                if self.key.as_ref() != Some(&key) {
                    // Another gap: the fill starts again, and the old one
                    // does not wait to go (MIKSPEC-0110.R25).
                    self.key = Some(key);
                    (self.target, self.from, self.changed_at) = (false, 0.0, now);
                    self.trigger = false;
                }
                if !self.trigger {
                    (self.trigger, self.since) = (true, now);
                }
            }
            None => self.trigger = false,
        }

        let want = self.trigger && (immediate || now >= self.since + DELAY);
        if want != self.target {
            self.from = self.opacity(now);
            (self.target, self.changed_at) = (want, now);
        }
        let opacity = self.opacity(now);
        let settled = now.saturating_sub(self.changed_at) >= FADE;
        self.animating = (self.trigger && !self.target) || !settled;
        if !self.target && settled && !self.trigger {
            self.key = None;
        }
        self.key.map(|k| (k, opacity))
    }
}

/// A fill that the compositor draws over the gap of a tile group: the part
/// of the haze at its place with its shadow and the indicator of the
/// handle, as one layer above the windows of the group
/// (MIKSPEC-0110.R25).
#[derive(Clone, Debug, PartialEq)]
pub struct Fill {
    pub rect: Rect,
    pub vertical: bool,
    /// The window that the fill lies directly above.
    pub above: SurfaceId,
    pub opacity: f32,
}

/// A handle that the pointer drags: the line that it moves, and the grid
/// that its group had when the drag began, from which every position of the
/// pointer is worked out.
#[derive(Clone, Debug)]
pub(super) struct Handle {
    pub group: u32,
    axis: Axis,
    index: usize,
    start: Grid,
    pub button: u32,
    /// The grid that the drag wrote last, and the pointer's place then. A
    /// group whose grid differs from it was changed by the keyboard, and the
    /// drag goes on from that grid, with the line where it is.
    written: Grid,
    last: i32,
    /// What the pointer's place adds to the line's target.
    offset: i32,
}

/// The rectangle of a gap widened to `across` pixels across and centered on
/// it, along its whole length.
fn widened(rect: Rect, vertical: bool, across: i32) -> Rect {
    if vertical {
        let extra = (across - rect.width).max(0);
        Rect {
            x: rect.x - extra / 2,
            width: rect.width + extra,
            ..rect
        }
    } else {
        let extra = (across - rect.height).max(0);
        Rect {
            y: rect.y - extra / 2,
            height: rect.height + extra,
            ..rect
        }
    }
}

/// Whether `point` lies in `rect` grown by `slop` on every side.
fn near(rect: Rect, point: (i32, i32), slop: i32) -> bool {
    point.0 >= rect.x - slop
        && point.0 < rect.x + rect.width + slop
        && point.1 >= rect.y - slop
        && point.1 < rect.y + rect.height + slop
}

/// A handle whose area holds a point: how far its centre line is from the
/// point (doubled), the handle of a vertical line before the one of a
/// horizontal line, and the handle.
type Candidate = (i32, u8, (u32, Axis, usize));

impl Server {
    /// The handles of tile groups within `slop` of `point`, unless a window
    /// that is not of the group lies above the group at `point`
    /// (MIKSPEC-0110.R25).
    fn handles_at(&self, point: (i32, i32), slop: i32) -> Vec<Candidate> {
        let stack = self.windows();
        let mut out = Vec::new();

        for (group, line) in self.windows.tiles.handles(self.work_area()) {
            if !near(line.rect, point, slop) {
                continue;
            }
            let members = self.windows.tiles.members(group);
            // A group with a maximized or fullscreen window has no handle in
            // reach: that window covers the others.
            let covering = members.iter().any(|m| {
                self.surfaces
                    .get(m)
                    .and_then(|s| s.xdg.as_ref())
                    .is_some_and(|x| x.maximized || x.fullscreen)
            });
            if covering {
                continue;
            }
            let top = stack.iter().rposition(|w| members.contains(&w.surface));
            let covered = top.is_some_and(|top| {
                stack[top + 1..].iter().any(|w| {
                    !w.minimized && !members.contains(&w.surface) && near(w.frame, point, 0)
                })
            });
            if covered {
                continue;
            }

            let rect = line.rect;
            let (away, rank) = match line.axis {
                Axis::Vertical => ((2 * point.0 - (2 * rect.x + rect.width)).abs(), 0),
                Axis::Horizontal => ((2 * point.1 - (2 * rect.y + rect.height)).abs(), 1),
            };
            out.push((away, rank, (group, line.axis, line.index)));
        }
        out
    }

    /// The handle of a tile group within `slop` of `point`. Where the areas
    /// of two handles overlap, the handle whose centre line is nearest to
    /// the point has it, and of two equally near the one of the vertical
    /// line (MIKSPEC-0110.R25).
    fn handle_at(&self, point: (i32, i32), slop: i32) -> Option<(u32, Axis, usize)> {
        let found = self.handles_at(point, slop);
        found.into_iter().min_by_key(|c| (c.0, c.1)).map(|c| c.2)
    }

    /// The fills over the gaps of tile groups for a frame, which are drawn
    /// above the windows of their group and below those above it
    /// (MIKSPEC-0110.R25).
    pub fn fills(&self) -> Vec<Fill> {
        let now = self.clock();
        let point = (self.pointer.x as i32, self.pointer.y as i32);

        let mut hover = self.windows.tiles.hover.borrow_mut();
        let trigger = if let Some(h) = self.pointer.handle() {
            Some(((h.group, h.axis, h.index), true))
        } else if let Some((key, _)) = hover.keyboard.filter(|(_, until)| *until > now) {
            Some((key, true))
        } else {
            self.handle_at(point, NEAR).map(|key| (key, false))
        };
        let Some((key, opacity)) = hover.step(trigger, now) else {
            return Vec::new();
        };
        if opacity <= 0.0 {
            return Vec::new();
        }

        let found = self
            .windows
            .tiles
            .handles(self.work_area())
            .into_iter()
            .find(|(group, line)| (*group, line.axis, line.index) == key);
        let Some((_, line)) = found else {
            return Vec::new();
        };

        let members = self.windows.tiles.members(key.0);
        let stack = self.windows();
        let Some(top) = stack.iter().rev().find(|w| members.contains(&w.surface)) else {
            return Vec::new();
        };
        let vertical = line.axis == Axis::Vertical;
        vec![Fill {
            rect: widened(line.rect, vertical, FILL),
            vertical,
            above: top.surface,
            opacity,
        }]
    }

    /// Whether a fill is waiting to appear or is fading, so that frames must
    /// follow each other.
    pub fn fills_animating(&self) -> bool {
        self.windows.tiles.hover.borrow().animating
    }

    /// Whether the press at `point` is at a corner of a window of the group
    /// `group`, where it moves the lines along both edges of the corner and
    /// not the one handle (MIKSPEC-0110.R25).
    fn at_corner_of(&self, point: (i32, i32), group: u32) -> bool {
        let Some((surface, edges)) = self.band_at(point.0, point.1) else {
            return false;
        };
        let corner = edges & (LEFT | RIGHT) != 0 && edges & (TOP | BOTTOM) != 0;
        let held = self.with_window(surface, |w| w.place.slot()).flatten();
        corner && held.is_some_and(|s| s.group == group)
    }

    /// Starts the drag of the handle that a press of `button` is at, and
    /// says whether it did, which no client gets.
    pub(super) fn press_handle(&mut self, button: u32) -> bool {
        if button != BTN_LEFT || self.grabbing() {
            return false;
        }
        let point = (self.pointer.x as i32, self.pointer.y as i32);
        let found = self.handles_at(point, NEAR);
        let Some(&(_, _, (group, axis, index))) = found.iter().min_by_key(|c| (c.0, c.1)) else {
            return false;
        };
        // At a corner of a window where two areas overlap, the resize of the
        // window has the press.
        if found.len() > 1 && self.at_corner_of(point, group) {
            return false;
        }
        let Some(start) = self.windows.tiles.grid(group) else {
            return false;
        };

        self.pointer.grab = Some(Grab::Handle(Handle {
            group,
            axis,
            index,
            start,
            button,
            written: start,
            last: match axis {
                Axis::Vertical => point.0,
                Axis::Horizontal => point.1,
            },
            offset: 0,
        }));
        self.leave_pointer_focus();
        true
    }

    /// Whether every window of the group `group` that has another size in
    /// `grid` than in `start` keeps its size constraints, a window that is
    /// outside them already getting no further outside
    /// (MIKSPEC-0110.R25).
    pub(super) fn grid_fits(&self, group: u32, start: &Grid, grid: &Grid) -> bool {
        let area = self.work_area();
        self.windows.tiles.seats(group).iter().all(|&(id, cells)| {
            let before = start.region_rect(cells, area);
            let after = grid.region_rect(cells, area);
            stretch::limits_ok(self.limits_of(id), before, after)
        })
    }

    /// Gives the group `group` the grid `grid`, and the windows whose region
    /// changes their frames and the state `resizing`. It returns them.
    pub(super) fn set_group_grid(&mut self, group: u32, grid: Grid) -> Vec<SurfaceId> {
        let area = self.work_area();
        let Some(before) = self.windows.tiles.grid(group) else {
            return Vec::new();
        };
        self.windows.tiles.set_grid(group, grid);

        let mut changed = Vec::new();
        for (id, cells) in self.windows.tiles.seats(group) {
            if before.region_rect(cells, area) == grid.region_rect(cells, area) {
                continue;
            }
            if let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) {
                xdg.resizing = true;
            }
            self.fit_to_slot(id);
            changed.push(id);
        }
        changed
    }

    /// Ends the resizing state of the windows of the group `group` that have
    /// it, and tells their clients their final sizes at once
    /// (MIKSPEC-0074.R30).
    pub(super) fn end_resizing_of(&mut self, group: u32) {
        for id in self.windows.tiles.members(group) {
            let xdg = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut());
            if xdg.is_some_and(|x| std::mem::take(&mut x.resizing)) {
                self.send_final_size(id);
            }
        }
    }

    /// Moves the line `index` of `axis` of the grid `start` of the group
    /// `group` so that the first slot after it starts at `wanted`, as far as
    /// the windows keep their constraints, and gives the group the grid that
    /// results. It returns the windows that changed.
    pub(super) fn move_group_line(
        &mut self,
        group: u32,
        start: &Grid,
        lines: &[(Axis, usize, i32)],
    ) -> Vec<SurfaceId> {
        let area = self.work_area();
        let Some(current) = self.windows.tiles.grid(group) else {
            return Vec::new();
        };
        let mut grid = *start;
        let fits = |g: &Grid| self.grid_fits(group, start, g);
        for &(axis, index, wanted) in lines {
            grid.move_line(axis, index, wanted, area, &fits);
        }
        if grid == current {
            return Vec::new();
        }
        self.set_group_grid(group, grid)
    }

    /// Moves the gap that the pointer drags to the pointer, and resizes the
    /// windows of its group to the slots that follow, and says whether a
    /// handle is dragged.
    pub(super) fn handle_with_pointer(&mut self) -> bool {
        let Some(handle) = self.pointer.handle().cloned() else {
            return false;
        };
        let area = self.work_area();
        let Some(current) = self.windows.tiles.grid(handle.group) else {
            self.finish_grab();
            return true;
        };
        // A group whose kind changed since the press has other lines now.
        if current.kind != handle.start.kind {
            self.finish_grab();
            return true;
        }
        let to = match handle.axis {
            Axis::Vertical => self.pointer.x,
            Axis::Horizontal => self.pointer.y,
        } as i32;

        // A line that the keyboard moved since the last motion stays there:
        // the drag goes on from the group's grid.
        let mut handle = handle;
        if current != handle.written {
            handle.start = current;
            let gap = stretch::gap_of(&current, handle.axis, handle.index, area);
            let at = current.line_position(handle.axis, handle.index, area);
            handle.offset = at - (handle.last + gap / 2);
        }

        // The slot after the line starts half a gap after the pointer.
        let gap = stretch::gap_of(&handle.start, handle.axis, handle.index, area);
        let line = (handle.axis, handle.index, to + gap / 2 + handle.offset);
        self.move_group_line(handle.group, &handle.start, &[line]);
        handle.written = self.windows.tiles.grid(handle.group).unwrap_or(current);
        handle.last = to;
        if let Some(Grab::Handle(h)) = self.pointer.grab.as_mut() {
            *h = handle;
        }
        true
    }

    /// Moves the line along an edge of the region of the window of `surface`,
    /// which is on the side of the key and where it has none the other one,
    /// by 24 logical pixels toward the start of the group for Left and Up and
    /// toward its end for Right and Down, and says whether it changed
    /// (MIKSPEC-0110.R25).
    pub(super) fn move_split(&mut self, surface: SurfaceId, axis: Axis, back: bool) -> bool {
        let Some(slot) = self.with_window(surface, |w| w.place.slot()).flatten() else {
            return false;
        };
        let Some(grid) = self.windows.tiles.grid(slot.group) else {
            return false;
        };
        let area = self.work_area();
        let (first, last) = match axis {
            Axis::Vertical => (
                stretch::line_left(&grid, slot.cells),
                stretch::line_right(&grid, slot.cells),
            ),
            Axis::Horizontal => (
                stretch::line_top(&grid, slot.cells),
                stretch::line_bottom(&grid, slot.cells),
            ),
        };
        let found = if back { first.or(last) } else { last.or(first) };
        let Some((axis, index)) = found else {
            return false;
        };

        let delta = if back { -STEP } else { STEP };
        let wanted = grid.line_position(axis, index, area) + delta;
        let changed = self.move_group_line(slot.group, &grid, &[(axis, index, wanted)]);
        if changed.is_empty() {
            return false;
        }

        let until = self.clock() + KEYBOARD;
        self.windows.tiles.hover.borrow_mut().keyboard = Some(((slot.group, axis, index), until));
        self.end_resizing_of(slot.group);
        true
    }

    /// Ends the drag of a handle when `button` is the button that dragged it,
    /// and says whether it did. The clients of the windows are told their
    /// final sizes at once (MIKSPEC-0074.R30).
    pub(super) fn end_handle(&mut self, button: u32) -> bool {
        if self.pointer.handle().is_none_or(|h| h.button != button) {
            return false;
        }
        self.finish_grab();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::grid::Kind;
    use super::super::tiles::tests::grouped;
    use super::*;

    fn frame(server: &Server, surface: SurfaceId) -> Rect {
        server
            .windows()
            .into_iter()
            .find(|w| w.surface == surface)
            .unwrap()
            .frame
    }

    /// The server of the group of the windows 1 and 3, fitted to their
    /// slots, with the window 2 below them.
    fn fitted() -> Server {
        let mut server = grouped();
        for id in [1, 3] {
            server.fit_to_slot(id);
        }
        server
    }

    #[test]
    fn the_area_of_a_handle_is_20_pixels_across_its_gap() {
        let mut server = fitted();
        // The gap is at 637 to 643, so its area is at 630 to 650.
        for (x, handle) in [(630.0, true), (649.0, true), (629.0, false), (650.0, false)] {
            server.pointer_motion(x, 400.0, 1);
            server.pointer_button(BTN_LEFT, true, 2);
            assert_eq!(server.pointer.handle().is_some(), handle, "{x}");
            server.pointer_button(BTN_LEFT, false, 3);
            assert!(server.pointer.handle().is_none());
        }
    }

    #[test]
    fn a_keyboard_line_move_during_a_handle_drag_is_not_undone_by_the_next_motion() {
        let mut server = fitted();
        let slot = server.with_window(1, |w| w.place.slot()).flatten().unwrap();
        let line = |server: &Server| {
            let grid = server.windows.tiles.grid(slot.group).unwrap();
            grid.line_position(Axis::Vertical, 0, server.work_area())
        };
        server.focus_keyboard(Some(1));
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        server.pointer_motion(660.0, 400.0, 3);
        let before = line(&server);

        for k in [125, 42, 106] {
            server.keyboard_key(k, true, 0, Default::default());
        }
        for k in [106, 42, 125] {
            server.keyboard_key(k, false, 0, Default::default());
        }
        assert_eq!(line(&server), before + 12);

        server.pointer_motion(665.0, 400.0, 4);
        assert_eq!(line(&server), before + 12 + 5);
        server.pointer_button(BTN_LEFT, false, 5);
    }

    #[test]
    fn the_loss_of_the_device_that_drags_a_handle_ends_the_drag() {
        let mut server = fitted();
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button_of("mouse", BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_some());

        server.pointer_device_gone("mouse", 3);
        assert!(server.pointer.handle().is_none());
        assert!(!server.grabbing());
    }

    #[test]
    fn a_gap_next_to_an_empty_slot_has_no_handle() {
        let mut server = fitted();
        let slot = server.with_window(3, |w| w.place.slot()).flatten().unwrap();
        server.windows.tiles.vacate(slot, 3);

        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_none());
        server.pointer_button(BTN_LEFT, false, 3);
    }

    #[test]
    fn at_a_junction_the_handle_whose_centre_line_is_nearest_has_the_press() {
        use super::super::solve::cell;
        use super::super::tiles::Slot;
        use super::super::windows::tests::toplevel;
        let mut server = Server::new();
        server.set_screen((1280, 800));
        for (id, buffer) in [(1, 10), (2, 11), (3, 12), (4, 13)] {
            toplevel(&mut server, id, buffer, (400, 300));
            let xdg = super::super::xdg::XdgState::windowed(None, false);
            server.surfaces.get_mut(&id).unwrap().xdg = Some(xdg);
        }
        let area = server.work_area();
        let group = server.windows.tiles.create(Grid::new(Kind::Quarters, area));
        for (id, cells) in [(1, cell::UL), (2, cell::UR), (3, cell::LL), (4, cell::LR)] {
            let slot = Slot { group, cells };
            server.windows.tiles.put(slot, id);
            server.with_window(id, |w| w.place.tile(slot, w.frame));
            server.fit_to_slot(id);
        }

        // The vertical gap is at 637 to 643 and the horizontal one at 397 to
        // 403.
        let (x, y) = (640, 400);

        // 2 pixels from the horizontal centre line and 8 from the vertical
        // one, the horizontal line's handle has it; the other way round, the
        // vertical line's.
        let hit = |server: &Server, x, y| server.handle_at((x, y), NEAR).map(|h| h.1);
        assert_eq!(hit(&server, x - 8, y + 2), Some(Axis::Horizontal));
        assert_eq!(hit(&server, x - 2, y + 8), Some(Axis::Vertical));
        // Equally near, the vertical line's handle has it.
        assert_eq!(hit(&server, x - 5, y + 5), Some(Axis::Vertical));
    }

    #[test]
    fn a_line_has_a_handle_only_along_the_stretch_with_a_window_on_each_side() {
        use super::super::solve::cell;
        use super::super::tiles::Slot;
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
        for (id, cells) in [(1, cell::TOP), (2, cell::LL), (3, cell::LR)] {
            let slot = Slot { group, cells };
            server.windows.tiles.put(slot, id);
            server.with_window(id, |w| w.place.tile(slot, w.frame));
            server.fit_to_slot(id);
        }

        // The window 1 crosses the vertical line in the top row, which has
        // no handle there, and the horizontal line has one all along.
        let hit = |server: &Server, x, y| server.handle_at((x, y), NEAR).map(|h| h.1);
        assert_eq!(hit(&server, 640, 150), None);
        assert_eq!(hit(&server, 640, 450), Some(Axis::Vertical));
        assert_eq!(hit(&server, 200, 400), Some(Axis::Horizontal));
        assert_eq!(hit(&server, 900, 400), Some(Axis::Horizontal));
    }

    #[test]
    fn a_gap_is_widened_to_the_fill_across_and_centered() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        assert_eq!(
            widened(rect(637, 6, 6, 788), true, FILL),
            rect(632, 6, 16, 788)
        );
        assert_eq!(
            widened(rect(6, 400, 600, 6), false, FILL),
            rect(6, 395, 600, 16)
        );
        // A gap that is wider already stays as it is.
        assert_eq!(
            widened(rect(100, 6, 30, 788), true, FILL),
            rect(100, 6, 30, 788)
        );
    }

    #[test]
    fn a_fill_waits_200_ms_and_then_fades_in_over_200_ms() {
        let key: Key = (1, Axis::Vertical, 0);
        let mut hover = Hover::default();
        let at = |hover: &mut Hover, now| hover.step(Some((key, false)), now).map(|k| k.1);
        assert_eq!(at(&mut hover, 1_000), Some(0.0));
        assert_eq!(at(&mut hover, 1_199), Some(0.0));
        assert!(hover.animating);
        // The trigger has lasted 200 ms: the fade starts.
        assert_eq!(at(&mut hover, 1_200), Some(0.0));
        let half = at(&mut hover, 1_300).unwrap();
        assert!(half > 0.5 && half < 1.0, "{half}");
        assert_eq!(at(&mut hover, 1_400), Some(1.0));
        assert!(!hover.animating);
    }

    #[test]
    fn a_drag_shows_the_fill_at_once_and_a_lapsed_trigger_fades_it_out() {
        let key: Key = (1, Axis::Vertical, 0);
        let mut hover = Hover::default();
        hover.step(Some((key, true)), 5_000);
        let shown = hover.step(Some((key, true)), 5_200).unwrap().1;
        assert_eq!(shown, 1.0);
        // No trigger: no waiting, the fade out starts and the gap is forgotten.
        let fading = hover.step(None, 5_300).unwrap().1;
        assert!(fading == 1.0);
        let less = hover.step(None, 5_400).unwrap().1;
        assert!(less < 1.0 && less > 0.0, "{less}");
        assert_eq!(hover.step(None, 5_500).map(|k| k.1), None);
        assert!(!hover.animating);
    }

    #[test]
    fn dragging_a_gap_resizes_the_windows_beside_it_together() {
        let mut server = fitted();
        assert_eq!(
            frame(&server, 1),
            Rect {
                x: 6,
                y: 6,
                width: 631,
                height: 788
            }
        );
        // The gap is at 637 to 643; a press within 7 pixels of it is the
        // handle's, even on the edge of a window.
        server.pointer_motion(634.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_some());

        server.pointer_motion(400.0, 400.0, 3);
        assert_eq!(frame(&server, 1).width, 400 - 3 - 6);
        assert_eq!(frame(&server, 3).x, 400 + 3);
        assert_eq!(frame(&server, 3).width, 1280 - 6 - 403);
        server.pointer_button(BTN_LEFT, false, 4);
        assert!(server.pointer.handle().is_none());
    }

    fn chord(server: &mut Server, keys: &[u32]) {
        for &key in keys {
            server.keyboard_key(key, true, 0, Default::default());
        }
        for &key in keys.iter().rev() {
            server.keyboard_key(key, false, 0, Default::default());
        }
    }

    #[test]
    fn super_ctrl_and_an_arrow_move_the_split_of_the_focused_window_by_24_pixels() {
        let mut server = fitted();
        server.focus_keyboard(Some(1));
        chord(&mut server, &[125, 29, 106]);
        assert_eq!(frame(&server, 1).width, 631 + 24);
        assert_eq!(frame(&server, 3).x, 643 + 24);
        chord(&mut server, &[125, 29, 105]);
        chord(&mut server, &[125, 29, 105]);
        assert_eq!(frame(&server, 1).width, 631 - 24);
        // The window on the other side moves the same split the same way.
        server.focus_keyboard(Some(3));
        chord(&mut server, &[125, 29, 106]);
        assert_eq!(frame(&server, 1).width, 631);
        // Up and Down have no horizontal split to move here.
        chord(&mut server, &[125, 29, 108]);
        assert_eq!(frame(&server, 1).width, 631);
        assert_eq!(frame(&server, 1).height, 788);
    }

    #[test]
    fn a_super_arrow_during_a_handle_drag_ends_it_and_the_new_grid_stays() {
        let mut server = fitted();
        let group = server
            .with_window(1, |w| w.place.slot())
            .flatten()
            .unwrap()
            .group;
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_some());

        // The other window leaves, and Super and Left turn the lone window's
        // group into Thirds.
        let other = server.with_window(3, |w| w.place.slot()).flatten().unwrap();
        server.windows.tiles.vacate(other, 3);
        server.focus_keyboard(Some(1));
        server.keyboard_key(125, true, 0, Default::default());
        server.keyboard_key(105, true, 0, Default::default());
        // The release of the arrow commits the intent (MIKSPEC-0110.R22).
        server.keyboard_key(105, false, 0, Default::default());
        let thirds = server.windows.tiles.grid(group).unwrap();
        assert_eq!(thirds.kind, Kind::Thirds);

        server.pointer_motion(400.0, 400.0, 3);
        assert_eq!(server.windows.tiles.grid(group), Some(thirds));
        server.pointer_button(BTN_LEFT, false, 4);
    }

    #[test]
    fn a_press_far_from_a_gap_is_not_a_handle() {
        let mut server = fitted();
        server.pointer_motion(500.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_none());
        server.pointer_button(BTN_LEFT, false, 3);
        server.pointer_motion(648.0, 400.0, 4);
        server.pointer_button(BTN_LEFT, true, 5);
        assert!(server.pointer.handle().is_none());
    }

    #[test]
    fn a_window_that_is_not_of_the_group_above_it_keeps_the_press() {
        let mut server = fitted();
        server.raise(2);
        server.move_window(2, 600, 300);
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_none());
    }

    #[test]
    fn the_handle_stops_where_a_window_keeps_its_minimum_size() {
        let mut server = fitted();
        server
            .surfaces
            .get_mut(&3)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .min_size = (500, 0);
        server.pointer_motion(640.0, 400.0, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        server.pointer_motion(1200.0, 400.0, 3);
        assert_eq!(frame(&server, 3).width, 500);
        server.pointer_button(BTN_LEFT, false, 4);
    }
}
