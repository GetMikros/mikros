//! Resizing windows with the pointer: by dragging the band around a frame
//! with the primary button, by dragging with the secondary button while Super
//! is held, which moves the nearest corner, and through
//! `xdg_toplevel.resize` (MIKSPEC-0074.R41). The frame follows the pointer at
//! every motion, with the client's content stretched to it until a buffer of
//! its size comes (MIKSPEC-0074.R15), and the client is asked for the size
//! with at most one configure outstanding, except that the end of a resize
//! sends the final size at once (MIKSPEC-0074.R30).

use super::grabs::{
    BOTTOM, BTN_LEFT, INSIDE, LEFT, RIGHT, TOP, band_edges, nearest_corner, resize_frame,
};
use super::grid::{Axis, Cells, Grid};
use super::seat::Grab;
use super::stretch;
use super::{ClientId, Rect, Role, Server, SurfaceId};

/// A window that the pointer resizes: the frame it had, the pointer's
/// place, the edges that move and the button that holds the resize.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Resize {
    pub surface: SurfaceId,
    pub edges: u32,
    pub frame: Rect,
    pub pointer: (i32, i32),
    pub button: u32,
    /// The size that the client was last asked for.
    pub asked: (i32, i32),
    /// The region that the window holds, when it holds one: a resize moves
    /// the lines along its edges and keeps the window in it
    /// (MIKSPEC-0110.R25).
    pub tiled: Option<Tiled>,
}

/// The region of a tile group that a resized window holds, and the grid that
/// its group had at the press, from which every position of the pointer is
/// worked out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Tiled {
    pub group: u32,
    pub cells: Cells,
    pub grid: Grid,
    /// The grid that the grab wrote last, and where the pointer was then. A
    /// group whose grid differs from it was changed by the keyboard, and the
    /// next motion goes on from that grid and that place.
    pub written: Grid,
    pub last: (i32, i32),
    /// Where the pointer was when `grid` was the grid of the group.
    pub origin: (i32, i32),
}

impl Tiled {
    /// The lines along the edges `edges` with the positions that a pointer
    /// `delta` from the origin gives them.
    fn targets(&self, edges: u32, delta: (i32, i32), area: Rect) -> Vec<(Axis, usize, i32)> {
        let by = |axis| {
            if axis == Axis::Vertical {
                delta.0
            } else {
                delta.1
            }
        };
        lines_of_edges(&self.grid, self.cells, edges)
            .into_iter()
            .map(|(axis, index)| {
                (
                    axis,
                    index,
                    self.grid.line_position(axis, index, area) + by(axis),
                )
            })
            .collect()
    }

    /// Goes on from `current`, the grid of the group, when it is not the
    /// one that the grab wrote last, from the pointer's last place.
    fn rebase(&mut self, current: Option<Grid>) {
        if let Some(current) = current.filter(|g| *g != self.written) {
            self.grid = current;
            self.origin = self.last;
        }
    }
}

/// The lines along the edges `edges` of the region `cells` of `grid`: an
/// edge of the bounds has none (MIKSPEC-0110.R25).
pub(super) fn lines_of_edges(grid: &Grid, cells: Cells, edges: u32) -> Vec<(Axis, usize)> {
    let wanted = [
        (LEFT, stretch::line_left(grid, cells)),
        (RIGHT, stretch::line_right(grid, cells)),
        (TOP, stretch::line_top(grid, cells)),
        (BOTTOM, stretch::line_bottom(grid, cells)),
    ];
    wanted
        .into_iter()
        .filter(|(edge, _)| edges & edge != 0)
        .filter_map(|(_, line)| line)
        .collect()
}

/// The values of xdg_toplevel's resize edges.
const EDGES: [u32; 9] = [0, 1, 2, 4, 5, 6, 8, 9, 10];

/// Whether `edges` is a value that xdg_toplevel names.
pub(super) fn valid_edges(edges: u32) -> bool {
    EDGES.contains(&edges)
}

/// Whether the layer `layer` of a layer surface is drawn below the windows:
/// `background` and `bottom` (MIKSPEC-0076.R24).
pub(super) fn is_below_the_windows(layer: u32) -> bool {
    layer <= 1
}

impl Server {
    /// Starts resizing the window of `surface` by `edges` with the pointer,
    /// which resizes it until `button` is released. Its client gets `leave`.
    pub(super) fn start_resize(&mut self, surface: SurfaceId, edges: u32, button: u32) {
        self.end_grabs();
        self.drop_restore_probe(surface);
        let state = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref());
        let was_maximized = state.is_some_and(|x| x.maximized);

        // Fullscreen windows are not resized by hand.
        if edges == 0 || state.is_some_and(|x| x.fullscreen) {
            return;
        }

        // A maximized window is restored first, and the resize goes on from
        // the frame it had before (MIKSPEC-0074.R58).
        if state.is_some_and(|x| x.maximized) && !self.unmaximize_now(surface) {
            return;
        }
        let Some(window) = self.windows().into_iter().find(|w| w.surface == surface) else {
            return;
        };

        // A window that holds a slot keeps it and its group, and the resize
        // moves the lines along the edges that it moves (MIKSPEC-0110.R25).
        let slot = self.with_window(surface, |w| w.place.slot()).flatten();
        let tiled = slot.and_then(|s| {
            let grid = self.windows.tiles.grid(s.group)?;
            Some(Tiled {
                group: s.group,
                cells: s.cells,
                grid,
                written: grid,
                last: (self.pointer.x as i32, self.pointer.y as i32),
                origin: (self.pointer.x as i32, self.pointer.y as i32),
            })
        });
        // A resize that moves no line is rejected, and changes nothing.
        if tiled.is_some_and(|t| lines_of_edges(&t.grid, t.cells, edges).is_empty()) {
            return;
        }

        self.pointer.grab = Some(Grab::Resize(Resize {
            surface,
            edges,
            frame: window.frame,
            pointer: (self.pointer.x as i32, self.pointer.y as i32),
            button,
            asked: (window.frame.width, window.frame.height),
            tiled,
        }));

        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.resizing = true;
        }
        if was_maximized {
            self.mark_restored_for_grab(surface);
        }
        self.leave_pointer_focus();
    }

    /// Whether a press that starts to resize the window of `surface` by
    /// `edges` is rejected: it is fullscreen, which is not resized by hand,
    /// or it holds a slot and moves no line of its group, which a maximized
    /// window does not, as it is restored first.
    fn resize_is_rejected(&self, surface: SurfaceId, edges: u32) -> bool {
        let state = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref());
        if state.is_some_and(|x| x.fullscreen) {
            return true;
        }
        let maximized = state.is_some_and(|x| x.maximized);
        let slot = self.with_window(surface, |w| w.place.slot()).flatten();
        let grid = slot.and_then(|s| Some((s, self.windows.tiles.grid(s.group)?)));
        !maximized && grid.is_some_and(|(s, grid)| lines_of_edges(&grid, s.cells, edges).is_empty())
    }

    /// Whether the grid of the press is still that of the group, which it is
    /// not when the group changed its kind or the window its cells.
    fn tiled_is_current(&self, resize: &Resize, tiled: &Tiled) -> bool {
        let slot = self
            .with_window(resize.surface, |w| w.place.slot())
            .flatten();
        let current = self.windows.tiles.grid(tiled.group);
        slot.is_some_and(|s| s.group == tiled.group && s.cells == tiled.cells)
            && current.is_some_and(|g| g.kind == tiled.grid.kind)
    }

    /// Moves the lines along the edges that the resize moves to where the
    /// pointer is, from the grid that the group had at the press, as far as
    /// the windows keep their constraints, and fits the windows whose
    /// regions change.
    fn resize_tiled(&mut self, resize: Resize, tiled: Tiled) {
        if !self.tiled_is_current(&resize, &tiled) {
            self.finish_grab();
            return;
        }

        let area = self.work_area();
        let at = (self.pointer.x as i32, self.pointer.y as i32);
        // A line that the keyboard moved since the last motion stays there:
        // the resize goes on from the group's grid and the pointer's last place.
        let mut tiled = tiled;
        tiled.rebase(self.windows.tiles.grid(tiled.group));
        let delta = (at.0 - tiled.origin.0, at.1 - tiled.origin.1);
        let lines = tiled.targets(resize.edges, delta, area);
        self.move_group_line(tiled.group, &tiled.grid, &lines);
        tiled.written = self.windows.tiles.grid(tiled.group).unwrap_or(tiled.grid);
        tiled.last = at;
        if let Some(Grab::Resize(r)) = self.pointer.grab.as_mut() {
            r.tiled = Some(tiled);
        }
    }

    /// Gives the window that is resized the frame that the pointer's place
    /// makes, and asks its client for the size, and says whether a window is
    /// resized.
    pub(super) fn resize_with_pointer(&mut self) -> bool {
        let Some(resize) = self.pointer.resizing() else {
            return false;
        };
        let mapped = self.windows().iter().any(|w| w.surface == resize.surface);

        let Some(surface) = self.surfaces.get(&resize.surface).filter(|_| mapped) else {
            self.end_grabs();
            return false;
        };
        if let Some(tiled) = resize.tiled {
            self.resize_tiled(resize, tiled);
            return true;
        }
        let (min, max) = surface
            .xdg
            .as_ref()
            .map_or(((0, 0), (0, 0)), |x| (x.min_size, x.max_size));
        let delta = (
            self.pointer.x as i32 - resize.pointer.0,
            self.pointer.y as i32 - resize.pointer.1,
        );

        // No work area limits the frame (MIKSPEC-0110.R28).
        let frame = resize_frame(resize.frame, resize.edges, delta, min, max);
        self.set_frame(resize.surface, frame);

        let size = (frame.width, frame.height);
        if size != resize.asked {
            if let Some(Grab::Resize(r)) = self.pointer.grab.as_mut() {
                r.asked = size;
            }
            self.ask_size(resize.surface, size);
        }
        true
    }

    /// Ends the resize of a window when `button` is the button that holds
    /// it, tells the client its last size without the resizing state, and
    /// says whether it did.
    pub(super) fn end_resize(&mut self, button: u32) -> bool {
        if self.pointer.resizing().is_none_or(|r| r.button != button) {
            return false;
        }
        self.finish_grab();
        true
    }

    /// `xdg_toplevel.resize` of the toplevel `surface` of `client`, after
    /// the press with `serial`, by `edges`.
    pub(super) fn request_resize(
        &mut self,
        client: ClientId,
        surface: SurfaceId,
        serial: u32,
        edges: u32,
    ) {
        if self.grabbing() {
            return;
        }

        let pressed = self.activation.got_press(client, serial);
        let button = self.button_held();
        let in_window = self.pointer_in(surface);
        let toplevel = self.surfaces.get(&surface).map(|s| s.role) == Some(Role::Toplevel);
        if let (true, Some(button), true, true) = (pressed, button, in_window, toplevel) {
            self.start_resize(surface, edges, button);
        }
    }

    /// The window whose area around its frame holds `(x, y)`, and the edges
    /// there, when no surface that lies over the windows has the pointer and
    /// no window is over it (MIKSPEC-0074.R41, MIKSPEC-0074.R56).
    pub(super) fn band_at(&self, x: i32, y: i32) -> Option<(SurfaceId, u32)> {
        let windows = self.windows();
        let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
        let corner_edges = |left: bool, top: bool| {
            let horizontal = if left { LEFT } else { RIGHT };
            let vertical = if top { TOP } else { BOTTOM };
            horizontal | vertical
        };

        // A window that has the pointer takes the part of its frame that
        // lies within 6 pixels of an edge, and at a rounded corner the band
        // along the arc; otherwise the window has the press. Where it has no
        // part of its own, the area outside the frame of the highest window
        // above it that has one there is that window's.
        let over_a_window = self.pointer_is_over_the_windows();
        let over_another = self
            .pointer_root()
            .is_some_and(|root| !windows.iter().any(|w| w.surface == root));

        if over_a_window && !over_another {
            let mut outside = None;
            for window in windows.iter().rev().filter(|w| !w.minimized) {
                let shape = self.shape_of(window);
                if let Some((left, top)) = shape.corner_band_at(px, py) {
                    return Some((window.surface, corner_edges(left, top)));
                }

                if shape.takes_input_at(px, py) {
                    // A fullscreen window has no part of the area inside it.
                    let fullscreen = self.is_fullscreen(window);
                    if !fullscreen && let Some(edges) = band_edges(window.frame, (x, y), INSIDE) {
                        return Some((window.surface, edges));
                    }
                    return outside;
                }

                // What the rounded corner clips passes to what lies beneath.
                if shape.clipped_corner_at(px, py) {
                    continue;
                }

                if outside.is_none() {
                    outside = band_edges(window.frame, (x, y), 0).map(|e| (window.surface, e));
                }
            }
            return outside;
        }
        if over_a_window {
            return None;
        }

        for window in windows.into_iter().rev() {
            if window.minimized {
                continue;
            }
            let f = window.frame;
            let shape = self.shape_of(&window);
            if let Some((left, top)) = shape.corner_band_at(px, py) {
                return Some((window.surface, corner_edges(left, top)));
            }
            // What the rounded corner clips is no resize area, and passes to
            // what lies beneath.
            if shape.clipped_corner_at(px, py) {
                continue;
            }
            if x >= f.x
                && y >= f.y
                && i64::from(x) < i64::from(f.x) + i64::from(f.width)
                && i64::from(y) < i64::from(f.y) + i64::from(f.height)
            {
                return None;
            }

            if let Some(edges) = band_edges(f, (x, y), 0) {
                return Some((window.surface, edges));
            }
        }
        None
    }

    /// Starts a resize for a press of `button` at the pointer, if it is one
    /// of the presses that start one, and says whether it did: the primary
    /// button in the band around a window, and the secondary button over a
    /// window while Super is held.
    pub(super) fn press_resizes(&mut self, button: u32) -> bool {
        // One grab at a time.
        if self.pointer.grab.is_some() {
            return false;
        }

        let at = (self.pointer.x as i32, self.pointer.y as i32);
        if button == BTN_LEFT
            && let Some((surface, edges)) = self.band_at(at.0, at.1)
        {
            // A rejected resize takes the press and changes nothing.
            if self.resize_is_rejected(surface, edges) {
                return true;
            }
            // A press in the band raises the window, and leaves the focus.
            self.raise(surface);
            self.start_resize(surface, edges, button);
            return true;
        }

        if button == super::grabs::BTN_RIGHT
            && self.super_held()
            && let Some(surface) = self.toplevel_under_pointer()
            && let Some(window) = self.windows().into_iter().find(|w| w.surface == surface)
        {
            let edges = nearest_corner(window.frame, at);
            // A resize that is rejected takes the press, and neither
            // raises the window nor changes anything.
            if self.resize_is_rejected(surface, edges) {
                return true;
            }
            self.raise(surface);
            self.start_resize(surface, edges, button);
            return true;
        }
        false
    }

    /// Asks the client of the window `surface` for the size `size` with
    /// `configure`, or, while a configure with a size is outstanding, keeps
    /// the latest size asked to send when the client has answered with a
    /// commit (MIKSPEC-0074.R30).
    pub(super) fn ask_size(&mut self, surface: SurfaceId, size: (i32, i32)) {
        let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) else {
            return;
        };

        if xdg.outstanding.is_some() {
            xdg.latest = Some(size);
            return;
        }
        self.configure_now(surface, Some(size));
    }

    /// Sends the client of the window `surface` a configure with `size`
    /// at once, even while an earlier configure is not answered, which then
    /// no longer counts as outstanding (MIKSPEC-0074.R30).
    pub(super) fn configure_now(&mut self, surface: SurfaceId, size: Option<(i32, i32)>) {
        let Some(client) = self.surfaces.get(&surface).map(|s| s.client) else {
            return;
        };

        let serial = self.configure_with(client, surface, size);
        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.outstanding = serial;
            xdg.acked = false;
            xdg.latest = None;
        }
    }

    /// Tells the client of the window `surface` the size of its frame, with
    /// the resize over, at once (MIKSPEC-0074.R30).
    pub(super) fn send_final_size(&mut self, surface: SurfaceId) {
        if let Some(window) = self.windows().into_iter().find(|w| w.surface == surface) {
            let size = (window.frame.width, window.frame.height);
            self.configure_now(surface, Some(size));
        }
    }

    /// The client of the toplevel `surface` committed: when it answered the
    /// outstanding configure and drew, it is asked for the latest size.
    pub(super) fn resize_committed(&mut self, surface: SurfaceId) {
        let Some(s) = self.surfaces.get_mut(&surface) else {
            return;
        };
        let drew = s.current.buffer.is_some();
        let Some(xdg) = s.xdg.as_mut() else {
            return;
        };

        if xdg.outstanding.is_none() || !xdg.acked || !drew {
            return;
        }
        xdg.outstanding = None;
        xdg.acked = false;
        let latest = xdg.latest.take();
        if self.probe_waits(surface) {
            self.send_waiting_probe(surface);
        }
        if let Some(size) = latest {
            self.ask_size(surface, size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::grid::Grid;
    use super::super::windows::tests::toplevel;
    use super::super::xdg::XdgState;
    use super::*;
    use crate::server::Rect;

    /// A server with the windows `ids`, bottom first, whose frames are
    /// `frames`, and the pointer at `point`.
    fn stacked(frames: &[(SurfaceId, Rect)], point: (f64, f64)) -> Server {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        for &(id, _) in frames {
            toplevel(&mut server, id, 10 + id, (400, 300));
            let xdg = XdgState::windowed(None, false);
            server.surfaces.get_mut(&id).unwrap().xdg = Some(xdg);
        }
        for &(id, frame) in frames {
            server.set_frame(id, frame);
        }
        server.pointer_motion(point.0, point.1, 1);
        server
    }

    fn rect(x: i32, y: i32) -> Rect {
        Rect {
            x,
            y,
            width: 400,
            height: 300,
        }
    }

    #[test]
    fn the_area_outside_a_window_is_its_own_over_a_window_that_lies_below_it() {
        // The window 2 lies over the window 1, which has the pointer 5
        // pixels left of the window 2's edge, outside it
        // (MIKSPEC-0074.R41).
        let server = stacked(&[(1, rect(100, 100)), (2, rect(300, 150))], (295.0, 250.0));
        assert_eq!(server.pointer_root(), Some(1));
        assert_eq!(server.band_at(295, 250), Some((2, LEFT)));

        // The area inside the frame, 3 pixels in, is the window's too.
        let server = stacked(&[(1, rect(100, 100)), (2, rect(300, 150))], (303.0, 250.0));
        assert_eq!(server.band_at(303, 250), Some((2, LEFT)));
    }

    #[test]
    fn the_inside_strip_of_the_window_that_has_the_pointer_keeps_its_press() {
        // The window 1 lies below the window 2, and the point 499 is inside
        // the strip along the right edge of the window 1 and in the area
        // outside the left edge of the window 2: the window that has the
        // pointer keeps the press, and the window 2 has it where the window
        // 1 has no part of its own.
        let frames = [(1, rect(100, 100)), (2, rect(510, 150))];
        let server = stacked(&frames, (499.0, 250.0));
        assert_eq!(server.pointer_root(), Some(1));
        assert_eq!(server.band_at(499, 250), Some((1, RIGHT)));

        let server = stacked(&frames, (480.0, 250.0));
        assert_eq!(server.band_at(480, 250), None);
        let server = stacked(&[(1, rect(100, 100)), (2, rect(500, 150))], (490.0, 250.0));
        assert_eq!(server.band_at(490, 250), Some((2, LEFT)));
    }

    #[test]
    fn a_clipped_corner_over_a_window_passes_to_it_and_its_arc_band_resizes() {
        let frames = [(1, rect(100, 100)), (2, rect(300, 150))];

        // 12 pixels out of the window 2's corner on both axes is far from
        // its arc: what lies beneath, the window 1, has the point.
        let server = stacked(&frames, (288.0, 138.0));
        assert_eq!(server.pointer_root(), Some(1));
        assert_eq!(server.band_at(288, 138), None);

        // Near the arc, still outside the frame, the window 2 has it.
        let server = stacked(&frames, (296.0, 146.0));
        assert_eq!(server.band_at(296, 146), Some((2, LEFT | TOP)));
    }

    #[test]
    fn the_area_gives_way_to_a_window_that_lies_above_it() {
        // The window 3 lies over the window 2 and covers the point 5
        // pixels left of the window 2's edge: the window 3's body has it.
        let frames = [
            (1, rect(100, 100)),
            (2, rect(300, 150)),
            (3, rect(250, 200)),
        ];
        let server = stacked(&frames, (295.0, 250.0));
        assert_eq!(server.pointer_root(), Some(3));
        assert_eq!(server.band_at(295, 250), None);
    }

    #[test]
    fn only_the_layers_below_the_windows_leave_the_band_free() {
        assert!(is_below_the_windows(0));
        assert!(is_below_the_windows(1));
        assert!(!is_below_the_windows(2));
        assert!(!is_below_the_windows(3));
    }

    /// A server with the windows of `held`, which hold the cells that go with
    /// them in one group of Quarters, fitted, and the pointer
    /// moved to `point`.
    fn tiled(held: &[(SurfaceId, super::super::grid::Cells)], point: (f64, f64)) -> Server {
        use super::super::grid::Kind;
        use super::super::tiles::Slot;
        let mut server = Server::new();
        server.set_screen((1280, 800));
        for &(id, _) in held {
            toplevel(&mut server, id, 10 + id, (400, 300));
            let xdg = XdgState::windowed(None, false);
            server.surfaces.get_mut(&id).unwrap().xdg = Some(xdg);
        }
        let area = server.work_area();
        let group = server.windows.tiles.create(Grid::new(Kind::Quarters, area));
        for &(id, cells) in held {
            let slot = Slot { group, cells };
            server.windows.tiles.put(slot, id);
            server.with_window(id, |w| w.place.tile(slot, w.frame));
            server.fit_to_slot(id);
        }
        server.pointer_motion(point.0, point.1, 1);
        server
    }

    fn area(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn frame_of(server: &Server, id: SurfaceId) -> Rect {
        server
            .windows()
            .into_iter()
            .find(|w| w.surface == id)
            .unwrap()
            .frame
    }

    fn slot_of(server: &Server, id: SurfaceId) -> Option<super::super::tiles::Slot> {
        server.with_window(id, |w| w.place.slot()).flatten()
    }

    fn drag(server: &mut Server, to: (f64, f64)) {
        server.pointer_button(BTN_LEFT, true, 2);
        server.pointer_motion(to.0, to.1, 3);
        server.pointer_button(BTN_LEFT, false, 4);
    }

    #[test]
    fn an_edge_resize_of_a_tiled_window_moves_the_line_and_keeps_the_slot() {
        use super::super::solve::cell;
        // The right edge of the left half, which has no handle: nothing is
        // on its other side.
        let mut server = tiled(&[(1, cell::LEFT)], (640.0, 400.0));
        let slot = slot_of(&server, 1);
        drag(&mut server, (740.0, 400.0));
        assert_eq!(frame_of(&server, 1), area(6, 6, 731, 788));
        assert_eq!(slot_of(&server, 1), slot);
        assert_eq!(server.windows.tiles.count(), 1);
        // The line stays where it was put for a window that joins later.
        let grid = server.windows.tiles.grid(slot.unwrap().group).unwrap();
        assert_eq!(grid.column_spans(server.work_area())[0].1, 731);
    }

    #[test]
    fn a_super_arrow_during_a_tiled_resize_ends_it_and_the_new_grid_stays() {
        use super::super::grid::Kind;
        use super::super::solve::cell;
        let mut server = tiled(&[(1, cell::LEFT)], (640.0, 400.0));
        let slot = slot_of(&server, 1).unwrap();
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.resizing().is_some());

        // Super and Left turn the lone window's Quarters group into Thirds.
        server.keyboard_key(125, true, 0, Default::default());
        server.keyboard_key(105, true, 0, Default::default());
        // The release of the arrow commits the intent (MIKSPEC-0110.R22).
        server.keyboard_key(105, false, 0, Default::default());
        let thirds = server.windows.tiles.grid(slot.group).unwrap();
        assert_eq!(thirds.kind, Kind::Thirds);
        let held = slot_of(&server, 1).unwrap();

        server.pointer_motion(740.0, 400.0, 3);
        assert_eq!(server.windows.tiles.grid(slot.group), Some(thirds));
        assert_eq!(slot_of(&server, 1), Some(held));
        server.pointer_button(BTN_LEFT, false, 4);
        assert_eq!(server.windows.tiles.grid(slot.group), Some(thirds));
    }

    #[test]
    fn a_keyboard_line_move_during_a_tiled_resize_is_not_undone_by_the_next_motion() {
        use super::super::solve::cell;
        let mut server = tiled(&[(1, cell::LEFT)], (640.0, 400.0));
        let slot = slot_of(&server, 1).unwrap();
        let width = |server: &Server| {
            let grid = server.windows.tiles.grid(slot.group).unwrap();
            grid.column_spans(server.work_area())[0].1
        };
        server.focus_keyboard(Some(1));
        server.pointer_button(BTN_LEFT, true, 2);
        server.pointer_motion(660.0, 400.0, 3);
        let before = width(&server);

        // Super, Shift and Right move the line by 12 pixels.
        for k in [125, 42, 106] {
            server.keyboard_key(k, true, 0, Default::default());
        }
        for k in [106, 42, 125] {
            server.keyboard_key(k, false, 0, Default::default());
        }
        assert_eq!(width(&server), before + 12);

        // The next motion moves the line on by the pointer's step only.
        server.pointer_motion(665.0, 400.0, 4);
        assert_eq!(width(&server), before + 12 + 5);
        server.pointer_button(BTN_LEFT, false, 5);
    }

    #[test]
    fn a_super_secondary_press_on_a_fullscreen_window_does_not_raise_it() {
        use super::super::solve::cell;
        let mut server = tiled(&[(1, cell::UL), (2, cell::UR)], (300.0, 300.0));
        server
            .surfaces
            .get_mut(&1)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .fullscreen = true;
        let order = |server: &Server| -> Vec<SurfaceId> {
            server.windows().iter().map(|w| w.surface).collect()
        };
        let before = order(&server);
        assert_eq!(before.last(), Some(&2));
        server.keyboard_key(125, true, 0, Default::default());
        server.pointer_button(super::super::grabs::BTN_RIGHT, true, 2);
        assert_eq!(order(&server), before);
        assert!(server.pointer.resizing().is_none());
        server.pointer_button(super::super::grabs::BTN_RIGHT, false, 3);
    }

    #[test]
    fn a_corner_resize_moves_both_lines() {
        use super::super::solve::cell;
        let mut server = tiled(&[(1, cell::UL)], (640.0, 400.0));
        let slot = slot_of(&server, 1);
        drag(&mut server, (690.0, 440.0));
        assert_eq!(frame_of(&server, 1), area(6, 6, 681, 431));
        assert_eq!(slot_of(&server, 1), slot);
    }

    #[test]
    fn a_corner_resize_beats_the_areas_of_two_handles_that_overlap_there() {
        use super::super::solve::cell;
        let held = [(1, cell::UL), (2, cell::UR), (3, cell::LL), (4, cell::LR)];
        // The corner of the window 1 is 6 pixels from the point, which is in
        // the areas of both handles.
        let mut server = tiled(&held, (631.0, 391.0));
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.handle().is_none());
        assert!(server.pointer.resizing().is_some());
        server.pointer_motion(651.0, 411.0, 3);
        server.pointer_button(BTN_LEFT, false, 4);
        assert_eq!(frame_of(&server, 1), area(6, 6, 651, 411));
        assert_eq!(frame_of(&server, 2).x, 663);
        assert_eq!(frame_of(&server, 3).y, 423);
        assert_eq!(server.windows.tiles.count(), 1);
    }

    #[test]
    fn an_edge_of_the_bounds_has_no_line_and_the_resize_is_rejected() {
        use super::super::solve::cell;
        let mut server = tiled(&[(1, cell::LEFT)], (9.0, 400.0));
        let before = frame_of(&server, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.resizing().is_none());
        server.pointer_motion(100.0, 400.0, 3);
        server.pointer_button(BTN_LEFT, false, 4);
        assert_eq!(frame_of(&server, 1), before);
        assert!(slot_of(&server, 1).is_some());
    }

    #[test]
    fn a_resize_that_cannot_move_a_line_changes_nothing() {
        use super::super::solve::cell;
        let mut server = tiled(&[(1, cell::LEFT)], (640.0, 400.0));
        server
            .surfaces
            .get_mut(&1)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .min_size = (631, 0);
        let before = frame_of(&server, 1);
        let slot = slot_of(&server, 1);
        drag(&mut server, (590.0, 400.0));
        assert_eq!(frame_of(&server, 1), before);
        assert_eq!(slot_of(&server, 1), slot);
    }

    #[test]
    fn a_resize_stops_where_a_window_keeps_its_size_limits() {
        use super::super::solve::cell;
        // The window 2 is in the lower right quarter: no handle lies along
        // the right edge of the window 1 in the upper left one.
        let mut server = tiled(&[(1, cell::UL), (2, cell::LR)], (640.0, 200.0));
        server
            .surfaces
            .get_mut(&2)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .min_size = (600, 0);
        drag(&mut server, (740.0, 200.0));
        // The window 2 stops at 600 wide: 31 pixels from where it was.
        assert_eq!(frame_of(&server, 1).width, 662);
        assert_eq!(frame_of(&server, 2).width, 600);

        let mut server = tiled(&[(1, cell::LEFT)], (640.0, 400.0));
        server
            .surfaces
            .get_mut(&1)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .max_size = (700, 0);
        drag(&mut server, (940.0, 400.0));
        assert_eq!(frame_of(&server, 1).width, 700);
    }

    #[test]
    fn a_press_and_a_release_without_a_movement_change_nothing_for_a_tiled_window() {
        use super::super::solve::cell;
        let mut server = tiled(&[(1, cell::LEFT)], (640.0, 400.0));
        let before = frame_of(&server, 1);
        let slot = slot_of(&server, 1);
        server.pointer_button(BTN_LEFT, true, 2);
        assert!(server.pointer.resizing().is_some());
        server.pointer_button(BTN_LEFT, false, 3);
        assert_eq!(frame_of(&server, 1), before);
        assert_eq!(slot_of(&server, 1), slot);
        assert_eq!(server.windows.tiles.count(), 1);
    }

    #[test]
    fn the_windows_beside_a_moved_line_are_resized_with_it() {
        use super::super::solve::cell;
        let mut server = tiled(&[(1, cell::UL), (2, cell::LR)], (640.0, 200.0));
        server.pointer_button(BTN_LEFT, true, 2);
        server.pointer_motion(690.0, 200.0, 3);
        let resizing = |server: &Server, id| server.surfaces[&id].xdg.as_ref().unwrap().resizing;
        assert!(resizing(&server, 1) && resizing(&server, 2));
        assert_eq!(frame_of(&server, 2).x, 693);
        server.pointer_button(BTN_LEFT, false, 4);
        assert!(!resizing(&server, 1) && !resizing(&server, 2));
    }

    #[test]
    fn super_and_the_secondary_button_move_the_lines_of_the_nearest_corner() {
        use super::super::solve::cell;
        let mut server = tiled(&[(1, cell::UL)], (600.0, 350.0));
        let slot = slot_of(&server, 1);
        server.keyboard_key(125, true, 0, Default::default());
        server.pointer_button(super::super::grabs::BTN_RIGHT, true, 2);
        assert!(server.pointer.resizing().is_some());
        server.pointer_motion(650.0, 390.0, 3);
        server.pointer_button(super::super::grabs::BTN_RIGHT, false, 4);
        assert_eq!(frame_of(&server, 1), area(6, 6, 681, 431));
        assert_eq!(slot_of(&server, 1), slot);
    }

    #[test]
    fn a_rejected_resize_with_super_and_the_secondary_button_does_not_raise_the_window() {
        use super::super::solve::cell;
        // The window 1 holds the top half, and the pointer is by its top
        // left corner, whose two edges are edges of the bounds.
        let mut server = tiled(&[(1, cell::TOP), (2, cell::LR)], (100.0, 100.0));
        let order = |server: &Server| -> Vec<_> {
            server.windows().into_iter().map(|w| w.surface).collect()
        };
        assert_eq!(order(&server), vec![1, 2]);

        server.keyboard_key(125, true, 0, Default::default());
        server.pointer_button(super::super::grabs::BTN_RIGHT, true, 2);
        assert!(server.pointer.resizing().is_none());
        assert_eq!(order(&server), vec![1, 2]);
        server.pointer_button(super::super::grabs::BTN_RIGHT, false, 3);
    }
}
