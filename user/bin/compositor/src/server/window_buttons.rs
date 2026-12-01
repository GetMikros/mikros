//! `mikros_window_buttons_v1` (MIKSPEC-0076.R35): the buttons of a window
//! over its content, which a client asks for before the window's first
//! buffer. This module keeps who asked and where the buttons lie; what the
//! buttons do is MIKSPEC-0074.R40.

use super::{ProtocolError, Rect, Request, Resource, Server, SurfaceId};
use crate::wayland::protocols::{
    mikros_toplevel_buttons_v1, mikros_window_buttons_v1, xdg_toplevel,
};
use crate::wayland::wire::{Arg, DecodeError, ObjectId};

/// The size of the room that the buttons need, in logical pixels: three
/// buttons of 12 by 12 with 12 between them.
pub const ROOM: (i32, i32) = (60, 12);
/// Where the room lies in the window geometry until the client says.
pub const DEFAULT_POSITION: (i32, i32) = (15, 14);

/// The object of a window that has buttons, and where its client put them.
#[derive(Clone, Copy, Debug)]
pub struct Buttons {
    pub object: ObjectId,
    /// What `set_position` gave last, and what the surface's last commit
    /// applied of it.
    pub position: (i32, i32),
    pub applied: (i32, i32),
}

/// The top left corner of the room in the coordinates of the frame, for the
/// position `position` relative to the window geometry `geometry`: each
/// coordinate is clamped so that the room lies inside the geometry, or is 0
/// where the room is larger than it (MIKSPEC-0076.R35).
pub fn room_origin(position: (i32, i32), geometry: Rect) -> (i32, i32) {
    let clamp = |at: i32, start: i32, size: i32, room: i32| {
        let most = size.saturating_sub(room);
        start.saturating_add(if most <= 0 { 0 } else { at.clamp(0, most) })
    };
    (
        clamp(position.0, geometry.x, geometry.width, ROOM.0),
        clamp(position.1, geometry.y, geometry.height, ROOM.1),
    )
}

impl Server {
    pub(super) fn window_buttons_request(
        &mut self,
        request: Request,
        resource: Resource,
        args: Vec<Arg>,
    ) -> Result<(), ProtocolError> {
        let invalid =
            |e: DecodeError| ProtocolError::invalid_method(request.object, format!("{e:?}"));

        match resource {
            Resource::WindowButtons => {
                let mikros_window_buttons_v1::Request::GetButtons { id, toplevel } =
                    mikros_window_buttons_v1::Request::decode(request.opcode, args)
                        .map_err(invalid)?;
                let Resource::Toplevel(surface) = self.client_mut(request).resource(
                    request.object,
                    toplevel,
                    &xdg_toplevel::INTERFACE,
                )?
                else {
                    unreachable!("toplevels are xdg_toplevel objects");
                };

                let error =
                    |code, message: &str| Err(ProtocolError::new(request.object, code, message));
                let xdg = self.xdg_mut(surface)?;
                if xdg.had_buffer {
                    let code = mikros_window_buttons_v1::error::ALREADY_MAPPED;
                    return error(code, "buttons for a toplevel that had a buffer");
                }
                if xdg.buttons.is_some() {
                    let code = mikros_window_buttons_v1::error::BUTTONS_EXISTS;
                    return error(code, "a second buttons object of a toplevel");
                }

                xdg.had_buttons = true;
                xdg.buttons = Some(Buttons {
                    object: id.0,
                    position: DEFAULT_POSITION,
                    applied: DEFAULT_POSITION,
                });
                let interface = &mikros_toplevel_buttons_v1::INTERFACE;
                let c = self.client_mut(request);
                c.create(
                    id,
                    interface,
                    request.version,
                    Resource::ToplevelButtons(surface),
                )?;
                mikros_toplevel_buttons_v1::send_room(
                    &mut c.out,
                    id.0,
                    ROOM.0 as u32,
                    ROOM.1 as u32,
                );
                Ok(())
            }

            Resource::ToplevelButtons(surface) => {
                match mikros_toplevel_buttons_v1::Request::decode(request.opcode, args)
                    .map_err(invalid)?
                {
                    mikros_toplevel_buttons_v1::Request::SetPosition { x, y } => {
                        // After the toplevel is destroyed it has no effect.
                        if let Some(xdg) = self
                            .surfaces
                            .get_mut(&surface)
                            .and_then(|s| s.xdg.as_mut())
                            .filter(|x| x.toplevel.is_some())
                            && let Some(buttons) =
                                xdg.buttons.as_mut().filter(|b| b.object == request.object)
                        {
                            buttons.position = (x, y);
                        }
                    }

                    mikros_toplevel_buttons_v1::Request::Destroy => {
                        if let Some(xdg) =
                            self.surfaces.get_mut(&surface).and_then(|s| s.xdg.as_mut())
                            && xdg.buttons.is_some_and(|b| b.object == request.object)
                        {
                            xdg.buttons = None;
                        }
                        self.client_mut(request).destroy(request.object);
                    }
                }
                Ok(())
            }
            _ => unreachable!("window_buttons_request handles the buttons"),
        }
    }

    /// Applies the position that the client gave to the surface `id` with
    /// its commit, and notes that a buffer came.
    pub(super) fn buttons_committed(&mut self, id: SurfaceId) {
        let Some(s) = self.surfaces.get_mut(&id) else {
            return;
        };
        let has_buffer = s.current.buffer.is_some();
        let Some(xdg) = s.xdg.as_mut() else {
            return;
        };
        xdg.had_buffer |= has_buffer;
        if let Some(buttons) = xdg.buttons.as_mut() {
            buttons.applied = buttons.position;
        }
    }

    /// Whether the window of `surface` has had the buttons object, so that
    /// it has no title bar (MIKSPEC-0074.R40).
    pub fn had_buttons(&self, surface: SurfaceId) -> bool {
        self.surfaces
            .get(&surface)
            .and_then(|s| s.xdg.as_ref())
            .is_some_and(|x| x.had_buttons)
    }

    /// The room of the buttons of the window of `surface` in the coordinates
    /// of its frame of `size`, while it has the buttons object.
    pub fn buttons_room(&self, surface: SurfaceId, size: (i32, i32)) -> Option<Rect> {
        let xdg = self.surfaces.get(&surface)?.xdg.as_ref()?;
        let buttons = xdg.buttons?;
        let geometry = xdg.geometry.unwrap_or(Rect {
            x: 0,
            y: 0,
            width: size.0,
            height: size.1,
        });
        let (x, y) = room_origin(buttons.applied, geometry);
        Some(Rect {
            x,
            y,
            width: ROOM.0,
            height: ROOM.1,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestClient;
    use super::*;
    use crate::wayland::protocols::{wl_compositor, wl_registry};
    use crate::wayland::wire::NewId;

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn clamps_the_room_into_the_window_geometry() {
        let window = rect(0, 0, 400, 300);
        assert_eq!(room_origin((15, 14), window), (15, 14));
        assert_eq!(room_origin((-5, -9), window), (0, 0));
        assert_eq!(room_origin((390, 299), window), (340, 288));
        // A geometry that does not start at the origin moves the room.
        assert_eq!(room_origin((15, 14), rect(10, 20, 400, 300)), (25, 34));
        // Where the room is larger than the geometry, it lies at its start.
        assert_eq!(room_origin((15, 14), rect(7, 3, 50, 10)), (7, 3));
        assert_eq!(room_origin((15, 14), rect(0, 0, 0, 0)), (0, 0));
    }

    /// The client's registry 2, compositor 3, the buttons global 4, a
    /// surface 5 with an xdg_surface 6 and a toplevel 7.
    fn window(server: &mut Server) -> TestClient {
        let client = TestClient::new(server);
        client.send(server, 1, 1, vec![Arg::NewId(NewId(2))]);
        client.bind(server, 2, &wl_compositor::INTERFACE, 3);
        client.bind(server, 2, &mikros_window_buttons_v1::INTERFACE, 4);
        client.bind(
            server,
            2,
            &crate::wayland::protocols::xdg_wm_base::INTERFACE,
            8,
        );
        client.send(server, 3, 0, vec![Arg::NewId(NewId(5))]);
        client.send(
            server,
            8,
            2,
            vec![Arg::NewId(NewId(6)), Arg::Object(Some(5))],
        );
        client.send(server, 6, 1, vec![Arg::NewId(NewId(7))]);
        client
    }

    fn get_buttons(server: &mut Server, client: &TestClient, id: u32) {
        client.send(
            server,
            4,
            0,
            vec![Arg::NewId(NewId(id)), Arg::Object(Some(7))],
        );
    }

    fn events(server: &mut Server, client: &TestClient) -> Vec<(u32, u16, Vec<Arg>)> {
        client.events(server, &|id| match id {
            9 | 10 => &mikros_toplevel_buttons_v1::EVENTS,
            _ => &wl_registry::EVENTS,
        })
    }

    #[test]
    fn tells_the_room_when_the_object_is_made_and_marks_the_window() {
        let mut server = Server::new();
        let client = window(&mut server);
        client.drain(&mut server);
        get_buttons(&mut server, &client, 9);
        assert_eq!(client.error(&mut server), None);
        let sent = events(&mut server, &client);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].2, [Arg::Uint(60), Arg::Uint(12)]);

        let surface = *server.surfaces.keys().next().unwrap();
        assert!(server.had_buttons(surface));
        assert_eq!(
            server.buttons_room(surface, (400, 300)),
            Some(rect(15, 14, 60, 12))
        );
    }

    #[test]
    fn a_second_object_for_a_toplevel_is_an_error_until_the_first_is_destroyed() {
        let mut server = Server::new();
        let client = window(&mut server);
        get_buttons(&mut server, &client, 9);
        get_buttons(&mut server, &client, 10);
        assert_eq!(
            client.error(&mut server),
            Some(mikros_window_buttons_v1::error::BUTTONS_EXISTS)
        );

        let mut server = Server::new();
        let client = window(&mut server);
        get_buttons(&mut server, &client, 9);
        client.send(&mut server, 9, 1, vec![]);
        let surface = *server.surfaces.keys().next().unwrap();
        // The window has no buttons and still no title bar.
        assert!(server.buttons_room(surface, (400, 300)).is_none());
        assert!(server.had_buttons(surface));
        get_buttons(&mut server, &client, 10);
        assert_eq!(client.error(&mut server), None);
    }

    #[test]
    fn refuses_buttons_for_a_toplevel_that_had_a_buffer() {
        let mut server = Server::new();
        let client = window(&mut server);
        let surface = *server.surfaces.keys().next().unwrap();
        server.xdg_mut(surface).unwrap().had_buffer = true;
        get_buttons(&mut server, &client, 9);
        assert_eq!(
            client.error(&mut server),
            Some(mikros_window_buttons_v1::error::ALREADY_MAPPED)
        );
    }

    #[test]
    fn applies_the_position_with_the_next_commit_and_clamps_it_to_the_geometry() {
        let mut server = Server::new();
        let client = window(&mut server);
        get_buttons(&mut server, &client, 9);
        client.send(&mut server, 9, 0, vec![Arg::Int(30), Arg::Int(2)]);
        let surface = *server.surfaces.keys().next().unwrap();
        assert_eq!(
            server.buttons_room(surface, (400, 300)),
            Some(rect(15, 14, 60, 12))
        );
        client.send(&mut server, 5, 6, vec![]);

        assert_eq!(
            server.buttons_room(surface, (400, 300)),
            Some(rect(30, 2, 60, 12))
        );
        // A smaller window moves it in, and a larger one gives it back
        // from the position that the client gave.
        assert_eq!(
            server.buttons_room(surface, (70, 300)),
            Some(rect(10, 2, 60, 12))
        );
        assert_eq!(
            server.buttons_room(surface, (400, 300)),
            Some(rect(30, 2, 60, 12))
        );
    }

    #[test]
    fn set_position_after_the_toplevel_is_destroyed_has_no_effect() {
        let mut server = Server::new();
        let client = window(&mut server);
        get_buttons(&mut server, &client, 9);
        client.send(&mut server, 7, 0, vec![]);
        client.send(&mut server, 9, 0, vec![Arg::Int(30), Arg::Int(2)]);
        assert_eq!(client.error(&mut server), None);
        let surface = *server.surfaces.keys().next().unwrap();
        assert_eq!(
            server.xdg_mut(surface).unwrap().buttons.unwrap().position,
            DEFAULT_POSITION
        );
    }

    /// Maps the window of `window()` as a 100 by 50 window on a 1280 by 800
    /// screen, the way a first commit with a buffer would.
    fn map(server: &mut Server, client: &TestClient) -> SurfaceId {
        server.set_screen((1280, 800));
        // The initial commit, then the buffer.
        client.send(server, 5, 6, vec![]);
        let surface = *server.surfaces.keys().next().unwrap();
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);
        server.buffer_sizes.insert(99, (100, 50));
        server.move_window(surface, 50, 60);
        server.windows();
        surface
    }

    fn state(server: &mut Server, surface: SurfaceId) -> (bool, Rect) {
        let xdg = server.surfaces[&surface].xdg.as_ref().unwrap();
        let frame = server
            .windows()
            .iter()
            .find(|w| w.surface == surface)
            .unwrap()
            .frame;
        (xdg.maximized, frame)
    }

    const SET_MAXIMIZED: u16 = 9;
    const UNSET_MAXIMIZED: u16 = 10;

    #[test]
    fn maximizes_and_restores_a_window_with_buttons_on_request() {
        let mut server = Server::new();
        let client = window(&mut server);
        get_buttons(&mut server, &client, 9);
        let surface = map(&mut server, &client);
        let before = state(&mut server, surface).1;
        assert_eq!(before, rect(50, 60, 100, 50));

        client.send(&mut server, 7, SET_MAXIMIZED, vec![]);
        let (maximized, frame) = state(&mut server, surface);
        assert!(maximized);
        // As large as the work area, which keeps a gap (MIKSPEC-0074.R32).
        assert_eq!((frame.x, frame.y), (6, 6));

        client.send(&mut server, 7, UNSET_MAXIMIZED, vec![]);
        assert_eq!(state(&mut server, surface), (false, before));
        // Unmaximizing a window that is not maximized changes nothing.
        client.send(&mut server, 7, UNSET_MAXIMIZED, vec![]);
        assert_eq!(state(&mut server, surface), (false, before));
    }

    #[test]
    fn ignores_both_requests_while_fullscreen_or_minimized() {
        for (fullscreen, minimized) in [(true, false), (false, true)] {
            let mut server = Server::new();
            let client = window(&mut server);
            get_buttons(&mut server, &client, 9);
            let surface = map(&mut server, &client);
            let xdg = server.xdg_mut(surface).unwrap();
            (xdg.fullscreen, xdg.minimized) = (fullscreen, minimized);

            client.send(&mut server, 7, SET_MAXIMIZED, vec![]);
            assert!(!server.xdg_mut(surface).unwrap().maximized);
            server.xdg_mut(surface).unwrap().maximized = true;
            client.send(&mut server, 7, UNSET_MAXIMIZED, vec![]);
            assert!(server.xdg_mut(surface).unwrap().maximized);
        }
    }

    #[test]
    fn a_set_maximized_before_the_first_buffer_opens_the_window_maximized() {
        let mut server = Server::new();
        let client = window(&mut server);
        get_buttons(&mut server, &client, 9);
        server.set_screen((1280, 800));
        client.send(&mut server, 7, SET_MAXIMIZED, vec![]);
        let surface = *server.surfaces.keys().next().unwrap();
        assert!(server.xdg_mut(surface).unwrap().maximized);

        client.send(&mut server, 5, 6, vec![]);
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);
        server.buffer_sizes.insert(99, (100, 50));
        server.windows();
        let (maximized, frame) = state(&mut server, surface);
        assert!(maximized);
        assert_eq!((frame.x, frame.y), (6, 6));
    }
}
