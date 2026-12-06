//! `mikros_window_buttons_v1` (MIKSPEC-0076.R35): the buttons of a window
//! over its content, which a client asks for before the window's first
//! buffer. This module keeps who asked and where the buttons lie; what the
//! buttons do is MIKSPEC-0074.R57.

use super::{ProtocolError, Rect, Request, Resource, Server, SurfaceId};
use crate::wayland::protocols::{
    mikros_toplevel_buttons_v1, mikros_window_buttons_v1, xdg_toplevel,
};
use crate::wayland::wire::{Arg, DecodeError, ObjectId};

/// The size of the room that the buttons need, in logical pixels: three
/// buttons of 12 by 12 with 12 between them.
pub const ROOM: (i32, i32) = (60, 12);
/// The size of one button, and so the distance between the buttons.
const BUTTON: i32 = 12;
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

    /// The button of a window with buttons at the point `(x, y)`: the window
    /// and the index of the button, 0 to close, 1 to minimize and 2 to
    /// maximize or restore, when the topmost surface there belongs to that
    /// window. Each button counts as its whole rectangle of 12 by 12 at the
    /// room's offsets 0, 24 and 48 (MIKSPEC-0074.R57).
    pub(super) fn window_button_at(&self, x: i32, y: i32) -> Option<(SurfaceId, u32)> {
        let hit = self.surface_at_raw(x, y)?;
        let root = self.subsurfaces.root_of(hit.surface);
        let window = self.windows().into_iter().find(|w| w.surface == root)?;
        if window.minimized || self.is_fullscreen(&window) {
            return None;
        }

        let frame = window.frame;
        let room = self.buttons_room(root, (frame.width, frame.height))?;
        let (left, top) = (frame.x + room.x, frame.y + room.y);
        (0..3).find_map(|i| {
            let at = left + i * 2 * BUTTON;
            let inside = (at..at + BUTTON).contains(&x) && (top..top + BUTTON).contains(&y);
            inside.then_some((root, i as u32))
        })
    }

    /// Takes a press of the primary button on a button of a window, and
    /// does what the button does when it is released over the same button,
    /// and says whether the event was one of these.
    pub(super) fn press_window_button(&mut self, button: u32, pressed: bool) -> bool {
        if button != super::grabs::BTN_LEFT {
            return false;
        }
        let at = (self.pointer.x as i32, self.pointer.y as i32);

        if pressed {
            let Some((window, index)) = self.window_button_at(at.0, at.1) else {
                return false;
            };
            self.pointer.button_down = Some((window, index));
            return true;
        }
        let Some((window, index)) = self.pointer.button_down.take() else {
            return false;
        };
        if self.window_button_at(at.0, at.1) == Some((window, index)) {
            self.do_window_button(window, index);
        }
        true
    }

    /// What the button `index` of the window `surface` does, as the buttons
    /// of a title bar do (MIKSPEC-0074.R58): close asks the client to close
    /// the window, minimize minimizes it and the third button maximizes it or
    /// restores it.
    fn do_window_button(&mut self, surface: SurfaceId, index: u32) {
        match index {
            0 => self.close_window(surface),
            1 => self.minimize_window(surface),
            _ => {
                let maximized = self
                    .surfaces
                    .get(&surface)
                    .and_then(|s| s.xdg.as_ref())
                    .is_some_and(|x| x.maximized);
                if maximized {
                    self.maximize_by_request(surface, false);
                } else {
                    self.maximize_window(surface);
                }
            }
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
    /// it has no title bar (MIKSPEC-0074.R57).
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
    use crate::wayland::protocols::{wl_compositor, wl_pointer, wl_registry, wl_seat};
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
        map_sized(server, client, (100, 50))
    }

    fn map_sized(server: &mut Server, client: &TestClient, size: (u32, u32)) -> SurfaceId {
        server.set_screen((1280, 800));
        // The initial commit, then the buffer.
        client.send(server, 5, 6, vec![]);
        let surface = *server.surfaces.keys().next().unwrap();
        server.surfaces.get_mut(&surface).unwrap().current.buffer = Some(99);
        server.buffer_sizes.insert(99, size);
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
    const SET_FULLSCREEN: u16 = 11;
    const UNSET_FULLSCREEN: u16 = 12;

    #[test]
    fn makes_a_window_fullscreen_and_ends_it_on_request() {
        let mut server = Server::new();
        let client = window(&mut server);
        let surface = map_sized(&mut server, &client, (400, 300));
        assert!(!server.had_buttons(surface));
        let before = state(&mut server, surface).1;

        client.send(&mut server, 7, SET_FULLSCREEN, vec![Arg::Object(None)]);
        assert!(server.xdg_mut(surface).unwrap().fullscreen);
        assert_eq!(state(&mut server, surface).1.x, 0);

        // Ending it gives the frame that the window had (MIKSPEC-0074.R67),
        // and ending it again changes nothing.
        client.send(&mut server, 7, UNSET_FULLSCREEN, vec![]);
        assert!(!server.xdg_mut(surface).unwrap().fullscreen);
        assert_eq!(state(&mut server, surface).1, before);
        client.send(&mut server, 7, UNSET_FULLSCREEN, vec![]);
        assert_eq!(state(&mut server, surface).1, before);
    }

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
        // As large as the work area, which keeps a gap (MIKSPEC-0074.R58).
        assert_eq!((frame.x, frame.y), (6, 6));

        client.send(&mut server, 7, UNSET_MAXIMIZED, vec![]);
        assert_eq!(state(&mut server, surface), (false, before));
        // Unmaximizing a window that is not maximized changes nothing.
        client.send(&mut server, 7, UNSET_MAXIMIZED, vec![]);
        assert_eq!(state(&mut server, surface), (false, before));
    }

    #[test]
    fn maximizes_and_restores_a_window_without_buttons_on_request() {
        let mut server = Server::new();
        let client = window(&mut server);
        let surface = map_sized(&mut server, &client, (400, 300));
        assert!(!server.had_buttons(surface));
        let before = state(&mut server, surface).1;

        client.send(&mut server, 7, SET_MAXIMIZED, vec![]);
        let (maximized, frame) = state(&mut server, surface);
        assert!(maximized);
        assert_eq!((frame.x, frame.y), (6, 6));
        // The client draws at the size of the work area, inside its gap.
        server.buffer_sizes.insert(99, (1268, 788));
        assert_eq!(state(&mut server, surface).1.width, 1268);

        // Restoring gives back the frame from before, its size too.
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

    fn close_events(server: &mut Server, client: &TestClient) -> usize {
        client
            .events(server, &|id| match id {
                7 => &xdg_toplevel::EVENTS,
                _ => &wl_registry::EVENTS,
            })
            .iter()
            .filter(|e| (e.0, e.1) == (7, 1))
            .count()
    }

    /// A 400 by 300 window at (50, 60) whose buttons lie at (15, 14), so that
    /// they are the 12 pixel squares at x 65, 89 and 113 and y 74.
    fn with_buttons() -> (Server, TestClient, SurfaceId) {
        let mut server = Server::new();
        let client = window(&mut server);
        get_buttons(&mut server, &client, 9);
        let surface = map_sized(&mut server, &client, (400, 300));
        client.drain(&mut server);
        (server, client, surface)
    }

    fn click(server: &mut Server, from: (f64, f64), to: (f64, f64)) {
        server.pointer_motion(from.0, from.1, 1);
        server.pointer_button(0x110, true, 2);
        server.pointer_motion(to.0, to.1, 3);
        server.pointer_button(0x110, false, 4);
    }

    #[test]
    fn each_button_counts_as_its_whole_square_and_the_client_gets_no_pointer_there() {
        let (server, _client, surface) = with_buttons();
        assert_eq!(server.window_button_at(65, 74), Some((surface, 0)));
        assert_eq!(server.window_button_at(76, 85), Some((surface, 0)));
        assert_eq!(server.window_button_at(95, 80), Some((surface, 1)));
        assert_eq!(server.window_button_at(124, 85), Some((surface, 2)));
        // Between the buttons, beside the row and elsewhere in the window.
        assert_eq!(server.window_button_at(80, 80), None);
        assert_eq!(server.window_button_at(70, 86), None);
        assert_eq!(server.window_button_at(64, 80), None);
        assert_eq!(server.window_button_at(300, 200), None);

        assert!(server.surface_at(70, 80).is_none());
        assert!(server.surface_at(80, 80).is_some());
        assert!(server.surface_at(300, 200).is_some());
    }

    #[test]
    fn a_window_without_buttons_or_in_fullscreen_has_none() {
        let mut server = Server::new();
        let client = window(&mut server);
        map_sized(&mut server, &client, (400, 300));
        assert_eq!(server.window_button_at(70, 80), None);

        let mut server = Server::new();
        let client = window(&mut server);
        get_buttons(&mut server, &client, 9);
        let surface2 = map_sized(&mut server, &client, (400, 300));
        assert_eq!(server.window_button_at(70, 80), Some((surface2, 0)));
        server.xdg_mut(surface2).unwrap().fullscreen = true;
        assert_eq!(server.window_button_at(70, 80), None);
    }

    #[test]
    fn the_close_button_asks_the_client_to_close_on_release_over_it() {
        let (mut server, client, _) = with_buttons();
        server.pointer_motion(70.0, 80.0, 1);
        server.pointer_button(0x110, true, 2);
        assert_eq!(close_events(&mut server, &client), 0);
        server.pointer_button(0x110, false, 3);
        assert_eq!(close_events(&mut server, &client), 1);

        // Released elsewhere, nothing happens.
        click(&mut server, (70.0, 80.0), (300.0, 200.0));
        assert_eq!(close_events(&mut server, &client), 0);
    }

    #[test]
    fn the_other_buttons_minimize_and_maximize_or_restore() {
        let (mut server, _client, surface) = with_buttons();
        click(&mut server, (95.0, 80.0), (95.0, 80.0));
        assert!(server.xdg_mut(surface).unwrap().minimized);

        let (mut server, _client, surface) = with_buttons();
        let before = state(&mut server, surface).1;
        click(&mut server, (118.0, 80.0), (118.0, 80.0));
        let (maximized, frame) = state(&mut server, surface);
        assert!(maximized);
        assert_eq!((frame.x, frame.y), (6, 6));
        // The buttons are in the maximized window now, 15 and 14 inside.
        click(
            &mut server,
            (118.0 - 50.0 + 6.0, 80.0 - 60.0 + 6.0),
            (118.0 - 50.0 + 6.0, 80.0 - 60.0 + 6.0),
        );
        assert_eq!(state(&mut server, surface), (false, before));
    }

    #[test]
    fn a_rest_on_the_maximize_button_shows_the_picker_and_a_click_on_a_slot_places_the_window() {
        let (mut server, _client, surface) = with_buttons();
        server.set_clock(10_000);
        server.pointer_motion(118.0, 80.0, 1);
        assert!(server.picker().is_none());
        assert_eq!(server.next_picker_rest(), Some(11_000));
        server.set_clock(10_999);
        assert!(server.picker().is_none());
        server.set_clock(11_000);
        let view = server.picker().unwrap();

        // Over the panel it stays, and the slot under the pointer is the ghost.
        let slot = view.panel.thumbs[0].slots[0].rect;
        let (x, y) = (f64::from(slot.x + 2), f64::from(slot.y + 2));
        server.pointer_motion(x, y, 2);
        assert_eq!(server.picker().unwrap().hovered, Some((0, 0)));
        server.pointer_button(0x110, true, 3);
        server.pointer_button(0x110, false, 4);
        assert_eq!(
            server.cells_of(surface),
            Some(super::super::solve::cell::LEFT)
        );
        assert!(server.picker().is_none());
    }

    /// The buttons that the client of the window 7 got from its pointer 12,
    /// as pairs of the button and its state.
    fn buttons_got(server: &mut Server, client: &TestClient) -> Vec<(u32, u32)> {
        let events = client.events(server, &|id| match id {
            11 => &wl_seat::EVENTS,
            12 => &wl_pointer::EVENTS,
            7 => &xdg_toplevel::EVENTS,
            6 => &crate::wayland::protocols::xdg_surface::EVENTS,
            9 => &mikros_toplevel_buttons_v1::EVENTS,
            _ => &wl_registry::EVENTS,
        });
        let number = |a: &Arg| match a {
            Arg::Uint(n) => *n,
            _ => u32::MAX,
        };
        events
            .iter()
            .filter(|e| (e.0, e.1) == (12, 3))
            .map(|e| (number(&e.2[2]), number(&e.2[3])))
            .collect()
    }

    #[test]
    fn the_release_of_a_press_on_the_picker_is_not_the_clients() {
        let (mut server, client, surface) = with_buttons();
        client.bind(&mut server, 2, &wl_seat::INTERFACE, 11);
        client.send(&mut server, 11, 0, vec![Arg::NewId(NewId(12))]);
        server.set_clock(10_000);
        server.pointer_motion(118.0, 80.0, 1);
        assert!(server.picker().is_none());
        server.set_clock(11_000);
        let slot = server.picker().unwrap().panel.thumbs[0].slots[0].rect;
        // The window lies under the panel, so that the client has the pointer
        // over it.
        server.set_frame(surface, rect(0, 0, 1280, 800));
        server.pointer_motion(f64::from(slot.x + 2), f64::from(slot.y + 2), 2);
        client.drain(&mut server);

        server.pointer_button(0x110, true, 3);
        server.pointer_button(0x110, false, 4);
        assert_eq!(buttons_got(&mut server, &client), vec![]);

        // The next click is the client's.
        server.pointer_button(0x110, true, 6);
        server.pointer_button(0x110, false, 7);
        assert_eq!(
            buttons_got(&mut server, &client),
            vec![(0x110, 1), (0x110, 0)]
        );
    }
}
