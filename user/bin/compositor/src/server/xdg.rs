//! `xdg_wm_base`, `xdg_positioner`, `xdg_surface` and `xdg_toplevel`:
//! surfaces with the toplevel role, the state that their client asks for,
//! and the configure events that the client acknowledges before it may
//! commit a buffer. Popups are not served yet.

use super::probe::Case;
use super::{ProtocolError, Request, Resource, Role, Server, SurfaceId};
use crate::wayland::protocols::{
    wl_surface, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
};
use crate::wayland::wire::{Arg, DecodeError, ObjectId};
use std::cell::Cell;

/// The state of a surface's xdg_surface and of its toplevel.
#[derive(Debug, Default)]
pub struct XdgState {
    /// The xdg_surface object, and the xdg_toplevel object once it has one.
    pub object: ObjectId,
    pub toplevel: Option<ObjectId>,
    /// The serials of the configure events that the client has not yet
    /// acknowledged, oldest first.
    pub(super) sent: Vec<u32>,

    /// Whether the client acknowledged a configure event, and so may
    /// commit a buffer.
    pub configured: bool,
    /// Whether the initial commit was made, after which every change of
    /// the toplevel's state is configured.
    pub(super) initialized: bool,
    pub title: String,
    pub app_id: String,

    pub fullscreen: bool,
    pub maximized: bool,
    /// Whether the window was maximized when it became fullscreen, recorded
    /// for the end of the fullscreen state (MIKSPEC-0074.R67).
    pub(super) fullscreen_from_maximized: bool,
    /// The size that the last configure of a fullscreen toplevel gave, and
    /// whether a buffer of that size has come, or the wait for one has
    /// ended, and since when a buffer of another size is there: the
    /// toplevel is not shown before (MIKSPEC-0074.R58).
    pub(super) fullscreen_size: Option<(i32, i32)>,
    pub(super) sized: Cell<bool>,

    pub(super) mismatch_since: Cell<Option<u64>>,
    pub min_size: (i32, i32),
    pub max_size: (i32, i32),
    pub geometry: Option<super::Rect>,
    /// The surface of the toplevel that this one is a child of, and
    /// whether the toplevel is minimized.
    pub parent: Option<SurfaceId>,
    pub minimized: bool,

    /// Whether the pointer resizes the window, the size that a resize
    /// asks of the client, the serial of the configure with a size that the
    /// client has not answered with a commit yet and whether it
    /// acknowledged it, and the latest size asked since (MIKSPEC-0074.R30).
    pub resizing: bool,
    /// The last `set_maximized` (true) or `unset_maximized` (false) that came
    /// while the user moved or resized the window, which waits for the end of
    /// it (`holdmax`), and whether the window was restored from maximized at
    /// the start of that move or resize.
    pub(super) held_maximize: Option<bool>,
    pub(super) restored_for_grab: bool,
    /// Whether a new size limit waits for the end of the grab that holds the
    /// window, or for the window to be restored from minimized, to fit it to
    /// its slot.
    pub(super) refit_held: bool,
    /// The buttons object of the window, whether it ever had one, which
    /// takes away its title bar (MIKSPEC-0074.R57), and whether a buffer
    /// was ever committed for it (MIKSPEC-0076.R35).
    pub buttons: Option<super::window_buttons::Buttons>,
    pub had_buttons: bool,
    pub had_buffer: bool,
    pub(super) outstanding: Option<u32>,
    pub(super) acked: bool,
    pub(super) latest: Option<(i32, i32)>,
    /// The probe that asks the client for its own size, while one goes on
    /// (MIKSPEC-0074.R70).
    pub(super) probe: Option<super::probe::Probe>,
    /// The size that the client chose for the rule that is done now, or
    /// `Some(None)` when it chose none in time: the fallback size.
    pub(super) free_size: Option<Option<(i32, i32)>>,
}

#[cfg(test)]
impl XdgState {
    /// The state of a toplevel that has `parent` and may be minimized, for
    /// the tests of the window layer.
    pub(super) fn windowed(parent: Option<SurfaceId>, minimized: bool) -> XdgState {
        XdgState {
            parent,
            minimized,
            ..XdgState::default()
        }
    }
}

impl Server {
    pub(super) fn xdg_request(
        &mut self,
        request: Request,
        resource: Resource,
        args: Vec<Arg>,
    ) -> Result<(), ProtocolError> {
        let decoded =
            |e: DecodeError| ProtocolError::invalid_method(request.object, format!("{e:?}"));

        match resource {
            Resource::WmBase => self.wm_base(
                request,
                xdg_wm_base::Request::decode(request.opcode, args).map_err(decoded)?,
            ),
            Resource::Positioner => self.positioner_request(request, args),
            Resource::XdgSurface(id) => self.xdg_surface(
                request,
                id,
                xdg_surface::Request::decode(request.opcode, args).map_err(decoded)?,
            ),

            Resource::Toplevel(id) => self.toplevel(
                request,
                id,
                xdg_toplevel::Request::decode(request.opcode, args).map_err(decoded)?,
            ),
            _ => unreachable!("xdg_request handles xdg-shell"),
        }
    }

    fn wm_base(
        &mut self,
        request: Request,
        decoded: xdg_wm_base::Request,
    ) -> Result<(), ProtocolError> {
        match decoded {
            xdg_wm_base::Request::Destroy => self.client_mut(request).destroy(request.object),

            xdg_wm_base::Request::CreatePositioner { id } => {
                let c = self.client_mut(request);
                c.create(
                    id,
                    &xdg_positioner::INTERFACE,
                    request.version,
                    Resource::Positioner,
                )?;
                self.new_positioner(request.client, id.0);
            }

            xdg_wm_base::Request::GetXdgSurface { id, surface } => {
                let c = self.client_mut(request);
                let Resource::Surface(surface_id) =
                    c.resource(request.object, surface, &wl_surface::INTERFACE)?
                else {
                    unreachable!("surfaces are wl_surface objects");
                };

                let role_error = |message: &str| {
                    ProtocolError::new(request.object, xdg_wm_base::error::ROLE, message)
                };
                let s = self.surface_mut(surface_id)?;
                if s.role != Role::None || s.xdg.is_some() {
                    return Err(role_error("the surface has a role"));
                }
                let waits = !s.waiting.is_empty();

                if s.current.buffer.is_some() || s.pending.buffer.is_some() || waits {
                    return Err(ProtocolError::new(
                        request.object,
                        xdg_wm_base::error::INVALID_SURFACE_STATE,
                        "the surface has a buffer",
                    ));
                }
                s.xdg = Some(XdgState {
                    object: id.0,
                    ..XdgState::default()
                });

                let c = self.client_mut(request);
                c.create(
                    id,
                    &xdg_surface::INTERFACE,
                    request.version,
                    Resource::XdgSurface(surface_id),
                )?;
            }

            xdg_wm_base::Request::Pong { .. } => {}
        }
        Ok(())
    }

    fn xdg_surface(
        &mut self,
        request: Request,
        id: SurfaceId,
        decoded: xdg_surface::Request,
    ) -> Result<(), ProtocolError> {
        let error = |code, message: &str| ProtocolError::new(request.object, code, message);
        let xdg = self.xdg_mut(id)?;

        match decoded {
            xdg_surface::Request::Destroy => {
                if xdg.toplevel.is_some() {
                    return Err(error(
                        xdg_surface::error::DEFUNCT_ROLE_OBJECT,
                        "the toplevel lives",
                    ));
                }
                self.surface_mut(id)?.xdg = None;
                self.client_mut(request).destroy(request.object);
            }

            xdg_surface::Request::GetToplevel { id: toplevel } => {
                if xdg.toplevel.is_some() {
                    return Err(error(
                        xdg_surface::error::ALREADY_CONSTRUCTED,
                        "a toplevel already",
                    ));
                }
                xdg.toplevel = Some(toplevel.0);

                self.surface_mut(id)?.role = Role::Toplevel;
                let c = self.client_mut(request);
                c.create(
                    toplevel,
                    &xdg_toplevel::INTERFACE,
                    request.version,
                    Resource::Toplevel(id),
                )?;
            }

            xdg_surface::Request::GetPopup {
                id: popup,
                parent,

                positioner,
            } => {
                if xdg.toplevel.is_some() || self.popups.popups.contains_key(&id) {
                    return Err(error(
                        xdg_surface::error::ALREADY_CONSTRUCTED,
                        "a role already",
                    ));
                }
                self.get_popup(request, id, popup, parent, positioner)?;
            }

            xdg_surface::Request::SetWindowGeometry {
                x,
                y,
                width,
                height,
            } => {
                if width <= 0 || height <= 0 {
                    return Err(error(xdg_surface::error::INVALID_SIZE, "an empty geometry"));
                }

                xdg.geometry = Some(super::Rect {
                    x,
                    y,
                    width,
                    height,
                });
            }

            xdg_surface::Request::AckConfigure { serial } => {
                let Some(at) = xdg.sent.iter().position(|&s| s == serial) else {
                    return Err(error(
                        xdg_surface::error::INVALID_SERIAL,
                        "no such configure",
                    ));
                };
                xdg.sent.drain(..=at);

                xdg.configured = true;
                if xdg.outstanding.is_some_and(|o| serial >= o) {
                    xdg.acked = true;
                }
                if let Some(probe) = xdg.probe.as_mut() {
                    probe.acknowledge(serial);
                }
            }
        }
        Ok(())
    }

    pub(super) fn xdg_mut(&mut self, id: SurfaceId) -> Result<&mut XdgState, ProtocolError> {
        self.surface_mut(id)?
            .xdg
            .as_mut()
            .ok_or_else(|| ProtocolError::invalid_object("a destroyed xdg_surface"))
    }

    fn toplevel(
        &mut self,
        request: Request,
        id: SurfaceId,
        decoded: xdg_toplevel::Request,
    ) -> Result<(), ProtocolError> {
        let error = |message: &str| {
            ProtocolError::new(request.object, xdg_toplevel::error::INVALID_SIZE, message)
        };
        let invalid_parent = |message: &str| {
            ProtocolError::new(request.object, xdg_toplevel::error::INVALID_PARENT, message)
        };

        if let xdg_toplevel::Request::SetParent { parent } = decoded {
            let parent = match parent {
                None => None,

                Some(object) => {
                    match self
                        .client_mut(request)
                        .objects
                        .get(&object)
                        .map(|o| o.resource)
                    {
                        Some(Resource::Toplevel(surface)) => Some(surface),
                        _ => return Err(invalid_parent("a parent that is not a toplevel")),
                    }
                }
            };

            // A parent that has this toplevel among its ancestors would
            // make a ring.
            let mut ancestor = parent;
            while let Some(a) = ancestor {
                if a == id {
                    return Err(invalid_parent("a parent that is a descendant"));
                }
                ancestor = self.surfaces.get(&a).and_then(|s| s.xdg.as_ref()?.parent);
            }
            self.xdg_mut(id)?.parent = parent;
            return Ok(());
        }

        if let xdg_toplevel::Request::Move { serial, .. } = decoded {
            self.request_move(request.client, id, serial);
            return Ok(());
        }

        if let xdg_toplevel::Request::Resize { serial, edges, .. } = decoded {
            if !super::resize::valid_edges(edges) {
                return Err(ProtocolError::new(
                    request.object,
                    xdg_toplevel::error::INVALID_RESIZE_EDGE,
                    "an edge that xdg_toplevel does not name",
                ));
            }

            self.request_resize(request.client, id, serial, edges);
            return Ok(());
        }
        if let xdg_toplevel::Request::SetMinimized = decoded {
            self.set_minimized(id, true);
            return Ok(());
        }
        // Every window is made fullscreen and ended as fullscreen by its
        // requests (MIKSPEC-0074.R67).
        if let xdg_toplevel::Request::SetFullscreen { .. }
        | xdg_toplevel::Request::UnsetFullscreen = decoded
        {
            self.xdg_mut(id)?;
            let set = matches!(decoded, xdg_toplevel::Request::SetFullscreen { .. });
            self.fullscreen_by_request(id, set);
            return Ok(());
        }
        // Every window maximizes and restores as its own button does, also
        // a window that never had the buttons object (MIKSPEC-0074.R57).
        if let xdg_toplevel::Request::SetMaximized | xdg_toplevel::Request::UnsetMaximized = decoded
        {
            self.xdg_mut(id)?;
            let set = matches!(decoded, xdg_toplevel::Request::SetMaximized);
            self.maximize_requested(id, set);
            return Ok(());
        }
        let xdg = self.xdg_mut(id)?;

        match decoded {
            xdg_toplevel::Request::Destroy => {
                xdg.toplevel = None;
                xdg.probe = None;
                xdg.held_maximize = None;
                self.client_mut(request).destroy(request.object);
                return Ok(());
            }
            xdg_toplevel::Request::SetTitle { title } => xdg.title = title,

            xdg_toplevel::Request::SetAppId { app_id } => xdg.app_id = app_id,
            xdg_toplevel::Request::SetMaxSize { width, height } => {
                if width < 0 || height < 0 {
                    return Err(error("a negative maximum size"));
                }
                self.set_size_limit(id, false, (width, height));
            }

            xdg_toplevel::Request::SetMinSize { width, height } => {
                if width < 0 || height < 0 {
                    return Err(error("a negative minimum size"));
                }
                self.set_size_limit(id, true, (width, height));
            }
            xdg_toplevel::Request::SetMaximized => unreachable!("handled before"),
            xdg_toplevel::Request::UnsetMaximized => unreachable!("handled before"),

            xdg_toplevel::Request::SetFullscreen { .. } => unreachable!("handled before"),
            xdg_toplevel::Request::UnsetFullscreen => unreachable!("handled before"),

            xdg_toplevel::Request::SetMinimized => unreachable!("handled before"),
            xdg_toplevel::Request::SetParent { .. } => unreachable!("handled before"),
            // Menus and resizes come with the rest of window management.
            xdg_toplevel::Request::Move { .. } => unreachable!("handled before"),
            xdg_toplevel::Request::Resize { .. } => unreachable!("handled before"),
            xdg_toplevel::Request::ShowWindowMenu { .. } => {}
        }

        Ok(())
    }

    /// Stores the minimum size, or the maximum size when `min` is false, of
    /// the window `id` and fits it to its slot, or marks it for that when a
    /// grab holds it or it is minimized (MIKSPEC-0110.R2).
    pub(super) fn set_size_limit(&mut self, id: SurfaceId, min: bool, size: (i32, i32)) {
        let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) else {
            return;
        };
        if min {
            xdg.min_size = size;
        } else {
            xdg.max_size = size;
        }
        let minimized = xdg.minimized;
        if minimized || self.moved_or_resized(id) {
            if let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) {
                xdg.refit_held = true;
            }
            return;
        }
        self.fit_to_slot(id);
    }

    /// `set_maximized` or `unset_maximized` of a window: both are ignored
    /// while the window is fullscreen or minimized, `unset_maximized` also
    /// for a window that is not maximized, and a `set_maximized` before the
    /// window has a buffer makes it appear maximized (MIKSPEC-0074.R57).
    pub(super) fn maximize_by_request(&mut self, id: SurfaceId, set: bool) {
        let mapped = self.with_window(id, |_| ()).is_some();
        let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) else {
            return;
        };
        if xdg.fullscreen || xdg.minimized || (!set && !xdg.maximized) {
            return;
        }

        if set && !mapped {
            xdg.maximized = true;
            if xdg.initialized {
                self.configure_now(id, None);
            }
        } else if set && !self.maximize_fits(id) {
            // The state stays as it was, and the client is told so.
            self.configure_now(id, None);
        } else if set {
            self.maximize_window(id);
        } else {
            // A window that appeared maximized has no frame to go back to:
            // its client chooses its size.
            self.unmaximize_window(id);
        }
    }

    /// `set_fullscreen` or `unset_fullscreen` of a window: `set_fullscreen` is
    /// ignored while the window is minimized and records whether the window is
    /// maximized, once, while it stays fullscreen; `unset_fullscreen` is
    /// ignored for a window that is not fullscreen (MIKSPEC-0074.R67).
    pub(super) fn fullscreen_by_request(&mut self, id: SurfaceId, set: bool) {
        let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) else {
            return;
        };
        if !set {
            if xdg.fullscreen {
                self.leave_fullscreen(id);
            }
            return;
        }
        if xdg.minimized || xdg.fullscreen {
            return;
        }

        xdg.fullscreen_from_maximized = xdg.maximized;
        xdg.fullscreen = true;
        xdg.sized.set(false);
        xdg.mismatch_since.set(None);
        if xdg.initialized {
            self.configure_now(id, None);
        }
        self.forget_restore_probe(id);
    }

    /// Ends the fullscreen state of the window of `surface`: it gets the
    /// state recorded when it became fullscreen: its slot, with the frame of
    /// the slot and not maximized, when it holds one, and otherwise the
    /// maximized state, when it was maximized, or the frame that it had
    /// (MIKSPEC-0074.R67).
    pub(super) fn leave_fullscreen(&mut self, surface: SurfaceId) {
        let Some(xdg) = self.surfaces.get(&surface).and_then(|s| s.xdg.as_ref()) else {
            return;
        };
        let was_maximized = xdg.fullscreen_from_maximized;
        let limits = self.limits_of(surface);

        // The frame is read while the window is still fullscreen: the window
        // layer gives a window that is not fullscreen its old place and
        // forgets the frame whenever it looks.
        let slot = self.with_window(surface, |w| w.place.slot()).flatten();
        if slot.is_none() && !was_maximized && self.free_size_missing(surface) {
            self.start_probe(surface, Case::LeaveFullscreen);
            return;
        }
        let fallback = self.fallback_frame(surface);
        let before = if slot.is_none() && !was_maximized {
            self.take_restore(surface).or(fallback)
        } else {
            None
        };
        if let Some(xdg) = self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut()) {
            xdg.fullscreen = false;
            xdg.fullscreen_from_maximized = false;
            if slot.is_some() {
                xdg.maximized = false;
            }
        }

        let frame = slot.and_then(|s| self.slot_frame(s, limits)).or(before);
        match frame {
            Some(frame) => {
                self.set_frame(surface, frame);
                self.configure_now(surface, Some((frame.width, frame.height)));
            }
            None => self.configure_now(surface, None),
        }
    }

    /// Checks a commit of the surface `id` against its role.
    pub(super) fn check_commit(
        &mut self,
        request: Request,
        id: SurfaceId,
    ) -> Result<(), ProtocolError> {
        let orphan = self
            .popups
            .popups
            .get(&id)
            .is_some_and(|p| p.parent.is_none());

        let s = self.surface_mut(id)?;
        let Some(xdg) = &s.xdg else {
            return Ok(());
        };
        let error = |code, message: &str| ProtocolError::new(xdg.object, code, message);

        if xdg.toplevel.is_none() && s.role == Role::None {
            return Err(error(
                xdg_surface::error::NOT_CONSTRUCTED,
                "an xdg_surface without a role",
            ));
        }
        if !xdg.initialized && orphan {
            return Err(error(
                xdg_surface::error::NOT_CONSTRUCTED,
                "a popup without a parent at its first commit",
            ));
        }

        if s.pending.buffer.is_some() && !xdg.configured {
            return Err(error(
                xdg_surface::error::UNCONFIGURED_BUFFER,
                "a buffer before a configure",
            ));
        }
        let _ = request;
        Ok(())
    }

    /// Sends the first configure events of a toplevel after its initial
    /// commit.
    pub(super) fn committed(&mut self, client: super::ClientId, id: SurfaceId) {
        let Some(xdg) = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut()) else {
            return;
        };

        if xdg.toplevel.is_some() && !xdg.initialized {
            xdg.initialized = true;
            self.configure(client, id);
        } else if !xdg.initialized && self.popups.popups.contains_key(&id) {
            xdg.initialized = true;
            self.configure_popup(id);
        }
        self.probe_committed(id);
        self.resize_committed(id);
        self.buttons_committed(id);
    }

    /// Sends a toplevel's state to its client: the size, which is the
    /// screen's for a fullscreen toplevel, the work area's for a maximized
    /// one and otherwise the client's choice, and its states, and then the serial to acknowledge.
    pub(super) fn configure(&mut self, client: super::ClientId, id: SurfaceId) -> Option<u32> {
        self.configure_with(client, id, None)
    }

    /// As `configure`, asking the client for `size` unless the window is
    /// fullscreen or maximized.
    pub(super) fn configure_with(
        &mut self,
        client: super::ClientId,
        id: SurfaceId,
        size: Option<(i32, i32)>,
    ) -> Option<u32> {
        let serial = self.next_serial();

        let screen = self.screen;
        let area = self.work_area();
        let xdg = self.surfaces.get_mut(&id).and_then(|s| s.xdg.as_mut())?;
        let toplevel = xdg.toplevel?;
        let mut states = vec![xdg_toplevel::state::ACTIVATED];
        let (mut width, mut height) = (0, 0);

        xdg.fullscreen_size = None;
        if xdg.fullscreen {
            states.push(xdg_toplevel::state::FULLSCREEN);
            (width, height) = screen.unwrap_or((0, 0));
            xdg.fullscreen_size = (width > 0 && height > 0).then_some((width, height));
        } else if xdg.maximized {
            states.push(xdg_toplevel::state::MAXIMIZED);
            let frame = Server::maximized_frame(area, xdg.min_size);
            (width, height) = (frame.width, frame.height);
        } else if let Some(size) = size {
            (width, height) = size;
        }

        if xdg.resizing {
            states.push(xdg_toplevel::state::RESIZING);
        }

        xdg.sent.push(serial);
        let object = xdg.object;
        let states: Vec<u8> = states.iter().flat_map(|s| s.to_ne_bytes()).collect();
        let c = self
            .clients
            .get_mut(&client)
            .expect("a client with surfaces");
        xdg_toplevel::send_configure(&mut c.out, toplevel, width, height, &states);
        xdg_surface::send_configure(&mut c.out, object, serial);
        Some(serial)
    }

    /// Sends the probe of the toplevel `id`: a configure with no size, which
    /// has the states of the window except maximized, fullscreen and
    /// resizing, and says its serial (MIKSPEC-0074.R70).
    pub(super) fn configure_probe(&mut self, id: SurfaceId) -> Option<u32> {
        let serial = self.next_serial();
        let surface = self.surfaces.get_mut(&id)?;
        let client = surface.client;
        let xdg = surface.xdg.as_mut()?;
        let (toplevel, object) = (xdg.toplevel?, xdg.object);
        xdg.sent.push(serial);

        let states: Vec<u8> = [xdg_toplevel::state::ACTIVATED]
            .iter()
            .flat_map(|s| s.to_ne_bytes())
            .collect();
        let c = self.clients.get_mut(&client)?;
        xdg_toplevel::send_configure(&mut c.out, toplevel, 0, 0, &states);
        xdg_surface::send_configure(&mut c.out, object, serial);
        Some(serial)
    }
}

#[cfg(test)]
mod tests {
    use super::super::panel::Edge;
    use super::super::surface::tests::with_surface;
    use super::super::tests::TestClient;
    use super::*;
    use crate::wayland::protocols::{wl_display, wl_registry};
    use crate::wayland::wire::NewId;

    /// A client with a surface 4 that is the toplevel 7 of the xdg_surface
    /// 6, with xdg_wm_base bound as 5.
    fn with_toplevel(server: &mut Server) -> TestClient {
        let client = with_surface(server);
        client.bind(server, 2, &xdg_wm_base::INTERFACE, 5);

        client.send(
            server,
            5,
            2,
            vec![Arg::NewId(NewId(6)), Arg::Object(Some(4))],
        );
        client.send(server, 6, 1, vec![Arg::NewId(NewId(7))]);
        client
    }

    fn events(client: &TestClient, server: &mut Server) -> Vec<(ObjectId, u16, Vec<Arg>)> {
        client.events(server, &|id| match id {
            1 => &wl_display::EVENTS,
            2 => &wl_registry::EVENTS,
            6 => &xdg_surface::EVENTS,
            _ => &xdg_toplevel::EVENTS,
        })
    }

    #[test]
    fn configures_a_toplevel_after_its_initial_commit() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 7, 11, vec![Arg::Object(None)]);
        events(&client, &mut server);
        client.send(&mut server, 4, 6, vec![]);
        let sent = events(&client, &mut server);
        let states: Vec<u8> = [4u32, 2].iter().flat_map(|s| s.to_ne_bytes()).collect();

        assert_eq!(
            sent[0],
            (
                7,
                0,
                vec![Arg::Int(1280), Arg::Int(800), Arg::Array(states)]
            )
        );

        let Arg::Uint(serial) = sent[1].2[0] else {
            panic!("{sent:?}")
        };
        assert_eq!((sent[1].0, sent[1].1), (6, 0));
        client.send(&mut server, 6, 4, vec![Arg::Uint(serial)]);
        assert_eq!(client.error(&mut server), None);
        let surface = server.surfaces().next().unwrap().1;
        assert_eq!(surface.role, Role::Toplevel);
        assert!(surface.xdg.as_ref().unwrap().configured);
    }

    #[test]
    fn refuses_a_parent_that_is_no_toplevel_or_makes_a_ring() {
        let mut server = Server::new();
        let client = with_toplevel(&mut server);
        client.send(&mut server, 7, 1, vec![Arg::Object(Some(7))]);
        let invalid = xdg_toplevel::error::INVALID_PARENT;
        assert_eq!(client.error(&mut server), Some(invalid));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 7, 1, vec![Arg::Object(Some(6))]);
        assert_eq!(client.error(&mut server), Some(invalid));
    }

    #[test]
    fn refuses_a_parent_ring_of_two_toplevels() {
        let mut server = Server::new();
        let client = with_toplevel(&mut server);
        // A second toplevel, surface 8 with xdg_surface 9 and toplevel 10.
        client.send(&mut server, 3, 0, vec![Arg::NewId(NewId(8))]);
        client.send(
            &mut server,
            5,
            2,
            vec![Arg::NewId(NewId(9)), Arg::Object(Some(8))],
        );

        client.send(&mut server, 9, 1, vec![Arg::NewId(NewId(10))]);
        client.send(&mut server, 10, 1, vec![Arg::Object(Some(7))]);
        assert_eq!(client.error(&mut server), None);
        client.send(&mut server, 7, 1, vec![Arg::Object(Some(10))]);
        let invalid = xdg_toplevel::error::INVALID_PARENT;
        assert_eq!(client.error(&mut server), Some(invalid));
    }

    #[test]
    fn configures_a_maximized_toplevel_with_the_work_area() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        super::super::windows::tests::panel(&mut server, 90, Edge::Bottom, 48, true);
        let client = with_toplevel(&mut server);
        client.send(&mut server, 7, 9, vec![]);
        events(&client, &mut server);

        client.send(&mut server, 4, 6, vec![]);
        let sent = events(&client, &mut server);
        let states: Vec<u8> = [4u32, 1].iter().flat_map(|s| s.to_ne_bytes()).collect();
        assert!(matches!(
            &sent[0].2[..],
            [Arg::Int(1268), Arg::Int(740), Arg::Array(a)] if *a == states
        ));
    }

    #[test]
    fn a_new_screen_size_configures_a_fullscreen_toplevel_with_it() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 7, 11, vec![Arg::Object(None)]);
        events(&client, &mut server);
        client.send(&mut server, 4, 6, vec![]);
        let first = configures(&events(&client, &mut server));
        assert_eq!(first[0].0, (1280, 800));
        client.send(&mut server, 6, 4, vec![Arg::Uint(first[0].1)]);

        server.set_screen((1600, 900));
        let sent = configures(&events(&client, &mut server));
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, (1600, 900));
    }

    /// A fullscreen toplevel of a 1280 by 800 screen, configured and
    /// acknowledged, with a buffer of `size` committed.
    fn fullscreen_with_buffer(server: &mut Server, size: (u32, u32)) {
        server.screen = Some((1280, 800));
        let client = with_toplevel(server);
        client.send(server, 7, 11, vec![Arg::Object(None)]);
        events(&client, server);
        client.send(server, 4, 6, vec![]);
        let first = configures(&events(&client, server));
        client.send(server, 6, 4, vec![Arg::Uint(first[0].1)]);

        let surface = *server.surfaces().next().unwrap().0;
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);
        server.buffer_sizes.insert(99, size);
    }

    #[test]
    fn a_fullscreen_toplevel_waits_for_a_buffer_of_the_size_it_was_configured_with() {
        let mut server = Server::new();
        server.set_clock(1_000);
        fullscreen_with_buffer(&mut server, (1000, 600));

        // Its first buffer has another size: it is not shown yet.
        assert!(server.windows().is_empty());
        assert_eq!(server.next_size_wait_end(), Some(3_000));

        // A buffer of the configured size shows it at once.
        server.set_clock(1_500);
        server.buffer_sizes.insert(99, (1280, 800));
        assert_eq!(server.windows().len(), 1);
        assert_eq!(server.next_size_wait_end(), None);
    }

    #[test]
    fn a_fullscreen_toplevel_is_shown_when_the_wait_for_its_size_ends() {
        let mut server = Server::new();
        server.set_clock(1_000);
        fullscreen_with_buffer(&mut server, (1000, 600));
        assert!(server.windows().is_empty());

        server.set_clock(2_999);
        assert!(server.windows().is_empty());
        server.set_clock(3_000);
        assert_eq!(server.windows().len(), 1);
        // It stays, and a buffer of another size is shown stretched later.
        server.buffer_sizes.insert(99, (800, 500));
        assert_eq!(server.windows().len(), 1);
    }

    #[test]
    fn a_toplevel_that_is_not_fullscreen_is_shown_at_once() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 4, 6, vec![]);
        let first = configures(&events(&client, &mut server));
        client.send(&mut server, 6, 4, vec![Arg::Uint(first[0].1)]);
        let surface = *server.surfaces().next().unwrap().0;
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);
        server.buffer_sizes.insert(99, (300, 200));

        assert_eq!(server.windows().len(), 1);
    }

    /// A toplevel that asked to be maximized before its first buffer, on a
    /// 1280 by 800 screen, whose first configure it acknowledged, and that
    /// committed a buffer of the work area's size: it appeared maximized.
    fn maximized_with_buffer(server: &mut Server) -> (TestClient, SurfaceId) {
        server.screen = Some((1280, 800));
        let client = with_toplevel(server);
        client.send(server, 7, 9, vec![]);
        events(&client, server);
        client.send(server, 4, 6, vec![]);
        let first = configures(&events(&client, server));
        client.send(server, 6, 4, vec![Arg::Uint(first[0].1)]);

        let surface = *server.surfaces().next().unwrap().0;
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);
        server.buffer_sizes.insert(99, (1268, 788));
        assert_eq!(server.windows().len(), 1);
        (client, surface)
    }

    /// A commit of `surface` that attaches a buffer of `size`.
    fn commit_buffer(server: &mut Server, surface: SurfaceId, size: (u32, u32)) {
        let s = server.surfaces.get_mut(&surface).unwrap();
        s.current.buffer = Some(100);
        s.brought = Some(100);
        server.buffer_sizes.insert(100, size);
    }

    /// The serial of the probe that `events` hold, if they hold one.
    fn probe_in(events: &[(ObjectId, u16, Vec<Arg>)]) -> Option<u32> {
        let only_activated: Vec<u8> = [4u32].iter().flat_map(|s| s.to_ne_bytes()).collect();
        let probed = events.iter().any(|(object, opcode, args)| {
            (*object, *opcode) == (7, 0)
                && matches!(&args[..], [Arg::Int(0), Arg::Int(0), Arg::Array(a)] if *a == only_activated)
        });
        probed.then(|| configures(events)[0].1)
    }

    #[test]
    fn restoring_a_window_that_appeared_maximized_asks_its_client_for_a_size() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        let kept = server.windows()[0].frame;

        // The request to end the maximized state sends the probe and
        // changes nothing else, and a second one changes nothing at all
        // (MIKSPEC-0074.R70).
        client.send(&mut server, 7, 10, vec![]);
        let sent = events(&client, &mut server);
        let serial = probe_in(&sent).expect("a probe");
        client.send(&mut server, 7, 10, vec![]);
        assert!(events(&client, &mut server).is_empty());
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
        assert_eq!(server.windows()[0].frame, kept);

        // A commit without a buffer is no answer, and neither is one before
        // the acknowledgement.
        client.send(&mut server, 6, 4, vec![Arg::Uint(serial)]);
        server.surfaces.get_mut(&surface).unwrap().current.buffer = None;
        server.probe_committed(surface);
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().maximized);

        // A commit that attaches nothing keeps the old buffer and is no
        // answer either.
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);
        server.surfaces.get_mut(&surface).unwrap().brought = None;
        server.probe_committed(surface);
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().maximized);

        // The first commit with a buffer is the answer: the window is free
        // with the size of the buffer, and its client is told it.
        commit_buffer(&mut server, surface, (700, 500));
        server.probe_committed(surface);
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert!(!xdg.maximized && xdg.probe.is_none());
        let frame = server.windows()[0].frame;
        assert_eq!((frame.width, frame.height), (700, 500));
        let told = configures(&events(&client, &mut server));
        assert_eq!(told[0].0, (700, 500));
    }

    #[test]
    fn a_probe_that_is_not_answered_in_100_milliseconds_gives_the_fallback_size() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        client.send(&mut server, 7, 10, vec![]);
        assert!(probe_in(&events(&client, &mut server)).is_some());
        assert_eq!(server.next_probe_deadline(), Some(1_100));

        server.set_clock(1_099);
        server.expire_probes();
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().maximized);

        server.set_clock(1_100);
        server.expire_probes();
        assert!(!server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
        let frame = server.windows()[0].frame;
        assert_eq!((frame.width, frame.height), (853, 533));
        assert_eq!(server.next_probe_deadline(), None);
        let told = configures(&events(&client, &mut server));
        assert_eq!(told[0].0, (853, 533));

        // A late answer changes nothing.
        commit_buffer(&mut server, surface, (700, 500));
        server.probe_committed(surface);
        let frame = server.windows()[0].frame;
        assert_eq!((frame.width, frame.height), (853, 533));
    }

    #[test]
    fn a_probe_is_dropped_when_another_rule_changes_the_state_of_the_window() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        client.send(&mut server, 7, 10, vec![]);
        assert!(probe_in(&events(&client, &mut server)).is_some());

        // The window becomes fullscreen before the answer.
        server
            .surfaces
            .get_mut(&surface)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .fullscreen = true;
        server.set_clock(1_100);
        server.expire_probes();
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert!(xdg.probe.is_none() && xdg.maximized && xdg.fullscreen);
        assert_eq!(server.next_probe_deadline(), None);
    }

    #[test]
    fn a_probe_that_waits_for_a_commit_gives_the_fallback_size_after_100_milliseconds() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);

        // A configure that the client never answers is outstanding, so the
        // probe cannot go out: the 100 milliseconds run from the case
        // (MIKSPEC-0074.R70).
        server.configure_now(surface, None);
        events(&client, &mut server);
        client.send(&mut server, 7, 10, vec![]);
        assert!(probe_in(&events(&client, &mut server)).is_none());
        assert_eq!(server.next_probe_deadline(), Some(1_100));

        server.set_clock(1_100);
        server.expire_probes();
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert!(!xdg.maximized && xdg.probe.is_none());
        let frame = server.windows()[0].frame;
        assert_eq!((frame.width, frame.height), (853, 533));
        assert_eq!(server.next_probe_deadline(), None);
    }

    #[test]
    fn a_snapped_window_that_appeared_maximized_is_probed_when_torn() {
        use super::super::solve::{Want, cell};
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        server.snap_window(surface, Want::quarters(cell::LEFT));
        let snapped = configures(&events(&client, &mut server));
        client.send(
            &mut server,
            6,
            4,
            vec![Arg::Uint(snapped.last().unwrap().1)],
        );
        server.resize_committed(surface);
        let before = server.windows()[0].frame;
        assert_eq!((before.width, before.height), (631, 788));

        // The tear sends the probe and no other size, and the answer gives
        // the size with the pointer at the same relative place in both
        // directions (MIKSPEC-0074.R70).
        server.pointer_motion(300.0, 300.0, 1);
        server.start_move(surface, 0x110);
        server.pointer_motion(300.0, 420.0, 2);
        let sent = events(&client, &mut server);
        let serial = probe_in(&sent).expect("a probe");
        assert_eq!(configures(&sent).len(), 1);
        let fallback = server.windows()[0].frame;
        assert_eq!((fallback.width, fallback.height), (853, 533));

        client.send(&mut server, 6, 4, vec![Arg::Uint(serial)]);
        commit_buffer(&mut server, surface, (700, 500));
        server.probe_committed(surface);
        let frame = server.windows()[0].frame;
        assert_eq!((frame.width, frame.height), (700, 500));
        let (was, now) = (420 - fallback.y, 420 - frame.y);
        assert!((now * fallback.height - was * frame.height).abs() <= fallback.height);
    }

    #[test]
    fn a_commit_that_waits_for_an_acquire_point_answers_with_the_buffer_it_brought() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        client.send(&mut server, 7, 10, vec![]);
        let serial = probe_in(&events(&client, &mut server)).expect("a probe");
        client.send(&mut server, 6, 4, vec![Arg::Uint(serial)]);

        // The new buffer waits: the current one is still the maximized one,
        // and the answer is the size of the new one.
        let s = server.surfaces.get_mut(&surface).unwrap();
        s.brought = Some(100);
        server.buffer_sizes.insert(100, (700, 500));
        server.probe_committed(surface);
        let frame = server.windows()[0].frame;
        assert_eq!((frame.width, frame.height), (700, 500));
    }

    #[test]
    fn a_probe_that_would_go_out_after_its_wait_is_not_sent() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        server.configure_now(surface, None);
        let held = configures(&events(&client, &mut server));
        client.send(&mut server, 7, 10, vec![]);
        assert!(events(&client, &mut server).is_empty());

        // The client commits after the 100 milliseconds, before the frame
        // loop gave the probe up: the window gets the fallback size and the
        // client no probe.
        server.set_clock(1_150);
        client.send(&mut server, 6, 4, vec![Arg::Uint(held[0].1)]);
        server.resize_committed(surface);
        let sent = events(&client, &mut server);
        assert!(probe_in(&sent).is_none());
        assert_eq!(configures(&sent).last().unwrap().0, (853, 533));
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert!(!xdg.maximized && xdg.probe.is_none());
    }

    #[test]
    fn minimizing_a_window_ends_its_probe_and_tells_its_client_its_state() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        client.send(&mut server, 7, 10, vec![]);
        assert!(probe_in(&events(&client, &mut server)).is_some());

        server.set_minimized(surface, true);
        let told = events(&client, &mut server);
        assert!(!told.is_empty());
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert!(xdg.probe.is_none() && xdg.maximized);

        // Restoring it within the 100 milliseconds does not bring the probe
        // back, and nothing happens when they end.
        server.set_minimized(surface, false);
        server.set_clock(1_100);
        server.expire_probes();
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
    }

    #[test]
    fn a_move_that_starts_during_a_restore_tells_the_client_what_the_window_keeps() {
        use super::super::solve::{Want, cell};
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        server.snap_window(surface, Want::quarters(cell::LEFT));
        let snapped = configures(&events(&client, &mut server));
        client.send(
            &mut server,
            6,
            4,
            vec![Arg::Uint(snapped.last().unwrap().1)],
        );
        server.resize_committed(surface);

        // Super and R on the snapped window sends a probe.
        assert!(server.restore_window(surface));
        assert!(probe_in(&events(&client, &mut server)).is_some());

        // A move of the window drops it and gives the client the size of the
        // slot that the window keeps.
        server.pointer_motion(300.0, 300.0, 1);
        server.start_move(surface, 0x110);
        let told = configures(&events(&client, &mut server));
        assert_eq!(told.last().unwrap().0, (631, 788));
        assert!(
            server.surfaces[&surface]
                .xdg
                .as_ref()
                .unwrap()
                .probe
                .is_none()
        );
    }

    #[test]
    fn a_probe_ends_with_the_toplevel_of_its_window() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        client.send(&mut server, 7, 10, vec![]);
        assert!(probe_in(&events(&client, &mut server)).is_some());

        client.send(&mut server, 7, 0, vec![]);
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert!(xdg.probe.is_none());
        assert_eq!(server.next_probe_deadline(), None);
    }

    #[test]
    fn a_window_that_is_not_mapped_is_not_asked_for_a_size() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 7, 9, vec![]);
        events(&client, &mut server);
        client.send(&mut server, 4, 6, vec![]);
        let first = configures(&events(&client, &mut server));
        client.send(&mut server, 6, 4, vec![Arg::Uint(first[0].1)]);

        // It sets and unsets the maximized state before its first buffer:
        // the compositor leaves its size to it, as before, and sends no
        // probe.
        client.send(&mut server, 7, 10, vec![]);
        let sent = configures(&events(&client, &mut server));
        assert_eq!(sent[0].0, (0, 0));
        let surface = *server.surfaces().next().unwrap().0;
        assert!(
            server.surfaces[&surface]
                .xdg
                .as_ref()
                .unwrap()
                .probe
                .is_none()
        );
        assert_eq!(server.next_probe_deadline(), None);
    }

    #[test]
    fn a_probe_is_dropped_when_the_window_is_minimized() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        client.send(&mut server, 7, 10, vec![]);
        assert!(probe_in(&events(&client, &mut server)).is_some());

        server
            .surfaces
            .get_mut(&surface)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .minimized = true;
        server.set_clock(1_100);
        server.expire_probes();
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert!(xdg.probe.is_none() && xdg.maximized);
    }

    #[test]
    fn a_probe_of_a_restore_does_not_outlast_the_move_that_starts_after_it() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        client.send(&mut server, 7, 10, vec![]);
        let serial = probe_in(&events(&client, &mut server)).expect("a probe");

        // The move takes the fallback size at once and its own probe: the
        // answer to the first one is no answer to the move, and the window
        // is not restored a second time.
        server.pointer_motion(640.0, 20.0, 1);
        server.start_move(surface, 0x110);
        let frame = server.windows()[0].frame;
        assert_eq!((frame.width, frame.height), (853, 533));
        client.send(&mut server, 6, 4, vec![Arg::Uint(serial)]);
        commit_buffer(&mut server, surface, (700, 500));
        server.probe_committed(surface);
        let frame = server.windows()[0].frame;
        assert_eq!((frame.width, frame.height), (853, 533));
        assert!(server.pointer.moving().is_some());
    }

    /// The start of a move of the maximized window of `surface` with the
    /// pointer at its title bar: the window has the fallback frame, and the
    /// probe is sent once its client committed.
    fn moved_from_maximized(server: &mut Server, client: &TestClient, surface: SurfaceId) -> u32 {
        server.pointer_motion(640.0, 20.0, 1);
        server.start_move(surface, 0x110);
        let frame = server.windows()[0].frame;
        assert_eq!((frame.width, frame.height), (853, 533));

        // The probe goes out first, and the client is told no size until the
        // answer or the end of the wait (MIKSPEC-0074.R70).
        let sent = events(client, server);
        assert_eq!(configures(&sent).len(), 1);
        probe_in(&sent).expect("a probe")
    }

    #[test]
    fn the_answer_to_the_probe_of_a_move_is_ignored_when_the_window_became_fullscreen() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        let serial = moved_from_maximized(&mut server, &client, surface);
        let xdg = |server: &mut Server| {
            server
                .surfaces
                .get_mut(&surface)
                .and_then(|s| s.xdg.as_mut())
                .map(|x| (x.probe.is_some(), x.free_size))
        };
        server
            .surfaces
            .get_mut(&surface)
            .and_then(|s| s.xdg.as_mut())
            .unwrap()
            .fullscreen = true;
        assert!(server.probe_outgrown(surface));

        client.send(&mut server, 6, 4, vec![Arg::Uint(serial)]);
        commit_buffer(&mut server, surface, (700, 500));
        server.probe_committed(surface);
        assert_eq!(xdg(&mut server), Some((false, None)));
    }

    #[test]
    fn a_window_that_appeared_maximized_takes_the_size_that_is_answered_in_a_move() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        let serial = moved_from_maximized(&mut server, &client, surface);
        let before = server.windows()[0].frame;

        client.send(&mut server, 6, 4, vec![Arg::Uint(serial)]);
        commit_buffer(&mut server, surface, (700, 500));
        server.probe_committed(surface);

        // The pointer keeps its relative place along the width and its
        // distance from the top edge in this case (MIKSPEC-0074.R70).
        let frame = server.windows()[0].frame;
        assert_eq!((frame.width, frame.height), (700, 500));
        let (was, now) = (640 - before.x, 640 - frame.x);
        assert!((now * before.width - was * frame.width).abs() <= before.width);
        assert_eq!(20 - frame.y, 20 - before.y);
        assert!(
            server.surfaces[&surface]
                .xdg
                .as_ref()
                .unwrap()
                .probe
                .is_none()
        );
    }

    #[test]
    fn the_pointer_keeps_its_distance_from_the_top_of_a_frame_that_is_shorter() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);

        // The pointer is 20 pixels down a title bar; the answer is a frame
        // only 15 pixels high, so that the pointer is kept at its last row
        // (MIKSPEC-0074.R70).
        let serial = moved_from_maximized(&mut server, &client, surface);
        client.send(&mut server, 6, 4, vec![Arg::Uint(serial)]);
        commit_buffer(&mut server, surface, (700, 15));
        server.probe_committed(surface);
        let frame = server.windows()[0].frame;
        assert_eq!(frame.height, 15);
        assert_eq!(20 - frame.y, 14);
    }

    #[test]
    fn a_move_from_low_in_a_maximized_window_starts_with_the_pointer_in_its_frame() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (_client, surface) = maximized_with_buffer(&mut server);

        // The grab is 700 pixels down a frame of 788, below the first frame
        // of 533: the pointer is kept at its last row (MIKSPEC-0074.R70).
        server.pointer_motion(640.0, 700.0, 1);
        server.start_move(surface, 0x110);
        let frame = server.windows()[0].frame;
        assert_eq!(frame.height, 533);
        assert_eq!(700 - frame.y, 532);
        assert!(
            server
                .pointer
                .moving()
                .is_some_and(|m| m.surface == surface)
        );
    }

    #[test]
    fn the_fallback_for_a_snapped_window_goes_out_at_once_behind_an_outstanding_configure() {
        use super::super::solve::{Want, cell};
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        server.snap_window(surface, Want::quarters(cell::LEFT));
        let snapped = configures(&events(&client, &mut server));
        client.send(
            &mut server,
            6,
            4,
            vec![Arg::Uint(snapped.last().unwrap().1)],
        );
        server.resize_committed(surface);

        // Super and R on the window that appeared maximized, with a
        // configure that the client never answers outstanding, gives the
        // fallback size after the wait without waiting for a commit
        // (MIKSPEC-0074.R70).
        server.configure_now(surface, None);
        events(&client, &mut server);
        assert!(server.restore_window(surface));
        assert!(events(&client, &mut server).is_empty());
        server.set_clock(1_100);
        server.expire_probes();
        let told = configures(&events(&client, &mut server));
        assert_eq!(told.last().unwrap().0, (853, 533));
    }

    #[test]
    fn a_snap_ends_the_probe_of_a_restore_at_once() {
        use super::super::solve::{Want, cell};
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        client.send(&mut server, 7, 10, vec![]);
        assert!(probe_in(&events(&client, &mut server)).is_some());

        server.snap_window(surface, Want::quarters(cell::LEFT));
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert!(xdg.probe.is_none());
        assert_eq!(server.next_probe_deadline(), None);
    }

    #[test]
    fn a_move_that_ends_on_a_snap_target_before_the_answer_sends_one_configure() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        moved_from_maximized(&mut server, &client, surface);

        // The release snaps the window to the left: its frame is the one
        // that the end of the move gives, sent once and at once
        // (MIKSPEC-0074.R70).
        server.pointer_motion(0.0, 300.0, 3);
        assert!(server.end_move(0x110));
        let told = configures(&events(&client, &mut server));
        assert_eq!(told.len(), 1);
        assert_eq!(told[0].0, (631, 788));
        assert!(
            server.surfaces[&surface]
                .xdg
                .as_ref()
                .unwrap()
                .probe
                .is_none()
        );
    }

    #[test]
    fn a_move_that_ends_on_the_top_target_before_the_answer_sends_one_configure() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        moved_from_maximized(&mut server, &client, surface);

        // The release maximizes the window, whose configure goes out at once:
        // the end of the move sends no second one (MIKSPEC-0074.R70).
        server.pointer_motion(640.0, 0.0, 3);
        assert!(server.end_move(0x110));
        let told = configures(&events(&client, &mut server));
        assert_eq!(told.len(), 1);
        assert!(server.surfaces[&surface].xdg.as_ref().unwrap().maximized);
    }

    #[test]
    fn a_move_that_ends_in_the_open_tells_the_client_the_frame_after_a_commit_without_a_buffer() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        let serial = moved_from_maximized(&mut server, &client, surface);

        // The client acknowledges the probe and commits without attaching a
        // buffer: that is no answer, but it ends the outstanding configure.
        client.send(&mut server, 6, 4, vec![Arg::Uint(serial)]);
        let s = server.surfaces.get_mut(&surface).unwrap();
        s.current.buffer = Some(99);
        s.brought = None;
        server.probe_committed(surface);
        server.resize_committed(surface);
        assert!(events(&client, &mut server).is_empty());

        // The release in the middle of the screen sends no configure: the
        // end of the move does, once (MIKSPEC-0074.R70).
        server.pointer_motion(640.0, 400.0, 3);
        assert!(server.end_move(0x110));
        let told = configures(&events(&client, &mut server));
        assert_eq!(told.len(), 1);
        assert_eq!(told[0].0, (853, 533));
    }

    #[test]
    fn the_configure_of_the_answer_in_a_move_goes_out_when_the_client_commits() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        let serial = moved_from_maximized(&mut server, &client, surface);

        // The answer is a commit: the probe is still the outstanding
        // configure, so that the one for the answered size follows when the
        // commit has been handled, once (MIKSPEC-0074.R70).
        client.send(&mut server, 6, 4, vec![Arg::Uint(serial)]);
        commit_buffer(&mut server, surface, (700, 500));
        server.probe_committed(surface);
        server.resize_committed(surface);
        let told = configures(&events(&client, &mut server));
        assert_eq!(told.len(), 1);
        assert_eq!(told[0].0, (700, 500));
    }

    #[test]
    fn a_move_that_ends_before_the_answer_tells_the_client_the_frame_and_ignores_it() {
        let mut server = Server::new();
        server.set_clock(1_000);
        let (client, surface) = maximized_with_buffer(&mut server);
        let serial = moved_from_maximized(&mut server, &client, surface);

        assert!(server.end_move(0x110));
        let told = configures(&events(&client, &mut server));
        assert_eq!(told.last().unwrap().0, (853, 533));
        assert!(
            server.surfaces[&surface]
                .xdg
                .as_ref()
                .unwrap()
                .probe
                .is_none()
        );

        client.send(&mut server, 6, 4, vec![Arg::Uint(serial)]);
        commit_buffer(&mut server, surface, (700, 500));
        server.probe_committed(surface);
        let frame = server.windows()[0].frame;
        assert_eq!((frame.width, frame.height), (853, 533));
    }

    /// The `configure` events in `events`, as the size and the serial.
    fn configures(events: &[(ObjectId, u16, Vec<Arg>)]) -> Vec<((i32, i32), u32)> {
        let mut found = Vec::new();
        let mut size = (0, 0);

        for (object, opcode, args) in events {
            match (*object, *opcode, &args[..]) {
                (7, 0, [Arg::Int(w), Arg::Int(h), _]) => size = (*w, *h),
                (6, 0, [Arg::Uint(serial)]) => found.push((size, *serial)),
                _ => {}
            }
        }
        found
    }

    #[test]
    fn asks_for_one_size_at_a_time_until_the_client_answers_with_a_commit() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 4, 6, vec![]);

        let first = configures(&events(&client, &mut server));
        client.send(&mut server, 6, 4, vec![Arg::Uint(first[0].1)]);
        let surface = *server.surfaces().next().unwrap().0;
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);
        // The first size goes out; the sizes after it wait.
        server.ask_size(surface, (300, 200));
        let sent = configures(&events(&client, &mut server));

        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, (300, 200));
        server.ask_size(surface, (310, 210));
        server.ask_size(surface, (320, 220));
        assert!(events(&client, &mut server).is_empty());
        // An acknowledgement alone is not an answer.
        client.send(&mut server, 6, 4, vec![Arg::Uint(sent[0].1)]);

        assert!(configures(&events(&client, &mut server)).is_empty());
        // After a commit, the latest size goes out, and none between.
        client.send(&mut server, 4, 6, vec![]);
        let later = configures(&events(&client, &mut server));
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].0, (320, 220));
    }

    #[test]
    fn a_configure_sent_at_once_replaces_the_outstanding_one() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 4, 6, vec![]);
        let first = configures(&events(&client, &mut server));
        client.send(&mut server, 6, 4, vec![Arg::Uint(first[0].1)]);
        let surface = *server.surfaces().next().unwrap().0;
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);

        let outstanding =
            |server: &Server| server.surfaces[&surface].xdg.as_ref().unwrap().outstanding;
        server.ask_size(surface, (300, 200));
        let older = configures(&events(&client, &mut server));
        assert_eq!(older.len(), 1);
        server.ask_size(surface, (310, 210));
        assert!(events(&client, &mut server).is_empty());
        // The final size goes out although the client has not answered, and
        // the size that waited is dropped.
        server.configure_now(surface, Some((320, 220)));

        let last = configures(&events(&client, &mut server));
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].0, (320, 220));
        assert_eq!(outstanding(&server), Some(last[0].1));
        // The answer to the older configure is not one to the last.
        client.send(&mut server, 6, 4, vec![Arg::Uint(older[0].1)]);
        client.send(&mut server, 4, 6, vec![]);
        assert!(configures(&events(&client, &mut server)).is_empty());
        assert_eq!(outstanding(&server), Some(last[0].1));

        // The answer to the last one ends the wait, and nothing else is sent.
        client.send(&mut server, 6, 4, vec![Arg::Uint(last[0].1)]);
        client.send(&mut server, 4, 6, vec![]);
        assert!(configures(&events(&client, &mut server)).is_empty());
        assert_eq!(outstanding(&server), None);
        server.ask_size(surface, (330, 230));
        let next = configures(&events(&client, &mut server));
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].0, (330, 230));
    }

    #[test]
    fn a_size_that_waited_survives_an_answer_to_an_older_configure() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 4, 6, vec![]);
        let first = configures(&events(&client, &mut server));
        client.send(&mut server, 6, 4, vec![Arg::Uint(first[0].1)]);
        let surface = *server.surfaces().next().unwrap().0;
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);

        server.ask_size(surface, (300, 200));
        let older = configures(&events(&client, &mut server));
        server.configure_now(surface, Some((310, 210)));
        let last = configures(&events(&client, &mut server));
        server.ask_size(surface, (320, 220));
        assert!(events(&client, &mut server).is_empty());

        // An answer to the older configure and a commit send nothing, and
        // keep the size that waits.
        client.send(&mut server, 6, 4, vec![Arg::Uint(older[0].1)]);
        client.send(&mut server, 4, 6, vec![]);
        assert!(configures(&events(&client, &mut server)).is_empty());
        // The answer to the last one and a commit send it.
        client.send(&mut server, 6, 4, vec![Arg::Uint(last[0].1)]);
        client.send(&mut server, 4, 6, vec![]);
        let sent = configures(&events(&client, &mut server));
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, (320, 220));
    }

    #[test]
    fn a_client_that_does_not_answer_is_waited_for_without_a_limit() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 4, 6, vec![]);
        let first = configures(&events(&client, &mut server));
        client.send(&mut server, 6, 4, vec![Arg::Uint(first[0].1)]);
        let surface = *server.surfaces().next().unwrap().0;

        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);
        server.ask_size(surface, (300, 200));
        assert_eq!(configures(&events(&client, &mut server)).len(), 1);
        server.ask_size(surface, (310, 210));
        assert!(events(&client, &mut server).is_empty());
        // Nothing is sent again, however long the client takes.
        server.ask_size(surface, (320, 220));
        assert!(events(&client, &mut server).is_empty());
    }

    #[test]
    fn maximizing_sends_its_configure_at_once_over_an_outstanding_one() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 4, 6, vec![]);
        let first = configures(&events(&client, &mut server));
        client.send(&mut server, 6, 4, vec![Arg::Uint(first[0].1)]);
        let surface = *server.surfaces().next().unwrap().0;
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);

        server.ask_size(surface, (300, 200));
        let older = configures(&events(&client, &mut server));
        assert_eq!(older.len(), 1);
        server.maximize_window(surface);
        let sent = configures(&events(&client, &mut server));
        assert_eq!(sent.len(), 1);
        assert!(sent[0].1 > older[0].1);
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert_eq!(xdg.outstanding, Some(sent[0].1));
    }

    #[test]
    fn the_end_of_a_resize_sends_the_final_size_without_the_resizing_state() {
        use super::super::resize::Resize;
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 4, 6, vec![]);
        let first = configures(&events(&client, &mut server));
        client.send(&mut server, 6, 4, vec![Arg::Uint(first[0].1)]);
        let surface = *server.surfaces().next().unwrap().0;
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);

        server.buffer_sizes.insert(99, (100, 50));
        server.move_window(surface, 100, 100);
        let frame = server.windows().into_iter().next().unwrap().frame;
        server.pointer.grab = Some(crate::server::seat::Grab::Resize(Resize {
            surface,
            edges: 8,
            frame,
            pointer: (200, 125),
            button: 0x110,
            asked: (frame.width, frame.height),
            tiled: None,
        }));

        server
            .surfaces
            .get_mut(&surface)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .resizing = true;
        // A size that the client does not answer is outstanding.
        server.ask_size(surface, (300, 200));
        assert_eq!(configures(&events(&client, &mut server)).len(), 1);
        assert!(server.end_resize(0x110));

        let all = events(&client, &mut server);
        let sent = configures(&all);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, (frame.width, frame.height));
        let Some((_, _, args)) = all.iter().find(|e| (e.0, e.1) == (7, 0)) else {
            panic!("a configure: {all:?}");
        };

        let Arg::Array(states) = &args[2] else {
            panic!("states");
        };
        let resizing = xdg_toplevel::state::RESIZING.to_ne_bytes();
        assert!(!states.chunks(4).any(|s| s == resizing));
    }

    #[test]
    fn a_move_ends_in_place_when_its_pointer_goes() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 4, 6, vec![]);
        let first = configures(&events(&client, &mut server));
        client.send(&mut server, 6, 4, vec![Arg::Uint(first[0].1)]);
        let surface = *server.surfaces().next().unwrap().0;
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);
        server.buffer_sizes.insert(99, (100, 50));
        server.move_window(surface, 100, 100);

        server.pointer_device_added("a");
        server.pointer_motion(150.0, 0.0, 1);
        server.pointer_button_of("a", 0x110, true, 2);
        server.start_move(surface, 0x110);
        assert!(server.pointer.moving().is_some());
        // The pointer is at the top edge, where a release maximizes.
        server.pointer_device_gone("a", 3);
        assert!(server.pointer.moving().is_none());
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        assert!(!xdg.maximized);
        assert!(configures(&events(&client, &mut server)).is_empty());
    }

    #[test]
    fn a_resize_tells_the_client_it_is_resizing_and_the_end_clears_it() {
        let mut server = Server::new();
        server.screen = Some((1280, 800));
        let client = with_toplevel(&mut server);
        client.send(&mut server, 4, 6, vec![]);
        let first = configures(&events(&client, &mut server));
        client.send(&mut server, 6, 4, vec![Arg::Uint(first[0].1)]);
        let surface = *server.surfaces().next().unwrap().0;

        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);
        server
            .surfaces
            .get_mut(&surface)
            .unwrap()
            .xdg
            .as_mut()
            .unwrap()
            .resizing = true;

        server.ask_size(surface, (300, 200));
        let all = events(&client, &mut server);
        let Some((_, _, args)) = all.iter().find(|e| (e.0, e.1) == (7, 0)) else {
            panic!("a configure: {all:?}");
        };
        let Arg::Array(states) = &args[2] else {
            panic!("states");
        };
        let resizing = xdg_toplevel::state::RESIZING.to_ne_bytes();
        assert!(states.chunks(4).any(|s| s == resizing));
    }

    #[test]
    fn refuses_roles_twice_and_unknown_serials() {
        let mut server = Server::new();
        let client = with_toplevel(&mut server);
        client.send(
            &mut server,
            5,
            2,
            vec![Arg::NewId(NewId(8)), Arg::Object(Some(4))],
        );
        assert_eq!(client.error(&mut server), Some(xdg_wm_base::error::ROLE));

        let client = with_toplevel(&mut server);
        client.send(&mut server, 6, 1, vec![Arg::NewId(NewId(8))]);
        assert_eq!(
            client.error(&mut server),
            Some(xdg_surface::error::ALREADY_CONSTRUCTED)
        );
        let client = with_toplevel(&mut server);
        client.send(&mut server, 6, 4, vec![Arg::Uint(77)]);
        assert_eq!(
            client.error(&mut server),
            Some(xdg_surface::error::INVALID_SERIAL)
        );

        let client = with_toplevel(&mut server);
        client.send(&mut server, 6, 0, vec![]);
        assert_eq!(
            client.error(&mut server),
            Some(xdg_surface::error::DEFUNCT_ROLE_OBJECT)
        );
        // A commit of an xdg_surface without a role.
        let client = with_surface(&mut server);
        client.bind(&mut server, 2, &xdg_wm_base::INTERFACE, 5);

        client.send(
            &mut server,
            5,
            2,
            vec![Arg::NewId(NewId(6)), Arg::Object(Some(4))],
        );

        client.send(&mut server, 4, 6, vec![]);
        assert_eq!(
            client.error(&mut server),
            Some(xdg_surface::error::NOT_CONSTRUCTED)
        );
    }
}
