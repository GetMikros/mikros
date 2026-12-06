//! The window layer: every mapped toplevel is a window with a frame, a
//! rectangle in logical pixels in the space that the outputs share, and
//! the windows lie in one stacking order, bottom first (MIKSPEC-0074.R37).
//! A window is mapped when its toplevel has a buffer, and takes the
//! buffer's size; a new one is placed in the work area of the output
//! (MIKSPEC-0074.R29, MIKSPEC-0074.R4). There is one output, at the
//! space's origin.

use super::panel::Edge;
use super::{Rect, Role, Server, SurfaceId};
use std::cell::{Cell, RefCell};

/// A new window moves right and down by this much while its top-left
/// corner is within `NEAR` of another window's.
/// How long a fullscreen toplevel waits for a buffer of the size that it was
/// configured with, in milliseconds.
const SIZE_WAIT: u64 = 2_000;
/// The gap between a maximized window and the edges of the work area, in
/// logical pixels (MIKSPEC-0074.R58).
const MAXIMIZED_GAP: i32 = 6;
const CASCADE: i32 = 32;
const NEAR: i32 = 8;

/// How a window stands to the slots of tile groups, and the frame that it
/// was last free in. The three states are the only ones that exist. A
/// window that appeared maximized or fullscreen has no frame in which it was
/// free until it has been free once (MIKSPEC-0074.R70), which is `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Placement {
    /// Neither in a slot, nor maximized, nor fullscreen: the frame of the
    /// window is the frame in which it is free.
    #[default]
    Free,
    /// Not in a slot, but maximized or fullscreen, with the frame in which
    /// it was last free, which it goes back to.
    Away { free: Option<Rect> },
    /// In `slot` of a layout (MIKSPEC-0110.R24), with the frame in which it
    /// was last free.
    Tiled {
        slot: super::tiles::Slot,
        free: Option<Rect>,
    },
}

impl Placement {
    /// The slot that the window holds, if it holds one.
    pub(super) fn slot(self) -> Option<super::tiles::Slot> {
        match self {
            Placement::Tiled { slot, .. } => Some(slot),
            _ => None,
        }
    }

    /// The frame in which the window was last free, if it has one.
    pub(super) fn free(self) -> Option<Rect> {
        match self {
            Placement::Free => None,
            Placement::Away { free } | Placement::Tiled { free, .. } => free,
        }
    }

    /// The window holds `slot`. It goes back to the frame in which it was
    /// last free, and a window that was free is free in `frame`.
    pub(super) fn tile(&mut self, slot: super::tiles::Slot, frame: Rect) {
        let free = match *self {
            Placement::Free => Some(frame),
            Placement::Away { free } | Placement::Tiled { free, .. } => free,
        };
        *self = Placement::Tiled { slot, free };
    }

    /// The window leaves its slot, keeping the frame that it goes back to,
    /// and says which slot it held.
    pub(super) fn untile(&mut self) -> Option<super::tiles::Slot> {
        match *self {
            Placement::Tiled { slot, free } => {
                *self = Placement::Away { free };
                Some(slot)
            }
            _ => None,
        }
    }

    /// The window has `frame` to go back to unless it has one already.
    pub(super) fn keep(&mut self, frame: Rect) {
        if *self == Placement::Free {
            *self = Placement::Away { free: Some(frame) };
        }
    }

    /// The window is free again, with no slot and no frame to go back to.
    /// It says which frame it had to go back to.
    pub(super) fn reset(&mut self) -> Option<Rect> {
        let free = self.free();
        *self = Placement::Free;
        free
    }
}

/// A mapped toplevel and its frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub surface: SurfaceId,
    pub frame: Rect,
    /// Whether the window is minimized: not drawn, and not a place for
    /// focus, but still a window.
    pub minimized: bool,
    /// The slot that the window holds, until it is moved, resized,
    /// maximized or restored, and the frame that it goes back to
    /// (MIKSPEC-0110.R24).
    pub(super) place: Placement,
    /// Whether the window demands attention: it was mapped below the
    /// focused window, and has not had the keyboard focus since.
    pub attention: bool,
    /// The size that a resize gave the frame, which the frame keeps while
    /// the window's buffer is of another size, until a buffer of that size
    /// comes (MIKSPEC-0074.R15). The buffer's size gives it otherwise.
    pub target: Option<(i32, i32)>,
}

/// The windows, bottom first.
#[derive(Debug, Default)]
pub(super) struct Windows {
    stack: RefCell<Vec<Window>>,
    /// The work area that the maximized windows were last given their
    /// frames for (MIKSPEC-0074.R58).
    maximized_for: Cell<Option<Rect>>,
    /// The tile groups.
    pub(super) tiles: super::tiles::Tiles,
    /// The windows that were mapped and are to get the keyboard focus.
    to_focus: RefCell<Vec<SurfaceId>>,
    /// The windows that were minimized, in the order of the minimizing, the
    /// last one last (MIKSPEC-0110.R7).
    pub(super) minimized: RefCell<Vec<SurfaceId>>,
}

/// The place at which a window may be put into `stack`, which is `at` unless
/// that lies between two windows of a tile group: a window goes below the
/// whole group, never between its windows (MIKSPEC-0110.R6).
fn outside_group(stack: &[Window], at: usize) -> usize {
    let group_of = |i: usize| stack.get(i)?.place.slot().map(|s| s.group);
    let between = at > 0 && group_of(at - 1).is_some() && group_of(at - 1) == group_of(at);
    if !between {
        return at;
    }
    let group = group_of(at);
    stack
        .iter()
        .position(|w| w.place.slot().map(|s| s.group) == group)
        .unwrap_or(at)
}

impl Server {
    /// The work area of the output: its rectangle minus the exclusive
    /// zones of its configured panels and of its layer surfaces
    /// (MIKSPEC-0074.R29).
    pub fn work_area(&self) -> Rect {
        let screen = self.screen.unwrap_or((0, 0));
        let mut area = Rect {
            x: 0,
            y: 0,
            width: screen.0,
            height: screen.1,
        };

        for surface in self.surfaces.values() {
            let Some(panel) = surface
                .panel
                .as_ref()
                .filter(|p| p.configured && p.exclusive)
            else {
                continue;
            };
            let zone = panel.place(screen);

            match panel.edge {
                Edge::Top => {
                    area.y = area.y.saturating_add(zone.height.max(0));
                    area.height = area.height.saturating_sub(zone.height.max(0));
                }
                Edge::Bottom => area.height = area.height.saturating_sub(zone.height.max(0)),

                Edge::Left => {
                    area.x = area.x.saturating_add(zone.width.max(0));
                    area.width = area.width.saturating_sub(zone.width.max(0));
                }
                Edge::Right => area.width = area.width.saturating_sub(zone.width.max(0)),
            }
        }

        for (edge, depth) in self.layers.reservations() {
            super::layer::reserve(&mut area, edge, depth);
        }
        area.width = area.width.max(0);
        area.height = area.height.max(0);
        area
    }

    /// The frame that maximizing gives a window whose client asked for
    /// at least `min` as its size, in the work area `area`.
    pub(super) fn maximized_frame(area: Rect, min: (i32, i32)) -> Rect {
        let gap = |length: i32, min: i32| {
            // No gap where the work area is 12 pixels or less, and one that
            // shrinks, down to none, until the minimum size fits.
            if length <= 12 {
                return 0;
            }
            MAXIMIZED_GAP.min((length.saturating_sub(min.max(0)) / 2).max(0))
        };
        let (gap_x, gap_y) = (gap(area.width, min.0), gap(area.height, min.1));

        Rect {
            x: area.x.saturating_add(gap_x),
            y: area.y.saturating_add(gap_y),
            width: area.width.saturating_sub(2 * gap_x),
            height: area.height.saturating_sub(2 * gap_y),
        }
    }

    /// Gives the maximized windows their frames again when the work area is
    /// not the one that they were given them for, as when a panel appears or
    /// changes its exclusive zone (MIKSPEC-0074.R58).
    pub fn sync_maximized(&mut self) {
        let area = self.work_area();
        let before = self.windows.maximized_for.replace(Some(area));

        if before.is_none() || before == Some(area) {
            return;
        }
        let ids: Vec<SurfaceId> = self
            .surfaces
            .iter()
            .filter(|(_, s)| s.xdg.as_ref().is_some_and(|x| x.maximized && !x.fullscreen))
            .map(|(&id, _)| id)
            .collect();

        for id in ids {
            self.configure_now(id, None);
        }
        self.sync_slots();
    }

    /// Whether the fullscreen toplevel `id`, which is not shown yet, waits
    /// for a buffer of the size that its last configure gave: its client
    /// drew before it learned the size, and showing that buffer would
    /// stretch it over the screen. The wait ends with a buffer of that
    /// size, or `SIZE_WAIT` milliseconds after the first one of another
    /// size (MIKSPEC-0074.R58).
    fn waits_for_its_size(&self, id: SurfaceId) -> bool {
        let Some(surface) = self.surfaces.get(&id) else {
            return false;
        };

        let Some(xdg) = surface.xdg.as_ref() else {
            return false;
        };

        let (true, false, Some(asked)) = (xdg.fullscreen, xdg.sized.get(), xdg.fullscreen_size)
        else {
            return false;
        };
        let Some(&(width, height)) = surface
            .current
            .buffer
            .and_then(|buffer| self.buffer_sizes.get(&buffer))
        else {
            return false;
        };

        let scale = surface.current.scale.max(1) as i64;
        let own = (
            (i64::from(width) / scale) as i32,
            (i64::from(height) / scale) as i32,
        );
        if own == asked {
            xdg.sized.set(true);
            return false;
        }

        let now = self.clock();
        let since = xdg.mismatch_since.get().unwrap_or(now);
        xdg.mismatch_since.set(Some(since));

        if now.saturating_sub(since) >= SIZE_WAIT {
            xdg.sized.set(true);
            return false;
        }
        true
    }

    /// When, in milliseconds of the monotonic clock, the first wait for a
    /// buffer of the configured size ends, if one goes on.
    pub fn next_size_wait_end(&self) -> Option<u64> {
        self.surfaces
            .values()
            .filter_map(|s| s.xdg.as_ref())
            .filter(|x| x.fullscreen && !x.sized.get())
            .filter_map(|x| x.mismatch_since.get())
            .map(|since| since + SIZE_WAIT)
            .min()
    }

    /// The windows, bottom first, after mapping the toplevels that have a
    /// buffer now and forgetting those that have none or are gone.
    pub fn windows(&self) -> Vec<Window> {
        let mut stack = self.windows.stack.borrow_mut();
        let area = self.work_area();

        let mapped: Vec<(SurfaceId, (i32, i32), bool)> = self
            .surfaces
            .iter()
            .filter(|(_, s)| s.role == Role::Toplevel)
            .filter_map(|(&id, s)| {
                s.current.buffer?;
                let minimized = s.xdg.as_ref().is_some_and(|x| x.minimized);
                Some((id, self.extent(s), minimized))
            })
            .collect();

        stack.retain_mut(|w| match mapped.iter().find(|(id, ..)| *id == w.surface) {
            Some(&(_, (width, height), minimized)) => {
                let before = w.frame;
                // A frame that a resize sized keeps its size until a buffer
                // of that size is there and no resize goes on.
                let resizing = self.pointer.resizing_surface() == Some(w.surface);
                if w.target == Some((width, height)) && !resizing {
                    w.target = None;
                }
                let (width, height) = w.target.unwrap_or((width, height));
                w.frame.width = width;

                w.frame.height = height;
                w.minimized = minimized;
                // A fullscreen window lies at its output's corner and a
                // maximized one at its work area's.
                let state = self.surfaces.get(&w.surface).and_then(|s| s.xdg.as_ref());

                let corner = if state.is_some_and(|x| x.fullscreen) {
                    Some((0, 0))
                } else if let Some(x) = state.filter(|x| x.maximized) {
                    let frame = Server::maximized_frame(area, x.min_size);
                    Some((frame.x, frame.y))
                } else {
                    None
                };

                // A window that is not maximized or fullscreen keeps the
                // frame that it has: the ends of those states and the leaving
                // of a slot give frames by themselves.
                if let Some(corner) = corner {
                    // A window that holds a slot keeps it and its group
                    // while it is maximized or fullscreen
                    // (MIKSPEC-0110.R7, MIKSPEC-0074.R67).
                    w.place.keep(before);
                    (w.frame.x, w.frame.y) = corner;
                    // The size is the buffer's, which the client draws
                    // at the size it was asked for.
                    w.target = None;
                    w.frame.width = width;
                    w.frame.height = height;
                }

                true
            }
            None => {
                // A closed window leaves its slot empty (MIKSPEC-0110.R25).
                if let Some(slot) = w.place.slot() {
                    self.windows.tiles.vacate(slot, w.surface);
                }
                false
            }
        });

        for &(id, (width, height), minimized) in &mapped {
            if stack.iter().any(|w| w.surface == id) {
                continue;
            }
            // A fullscreen toplevel whose buffer has not the size that it
            // was configured with waits for one that has, for a while.
            if self.waits_for_its_size(id) {
                continue;
            }

            let parent_id = self.parent_of(id);
            let parent = parent_id
                .and_then(|p| stack.iter().find(|w| w.surface == p))
                .map(|w| w.frame);
            let frame = self.place(&stack, width, height, parent);

            // A new window gets the focus and the top when it was
            // activated with a token, when it is a child of the focused
            // window or when no window has the focus; otherwise it goes
            // below the focused window, but above its parent, and demands
            // attention (MIKSPEC-0074.R28).
            let focused = self
                .keyboard_focus()
                .or_else(|| self.switching.before())
                .filter(|f| stack.iter().any(|w| w.surface == *f && !w.minimized));
            let focus = self.activation.waiting.contains(&id)
                || focused.is_none()
                || (parent_id.is_some() && parent_id == focused);

            // A window that is maximized or fullscreen when it first appears
            // has no frame in which it was free (MIKSPEC-0074.R70).
            let covered = self
                .surfaces
                .get(&id)
                .and_then(|s| s.xdg.as_ref())
                .is_some_and(|x| x.maximized || x.fullscreen);
            let window = Window {
                surface: id,
                frame,
                minimized,
                place: if covered {
                    Placement::Away { free: None }
                } else {
                    Placement::Free
                },
                attention: !focus,
                target: None,
            };

            if focus {
                stack.push(window);
                self.windows.to_focus.borrow_mut().push(id);
            } else {
                let focused_at = stack.iter().position(|w| Some(w.surface) == focused);
                let parent_at = parent_id.and_then(|p| stack.iter().position(|w| w.surface == p));

                let at = focused_at
                    .unwrap_or(stack.len())
                    .max(parent_at.map_or(0, |p| p + 1));
                let at = outside_group(&stack, at);
                stack.insert(at, window);
            }
        }
        stack.clone()
    }

    /// Whether the windows of every tile group are next to each other in the
    /// stacking order (MIKSPEC-0110.R6).
    pub(super) fn groups_are_contiguous(&self) -> bool {
        let stack = self.windows.stack.borrow();
        let groups: Vec<Option<u32>> = stack
            .iter()
            .map(|w| w.place.slot().map(|s| s.group))
            .collect();
        groups.iter().flatten().all(|&g| {
            let first = groups.iter().position(|&x| x == Some(g));
            let last = groups.iter().rposition(|&x| x == Some(g));
            match (first, last) {
                (Some(f), Some(l)) => groups[f..=l].iter().all(|&x| x == Some(g)),
                _ => true,
            }
        })
    }

    /// Puts the window of `surface` directly above the highest of the other
    /// windows of the tile group that it holds a slot of, when it has mates
    /// (MIKSPEC-0110.R6).
    pub(super) fn gather_group(&self, surface: SurfaceId) {
        self.windows();
        let mut stack = self.windows.stack.borrow_mut();
        let Some(at) = stack.iter().position(|w| w.surface == surface) else {
            return;
        };
        let Some(group) = stack[at].place.slot().map(|s| s.group) else {
            return;
        };
        let highest = stack
            .iter()
            .rposition(|w| w.surface != surface && w.place.slot().map(|s| s.group) == Some(group));
        let Some(highest) = highest else {
            return;
        };

        let window = stack.remove(at);
        let to = if at < highest { highest } else { highest + 1 };
        stack.insert(to, window);
    }

    /// The lowest window in the stacking order of the tile group that the
    /// window of `surface` holds a slot of.
    pub(super) fn lowest_of_group(&self, surface: SurfaceId) -> Option<SurfaceId> {
        let group = self
            .with_window(surface, |w| w.place.slot())
            .flatten()?
            .group;
        let members = self.windows.tiles.members(group);
        self.windows()
            .into_iter()
            .map(|w| w.surface)
            .find(|s| members.contains(s))
    }

    /// Puts the window of `surface` directly below the window `above` in the
    /// stacking order (MIKSPEC-0110.R11).
    pub(super) fn place_below(&self, surface: SurfaceId, above: SurfaceId) {
        self.windows();
        let mut stack = self.windows.stack.borrow_mut();
        let Some(at) = stack.iter().position(|w| w.surface == surface) else {
            return;
        };
        let window = stack.remove(at);
        let to = stack.iter().position(|w| w.surface == above);
        stack.insert(to.unwrap_or(at), window);
    }

    /// Gives the keyboard focus to the newest of the windows that were
    /// mapped with a right to it since the last call.
    pub(super) fn focus_new_windows(&mut self) {
        self.windows();
        let fresh = std::mem::take(&mut *self.windows.to_focus.borrow_mut());
        for id in &fresh {
            self.activation.waiting.remove(id);
        }

        let surfaces = &self.surfaces;
        self.activation.waiting.retain(|s| surfaces.contains_key(s));
        if let Some(&id) = fresh.last() {
            self.focus_keyboard(Some(id));
        }
    }

    /// Clears the attention that the window of `surface` demands, as it has
    /// the keyboard focus now.
    pub(super) fn clear_attention(&self, surface: SurfaceId) {
        if let Some(w) = self
            .windows
            .stack
            .borrow_mut()
            .iter_mut()
            .find(|w| w.surface == surface)
        {
            w.attention = false;
        }
    }

    /// Whether `id` is a descendant of `ancestor`.
    fn is_descendant(&self, mut id: SurfaceId, ancestor: SurfaceId) -> bool {
        while let Some(parent) = self.parent_of(id) {
            if parent == ancestor {
                return true;
            }
            id = parent;
        }
        false
    }

    fn parent_of(&self, surface: SurfaceId) -> Option<SurfaceId> {
        self.surfaces.get(&surface)?.xdg.as_ref()?.parent
    }

    /// Raises the window of `surface`, and its children with it, keeping
    /// their order, to the top of the stack (MIKSPEC-0074.R5).
    pub fn raise(&mut self, surface: SurfaceId) {
        self.windows();

        let descends = |mut id: SurfaceId| {
            while let Some(parent) = self.parent_of(id) {
                if parent == surface {
                    return true;
                }
                id = parent;
            }
            false
        };
        let before: Vec<SurfaceId> = self.windows().iter().map(|w| w.surface).collect();

        // The windows of its tile group go up with it, below it, in the order
        // they had (MIKSPEC-0110.R25).
        let mates = self.group_mates(surface);
        let in_group = |w: &Window| {
            mates.contains(&w.surface) || mates.iter().any(|&m| self.is_descendant(w.surface, m))
        };

        let (raised, rest): (Vec<Window>, Vec<Window>) = self
            .windows
            .stack
            .borrow_mut()
            .drain(..)
            .partition(|w| w.surface == surface || descends(w.surface));
        let (group, kept): (Vec<Window>, Vec<Window>) = rest.into_iter().partition(in_group);
        let frames: Vec<Rect> = group.iter().chain(&raised).map(|w| w.frame).collect();

        let mut stack = self.windows.stack.borrow_mut();
        *stack = kept;
        stack.extend(group);
        stack.extend(raised);
        // Windows that now overlap in another order are drawn again.
        if stack.iter().map(|w| w.surface).ne(before) {
            self.restacked.extend(frames);
        }
    }

    /// Runs `change` on the window of `surface`, when it is mapped.
    pub(super) fn with_window<R>(
        &self,
        surface: SurfaceId,
        change: impl FnOnce(&mut Window) -> R,
    ) -> Option<R> {
        self.windows();

        self.windows
            .stack
            .borrow_mut()
            .iter_mut()
            .find(|w| w.surface == surface)
            .map(change)
    }

    /// The frame that the window of `surface` had before it was maximized,
    /// made fullscreen or snapped, which it no longer goes back to: the
    /// window leaves its slot, if it holds one, and is free.
    pub(super) fn take_restore(&self, surface: SurfaceId) -> Option<Rect> {
        self.windows();
        let mut stack = self.windows.stack.borrow_mut();
        let window = stack.iter_mut().find(|w| w.surface == surface)?;
        if let Some(slot) = window.place.untile() {
            self.windows.tiles.vacate(slot, surface);
        }
        window.place.reset()
    }

    /// `size` kept within the work area and within the sizes that the client
    /// of `surface` set (MIKSPEC-0074.R70).
    pub(super) fn fit_size(&self, surface: SurfaceId, size: (i32, i32)) -> (i32, i32) {
        let area = self.work_area();
        let (min, max) = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .map_or(((0, 0), (0, 0)), |x| (x.min_size, x.max_size));
        let fit = |size: i32, lo: i32, hi: i32, whole: i32| {
            let size = size.max(lo);
            let size = if hi > 0 { size.min(hi) } else { size };
            size.min(whole).max(1)
        };
        (
            fit(size.0, min.0, max.0, area.width),
            fit(size.1, min.1, max.1, area.height),
        )
    }

    /// The frame that a window of `surface` that has no frame in which it
    /// was free gets: the size that its client chose when it was asked, and
    /// otherwise two thirds of the work area's width and height, at the
    /// place that a new window gets (MIKSPEC-0074.R70).
    pub(super) fn fallback_frame(&self, surface: SurfaceId) -> Option<Rect> {
        // A window that is not mapped yet has no size to give.
        self.with_window(surface, |_| ())?;
        let area = self.work_area();
        let xdg = self.surfaces.get(&surface)?.xdg.as_ref()?;
        let chosen = xdg.free_size.flatten();
        let (width, height) = self.fit_size(
            surface,
            chosen.unwrap_or((area.width * 2 / 3, area.height * 2 / 3)),
        );

        let others: Vec<Window> = self
            .windows()
            .into_iter()
            .filter(|w| w.surface != surface)
            .collect();
        Some(self.place(&others, width, height, None))
    }

    /// Gives the window of `surface` the frame `frame`, whose size it keeps
    /// while its buffer is of another size.
    pub(super) fn set_frame(&self, surface: SurfaceId, frame: Rect) {
        self.windows();

        if let Some(w) = self
            .windows
            .stack
            .borrow_mut()
            .iter_mut()
            .find(|w| w.surface == surface)
        {
            w.frame = frame;
            w.target = Some((frame.width, frame.height));
        }
    }

    /// Puts the frame of the window of `surface` with its top-left corner
    /// at `x`, `y`, when it is mapped.
    pub fn move_window(&self, surface: SurfaceId, x: i32, y: i32) {
        self.windows();

        if let Some(w) = self
            .windows
            .stack
            .borrow_mut()
            .iter_mut()
            .find(|w| w.surface == surface)
        {
            w.frame.x = x;
            w.frame.y = y;
        }
    }

    /// Where a new window of `width` by `height` goes among `windows`: over
    /// its `parent`, clamped to the work area, or else centred in the work area, clamped to its corner when it is larger,
    /// and moved right and down while it would lie on another window's
    /// corner and stay inside the work area (MIKSPEC-0074.R4).
    fn place(&self, windows: &[Window], width: i32, height: i32, parent: Option<Rect>) -> Rect {
        let area = self.work_area();

        // In 64 bits, so that sizes of clients cannot overflow.
        let (ax, ay, aw, ah) = (
            i64::from(area.x),
            i64::from(area.y),
            i64::from(area.width),
            i64::from(area.height),
        );

        let (w, h) = (i64::from(width), i64::from(height));
        let to_i32 = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        if let Some(parent) = parent {
            let x = (i64::from(parent.x) + (i64::from(parent.width) - w) / 2).min(ax + aw - w);
            let y = (i64::from(parent.y) + (i64::from(parent.height) - h) / 2).min(ay + ah - h);
            return Rect {
                x: to_i32(x.max(ax)),
                y: to_i32(y.max(ay)),
                width,
                height,
            };
        }

        let mut x = (ax + (aw - w) / 2).max(ax);
        let mut y = (ay + (ah - h) / 2).max(ay);
        let near = |x: i64, y: i64| {
            windows.iter().any(|f| {
                (i64::from(f.frame.x) - x).abs() < i64::from(NEAR)
                    && (i64::from(f.frame.y) - y).abs() < i64::from(NEAR)
            })
        };
        let step = i64::from(CASCADE);

        while near(x, y) && x + step + w <= ax + aw && y + step + h <= ay + ah {
            x += step;
            y += step;
        }
        Rect {
            x: to_i32(x),
            y: to_i32(y),
            width,
            height,
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::panel::PanelState;
    use super::super::surface::SurfaceState;
    use super::super::xdg::XdgState;
    use super::super::{BufferId, Surface};
    use super::*;

    #[test]
    fn a_placement_keeps_the_frame_it_goes_back_to_until_it_is_reset() {
        use super::super::tiles::Slot;
        let rect = |x| Rect {
            x,
            y: 0,
            width: 100,
            height: 50,
        };
        let slot = Slot { group: 1, cells: 1 };
        let mut place = Placement::default();
        assert_eq!((place.slot(), place.free()), (None, None));

        // A window that holds a slot goes back to the frame it had then,
        // and holding another slot does not change that.
        place.tile(slot, rect(1));
        place.tile(Slot { group: 1, cells: 2 }, rect(2));
        assert_eq!(place.free(), Some(rect(1)));
        assert_eq!(place.slot().map(|s| s.cells), Some(2));

        // Leaving the slot keeps the frame, and so does keeping another.
        assert_eq!(place.untile().map(|s| s.cells), Some(2));
        place.keep(rect(3));
        assert_eq!((place.slot(), place.free()), (None, Some(rect(1))));

        assert_eq!(place.reset(), Some(rect(1)));
        assert_eq!(place, Placement::Free);
        // Without a frame, keeping one gives it.
        place.keep(rect(3));
        assert_eq!(place.free(), Some(rect(3)));
        assert_eq!(place.untile(), None);
    }

    #[test]
    fn a_placement_that_has_never_been_free_stays_so_in_a_slot() {
        use super::super::tiles::Slot;
        let frame = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 50,
        };
        let slot = Slot { group: 1, cells: 1 };

        // Keeping a frame does nothing for a window that is covered, and
        // holding a slot does not make the frame it has one to go back to
        // (MIKSPEC-0074.R70).
        let mut place = Placement::Away { free: None };
        place.keep(frame);
        assert_eq!(place, Placement::Away { free: None });
        place.tile(slot, frame);
        assert_eq!(place, Placement::Tiled { slot, free: None });
        assert_eq!(place.untile(), Some(slot));
        assert_eq!(place, Placement::Away { free: None });
        assert_eq!(place.reset(), None);
        assert_eq!(place, Placement::Free);
    }

    pub(in super::super) fn toplevel(
        server: &mut Server,
        id: SurfaceId,
        buffer: BufferId,
        size: (u32, u32),
    ) {
        server.buffer_sizes.insert(buffer, size);

        server.surfaces.insert(
            id,
            Surface {
                client: 1,
                object: 3,
                role: Role::Toplevel,
                pending: SurfaceState::default(),
                attached: false,
                brought: None,
                sync: None,

                current: SurfaceState {
                    buffer: Some(buffer),
                    ..SurfaceState::default()
                },
                waiting: Vec::new(),
                pending_frames: Vec::new(),

                frames: Vec::new(),
                xdg: None,
                panel: None,
                material: None,
            },
        );
    }

    pub(in super::super) fn panel(
        server: &mut Server,
        id: SurfaceId,
        edge: Edge,
        thickness: u32,
        exclusive: bool,
    ) {
        let mut state = PanelState::new(7, edge);

        state.thickness = thickness;
        state.exclusive = exclusive;
        state.configured = true;
        toplevel(server, id, 90 + id, (0, 0));
        let surface = server.surfaces.get_mut(&id).expect("just made");
        surface.role = Role::Panel;
        surface.panel = Some(state);
    }

    fn frames(server: &Server) -> Vec<(i32, i32)> {
        server
            .windows()
            .iter()
            .map(|w| (w.frame.x, w.frame.y))
            .collect()
    }

    #[test]
    fn the_work_area_leaves_out_exclusive_panels_only() {
        let mut server = Server::new();
        server.set_screen((1280, 800));

        assert_eq!(
            server.work_area(),
            Rect {
                x: 0,
                y: 0,
                width: 1280,
                height: 800
            }
        );

        panel(&mut server, 1, Edge::Top, 32, true);
        panel(&mut server, 2, Edge::Bottom, 48, true);
        panel(&mut server, 3, Edge::Left, 100, false);

        assert_eq!(
            server.work_area(),
            Rect {
                x: 0,
                y: 32,
                width: 1280,
                height: 720
            }
        );
    }

    #[test]
    fn a_new_window_is_centred_in_the_work_area() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        panel(&mut server, 1, Edge::Bottom, 48, true);
        toplevel(&mut server, 2, 10, (400, 300));
        assert_eq!(frames(&server), [(440, 226)]);
    }

    #[test]
    fn a_window_larger_than_the_work_area_lies_at_its_corner() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (2000, 900));
        assert_eq!(frames(&server), [(0, 0)]);
    }

    #[test]
    fn windows_that_would_coincide_cascade_while_they_fit() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        toplevel(&mut server, 2, 11, (400, 300));
        toplevel(&mut server, 3, 12, (400, 300));

        assert_eq!(frames(&server), [(440, 250), (472, 282), (504, 314)]);
        let mut small = Server::new();
        small.set_screen((410, 310));
        toplevel(&mut small, 1, 10, (400, 300));
        toplevel(&mut small, 2, 11, (400, 300));
        assert_eq!(frames(&small), [(5, 5), (5, 5)]);
    }

    #[test]
    fn a_window_keeps_its_place_when_its_buffer_changes_size() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        assert_eq!(frames(&server), [(440, 250)]);
        server.buffer_sizes.insert(11, (500, 320));
        server.surfaces.get_mut(&1).expect("made").current.buffer = Some(11);
        let windows = server.windows();

        assert_eq!(
            windows[0].frame,
            Rect {
                x: 440,
                y: 250,
                width: 500,
                height: 320
            }
        );
    }

    #[test]
    fn a_window_without_a_buffer_is_unmapped_and_mapped_again_on_top() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        toplevel(&mut server, 2, 11, (200, 100));
        assert_eq!(server.windows().len(), 2);
        server.surfaces.get_mut(&1).expect("made").current.buffer = None;

        assert_eq!(
            server
                .windows()
                .iter()
                .map(|w| w.surface)
                .collect::<Vec<_>>(),
            [2]
        );

        server.surfaces.get_mut(&1).expect("made").current.buffer = Some(10);
        assert_eq!(
            server
                .windows()
                .iter()
                .map(|w| w.surface)
                .collect::<Vec<_>>(),
            [2, 1]
        );
    }

    fn child(server: &mut Server, id: SurfaceId, parent: SurfaceId) {
        server.surfaces.get_mut(&id).expect("made").xdg =
            Some(XdgState::windowed(Some(parent), false));
    }

    fn order(server: &Server) -> Vec<SurfaceId> {
        server.windows().iter().map(|w| w.surface).collect()
    }

    #[test]
    fn raising_a_window_raises_its_children_and_keeps_them_above_it() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        toplevel(&mut server, 2, 11, (200, 100));
        toplevel(&mut server, 3, 12, (300, 200));
        child(&mut server, 2, 1);

        assert_eq!(order(&server), [1, 2, 3]);
        server.raise(1);
        assert_eq!(order(&server), [3, 1, 2]);
        server.raise(3);
        assert_eq!(order(&server), [1, 2, 3]);
        server.raise(2);
        assert_eq!(order(&server), [1, 3, 2]);
    }

    #[test]
    fn a_child_is_centred_over_its_parent_within_the_work_area() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        server.move_window(1, 0, 0);
        toplevel(&mut server, 2, 11, (200, 100));

        child(&mut server, 2, 1);
        toplevel(&mut server, 3, 12, (300, 400));
        child(&mut server, 3, 1);
        let frames: Vec<_> = server.windows().iter().map(|w| w.frame).collect();
        assert_eq!((frames[1].x, frames[1].y), (100, 100));
        assert_eq!((frames[2].x, frames[2].y), (50, 0));
    }

    #[test]
    fn minimized_windows_stay_windows_but_are_not_shown() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        toplevel(&mut server, 2, 11, (200, 100));
        server.surfaces.get_mut(&2).expect("made").xdg = Some(XdgState::windowed(None, true));
        let windows = server.windows();

        assert_eq!(
            windows.iter().map(|w| w.minimized).collect::<Vec<_>>(),
            [false, true]
        );
        assert_eq!(
            server.shown().iter().map(|s| s.surface).collect::<Vec<_>>(),
            [1]
        );
    }

    #[test]
    fn raising_a_window_damages_its_frame_only_when_the_order_changes() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        toplevel(&mut server, 2, 11, (400, 300));
        let first = server.windows()[0].frame;

        server.take_damage();
        assert!(server.take_damage().is_empty());
        server.raise(2);
        assert!(server.take_damage().is_empty());
        server.raise(1);
        assert_eq!(server.take_damage(), [first]);
        assert!(server.take_damage().is_empty());
    }

    #[test]
    fn a_window_that_is_maximized_or_fullscreen_after_it_is_mapped_moves_to_its_corner() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        panel(&mut server, 1, Edge::Top, 32, true);
        toplevel(&mut server, 2, 10, (400, 300));
        assert_eq!(frames(&server), [(440, 266)]);
        let mut state = XdgState::windowed(None, false);
        state.maximized = true;
        server.surfaces.get_mut(&2).expect("made").xdg = Some(state);

        server.buffer_sizes.insert(11, (1280, 768));
        server.surfaces.get_mut(&2).expect("made").current.buffer = Some(11);
        assert_eq!(frames(&server), [(6, 38)]);
        let mut state = XdgState::windowed(None, false);
        state.fullscreen = true;
        server.surfaces.get_mut(&2).expect("made").xdg = Some(state);
        server.buffer_sizes.insert(12, (1280, 800));
        server.surfaces.get_mut(&2).expect("made").current.buffer = Some(12);
        assert_eq!(frames(&server), [(0, 0)]);
    }

    #[test]
    fn a_window_goes_back_where_it_was_when_it_is_restored_from_maximized() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        assert_eq!(frames(&server), [(440, 250)]);

        let mut state = XdgState::windowed(None, false);
        state.maximized = true;
        server.surfaces.get_mut(&1).expect("made").xdg = Some(state);
        assert_eq!(frames(&server), [(6, 6)]);
        // The restore gives the frame; the window layer no longer moves a
        // window by itself when the maximized state ends.
        assert!(server.unmaximize_window(1));
        assert_eq!(frames(&server), [(440, 250)]);
    }

    fn area(width: i32, height: i32) -> Rect {
        Rect {
            x: 0,
            y: 36,
            width,
            height,
        }
    }

    #[test]
    fn maximizing_leaves_a_gap_of_six_pixels_on_each_side() {
        let frame = Server::maximized_frame(area(1920, 1000), (0, 0));
        assert_eq!(
            (frame.x, frame.y, frame.width, frame.height),
            (6, 42, 1908, 988)
        );
    }

    #[test]
    fn a_dimension_of_twelve_pixels_or_less_has_no_gap() {
        let frame = Server::maximized_frame(area(12, 1000), (0, 0));
        assert_eq!(
            (frame.x, frame.width, frame.y, frame.height),
            (0, 12, 42, 988)
        );
        let frame = Server::maximized_frame(area(13, 1000), (0, 0));
        assert_eq!((frame.x, frame.width), (6, 1));
    }

    #[test]
    fn the_gap_shrinks_until_the_minimum_size_of_the_client_fits() {
        // 1000 wide, at least 995: room for a gap of 2 on each side.
        let frame = Server::maximized_frame(area(1000, 600), (995, 0));
        assert_eq!((frame.x, frame.width), (2, 996));
        // A minimum size that does not fit leaves no gap.
        let frame = Server::maximized_frame(area(1000, 600), (1200, 0));
        assert_eq!((frame.x, frame.width), (0, 1000));
    }

    #[test]
    fn the_frames_of_maximized_windows_follow_a_new_work_area() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        assert_eq!(frames(&server), [(440, 250)]);
        let mut state = XdgState::windowed(None, false);
        state.maximized = true;
        server.surfaces.get_mut(&1).expect("made").xdg = Some(state);

        server.sync_maximized();
        assert_eq!(server.windows.maximized_for.get(), Some(server.work_area()));
        assert_eq!(frames(&server), [(6, 6)]);

        // A panel that reserves space moves the corner at the next sync.
        panel(&mut server, 3, Edge::Top, 32, true);
        server.sync_maximized();
        assert_eq!(frames(&server), [(6, 38)]);
    }

    #[test]
    fn huge_panels_and_buffers_do_not_overflow() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        panel(&mut server, 1, Edge::Top, u32::MAX, true);
        toplevel(&mut server, 2, 10, (u32::MAX, u32::MAX));
        let area = server.work_area();
        assert!(area.width >= 0 && area.height >= 0);
        assert_eq!(server.windows().len(), 1);
    }

    fn attention(server: &Server) -> Vec<(SurfaceId, bool)> {
        server
            .windows()
            .iter()
            .map(|w| (w.surface, w.attention))
            .collect()
    }

    #[test]
    fn the_first_window_gets_the_focus_and_the_next_ones_wait_below_it() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        server.focus_new_windows();
        assert_eq!(server.keyboard_focus(), Some(1));

        toplevel(&mut server, 2, 11, (400, 300));
        toplevel(&mut server, 3, 12, (400, 300));
        server.focus_new_windows();
        assert_eq!(server.keyboard_focus(), Some(1));
        assert_eq!(order(&server), [2, 3, 1]);
        assert_eq!(attention(&server), [(2, true), (3, true), (1, false)]);
    }

    #[test]
    fn a_window_with_a_token_or_a_child_of_the_focused_window_gets_the_focus() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        server.focus_new_windows();
        server.activation.waiting.insert(2);
        toplevel(&mut server, 2, 11, (400, 300));
        server.focus_new_windows();

        assert_eq!(server.keyboard_focus(), Some(2));
        assert!(server.activation.waiting.is_empty());
        toplevel(&mut server, 3, 12, (200, 100));
        child(&mut server, 3, 2);
        server.focus_new_windows();
        assert_eq!(server.keyboard_focus(), Some(3));
        assert_eq!(order(&server), [1, 2, 3]);
        assert_eq!(attention(&server), [(1, false), (2, false), (3, false)]);
    }

    #[test]
    fn a_child_below_the_focused_window_stays_above_its_parent() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        toplevel(&mut server, 2, 11, (400, 300));
        server.focus_new_windows();
        server.focus_keyboard(Some(2));

        assert_eq!(order(&server), [1, 2]);
        // A child of window 1 while window 2 has the focus.
        toplevel(&mut server, 3, 12, (200, 100));
        child(&mut server, 3, 1);
        server.focus_new_windows();
        assert_eq!(server.keyboard_focus(), Some(2));
        assert_eq!(order(&server), [1, 3, 2]);
        assert_eq!(attention(&server), [(1, false), (3, true), (2, false)]);
    }

    #[test]
    fn attention_ends_when_the_window_gets_the_focus() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));
        server.focus_new_windows();
        toplevel(&mut server, 2, 11, (400, 300));
        server.focus_new_windows();
        assert_eq!(attention(&server), [(2, true), (1, false)]);
        server.focus_keyboard(Some(2));
        assert_eq!(attention(&server), [(2, false), (1, false)]);
    }

    #[test]
    fn a_frame_keeps_the_size_a_resize_gave_it_until_a_buffer_of_that_size_comes() {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        toplevel(&mut server, 1, 10, (400, 300));

        server.set_frame(
            1,
            Rect {
                x: 10,
                y: 20,
                width: 600,
                height: 450,
            },
        );

        let shown = server.shown();
        assert_eq!(
            (shown[0].x, shown[0].y, shown[0].width, shown[0].height),
            (10, 20, 600, 450)
        );

        // The client draws another size that is not the frame's: still stretched.
        server.buffer_sizes.insert(11, (500, 380));
        server.surfaces.get_mut(&1).expect("made").current.buffer = Some(11);
        assert_eq!(
            (server.shown()[0].width, server.shown()[0].height),
            (600, 450)
        );
        // A buffer of the frame's size: drawn as it is, and the frame follows
        // the buffer from then on.
        server.buffer_sizes.insert(12, (600, 450));

        server.surfaces.get_mut(&1).expect("made").current.buffer = Some(12);
        assert_eq!(server.windows()[0].target, None);
        server.buffer_sizes.insert(13, (640, 480));
        server.surfaces.get_mut(&1).expect("made").current.buffer = Some(13);
        assert_eq!(
            (server.shown()[0].width, server.shown()[0].height),
            (640, 480)
        );
    }
}
