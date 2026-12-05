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
use super::seat::Grab;
use super::{ClientId, Rect, Role, Server, SurfaceId};

/// A window that the pointer resizes: the frame it had, the pointer's
/// place, the edges that move and the button that holds the resize.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Resize {
    pub surface: SurfaceId,
    pub edges: u32,
    pub frame: Rect,
    pub pointer: (i32, i32),
    pub button: u32,
    /// The size that the client was last asked for.
    pub asked: (i32, i32),
    /// The slot that the window held at the press, which it keeps until the
    /// first movement that changes its frame (MIKSPEC-0074.R63).
    pub held: Option<super::tiles::Slot>,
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

        // A window that holds a slot keeps it until the first movement that
        // changes its frame (MIKSPEC-0074.R63).
        let held = self.with_window(surface, |w| w.place.slot()).flatten();

        self.pointer.grab = Some(Grab::Resize(Resize {
            surface,
            edges,
            frame: window.frame,
            pointer: (self.pointer.x as i32, self.pointer.y as i32),
            button,
            asked: (window.frame.width, window.frame.height),
            held,
        }));

        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.resizing = true;
        }
        self.leave_pointer_focus();
    }

    /// The window of `surface` leaves its slot and its group because a resize
    /// changed its frame, keeping the frame that it has. The slot is emptied
    /// in the same step as the placement is cleared: the window layer puts a
    /// window that is away from its slot back at its old place whenever it
    /// looks.
    fn leave_slot_by_resize(&mut self, surface: SurfaceId) {
        let slot = self
            .with_window(surface, |w| {
                let slot = w.place.slot();
                if slot.is_some() {
                    w.place.reset();
                }
                slot
            })
            .flatten();
        if let Some(slot) = slot {
            self.windows.tiles.vacate(slot);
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
        let (min, max) = surface
            .xdg
            .as_ref()
            .map_or(((0, 0), (0, 0)), |x| (x.min_size, x.max_size));
        let delta = (
            self.pointer.x as i32 - resize.pointer.0,
            self.pointer.y as i32 - resize.pointer.1,
        );

        let mut frame = resize_frame(resize.frame, resize.edges, delta, min, max);
        // The top edge stays in the work area (MIKSPEC-0074.R8).
        let top = self.work_area().y;
        if frame.y < top {
            let cut = i64::from(top) - i64::from(frame.y);
            frame.height = (i64::from(frame.height) - cut).clamp(1, i64::from(i32::MAX)) as i32;
            frame.y = top;
        }
        if resize.held.is_some() && frame != resize.frame {
            self.leave_slot_by_resize(resize.surface);
            if let Some(Grab::Resize(r)) = self.pointer.grab.as_mut() {
                r.held = None;
            }
        }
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
            self.raise(surface);
            let edges = nearest_corner(window.frame, at);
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
}
