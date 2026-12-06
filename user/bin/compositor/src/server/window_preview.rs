//! `mikros_window_preview_manager_v1` (MIKSPEC-0076.R39): a part of the shell
//! names a window and a rectangle of one of its surfaces, and the compositor
//! draws the window live in that rectangle. This module keeps the previews,
//! applies a rectangle and a radius with the commit of the surface, sends
//! `gone` when the window is unmapped, and tells the renderer what to draw
//! with `window_previews`.

use super::{ClientId, ProtocolError, Rect, Request, Resource, Server, SurfaceId};
use crate::wayland::protocols::{
    mikros_window_preview_manager_v1, mikros_window_preview_v1, wl_surface,
};
use crate::wayland::wire::{Arg, DecodeError, ObjectId};
use std::collections::BTreeMap;

pub const VERSION: u32 = 1;
/// The roles of the clients that see the manager.
pub const ROLES: &[&str] = &["taskbar", "switcher", "snap-offer"];

/// One preview, with the rectangle and the radius that its surface's last
/// commit applied and those that the requests since gave.
#[derive(Debug)]
struct Preview {
    surface: SurfaceId,
    window: SurfaceId,
    pending: (Option<Rect>, u32),
    applied: (Option<Rect>, u32),
    gone: bool,
}

/// The previews of every client, by the client and the preview's object.
#[derive(Debug, Default)]
pub(super) struct Previews {
    list: BTreeMap<(ClientId, ObjectId), Preview>,
}

/// A window to draw in a rectangle of a surface of a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(target_os = "mikros", allow(dead_code))]
pub struct PreviewDraw {
    /// The surface of the part, and the rectangle in its coordinates.
    pub surface: SurfaceId,
    pub object: (ClientId, ObjectId),
    pub rect: Rect,
    /// The radius of the corners, at most half of the shorter side.
    pub radius: i32,
    /// The window to draw.
    pub window: SurfaceId,
}

impl Server {
    pub(super) fn window_preview_request(
        &mut self,
        request: Request,
        resource: Resource,
        args: Vec<Arg>,
    ) -> Result<(), ProtocolError> {
        let invalid =
            |e: DecodeError| ProtocolError::invalid_method(request.object, format!("{e:?}"));

        match resource {
            Resource::PreviewManager => {
                match mikros_window_preview_manager_v1::Request::decode(request.opcode, args)
                    .map_err(invalid)?
                {
                    mikros_window_preview_manager_v1::Request::CreatePreview {
                        id,
                        surface,
                        window,
                    } => {
                        let c = self.client_mut(request);
                        let Resource::Surface(surface) =
                            c.resource(request.object, surface, &wl_surface::INTERFACE)?
                        else {
                            unreachable!("surfaces are wl_surface objects");
                        };
                        let Resource::ToplevelHandle(window) = c.resource(
                            request.object,
                            window,
                            &crate::wayland::protocols::mikros_toplevel_handle_v1::INTERFACE,
                        )?
                        else {
                            unreachable!("handles are window handles");
                        };

                        let interface = &mikros_window_preview_v1::INTERFACE;
                        c.create(id, interface, request.version, Resource::Preview)?;
                        let preview = Preview {
                            surface,
                            window,
                            pending: (None, 0),
                            applied: (None, 0),
                            gone: false,
                        };
                        self.previews.list.insert((request.client, id.0), preview);
                        self.update_previews();
                    }
                    mikros_window_preview_manager_v1::Request::Destroy => {
                        self.client_mut(request).destroy(request.object);
                    }
                }
                Ok(())
            }

            Resource::Preview => self.preview_request(request, args),
            _ => unreachable!("window_preview_request handles the previews"),
        }
    }

    /// Handles a request of a preview.
    fn preview_request(&mut self, request: Request, args: Vec<Arg>) -> Result<(), ProtocolError> {
        let key = (request.client, request.object);
        let decoded = mikros_window_preview_v1::Request::decode(request.opcode, args)
            .map_err(|e| ProtocolError::invalid_method(request.object, format!("{e:?}")))?;

        match decoded {
            mikros_window_preview_v1::Request::SetRectangle {
                x,
                y,
                width,
                height,
            } => {
                let rect = Rect {
                    x,
                    y,
                    width: i32::try_from(width).unwrap_or(i32::MAX),
                    height: i32::try_from(height).unwrap_or(i32::MAX),
                };
                if let Some(p) = self.previews.list.get_mut(&key) {
                    p.pending.0 = Some(rect);
                }
            }

            mikros_window_preview_v1::Request::SetRadius { radius } => {
                if let Some(p) = self.previews.list.get_mut(&key) {
                    p.pending.1 = radius;
                }
            }

            mikros_window_preview_v1::Request::Destroy => {
                self.previews.list.remove(&key);
                self.client_mut(request).destroy(request.object);
            }
        }
        Ok(())
    }

    /// Forgets the previews of `client`, which went.
    pub(super) fn forget_client_previews(&mut self, client: ClientId) {
        self.previews.list.retain(|(c, _), _| *c != client);
    }

    /// Applies the rectangles and radii that were asked for on the surface
    /// `id`, whose commit was applied.
    pub(super) fn preview_committed(&mut self, id: SurfaceId) {
        for p in self.previews.list.values_mut().filter(|p| p.surface == id) {
            p.applied = p.pending;
        }
    }

    /// Sends `gone` for each preview whose window is no longer mapped.
    pub(super) fn update_previews(&mut self) {
        if self.previews.list.is_empty() {
            return;
        }
        let windows: Vec<SurfaceId> = self.windows().iter().map(|w| w.surface).collect();
        let mut sent = Vec::new();

        for (&(client, object), p) in self.previews.list.iter_mut() {
            if !p.gone && !windows.contains(&p.window) {
                p.gone = true;
                sent.push((client, object));
            }
        }
        for (client, object) in sent {
            if let Some(c) = self.clients.get_mut(&client) {
                mikros_window_preview_v1::send_gone(&mut c.out, object);
            }
        }
    }

    /// The windows to draw in rectangles of surfaces, in the order of the
    /// previews: those with a rectangle that has an area, whose window is
    /// mapped and whose surface exists.
    #[cfg_attr(target_os = "mikros", allow(dead_code))]
    pub fn window_previews(&self) -> Vec<PreviewDraw> {
        self.previews
            .list
            .iter()
            .filter(|(_, p)| !p.gone && self.surfaces.contains_key(&p.surface))
            .filter_map(|(key, p)| {
                let rect = p.applied.0.filter(|r| r.width > 0 && r.height > 0)?;
                let most = rect.width.min(rect.height) / 2;
                Some(PreviewDraw {
                    surface: p.surface,
                    object: *key,
                    rect,
                    radius: i32::try_from(p.applied.1).unwrap_or(i32::MAX).min(most),
                    window: p.window,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::SERVER_IDS;
    use super::super::tests::TestClient;
    use super::super::windows::tests::toplevel;
    use super::*;
    use crate::wayland::protocols::{
        mikros_shell_v1, mikros_toplevel_handle_v1, mikros_toplevel_list_v1, wl_compositor,
        wl_display, wl_output, wl_registry, wl_seat,
    };
    use crate::wayland::wire::NewId;

    /// A part of the roles `roles`, the first client, with registry 2, the
    /// shell 5, a window list 6, its surface 8 (object 9) and the preview
    /// manager 10, and two windows, the surfaces 1 and 2, whose handles are
    /// returned.
    fn setup(roles: &[&str]) -> (Server, TestClient, Vec<ObjectId>) {
        let mut server = Server::new();
        server.set_screen((1280, 800));
        server.next_surface = 100;
        let roles = roles.iter().map(|r| r.to_string()).collect();
        let client = TestClient {
            id: server.connect_component(roles, "test.part".into()),
            imports: Default::default(),
        };
        client.send(&mut server, 1, 1, vec![Arg::NewId(NewId(2))]);
        client.bind(&mut server, 2, &wl_output::INTERFACE, 4);
        client.bind(&mut server, 2, &mikros_shell_v1::INTERFACE, 5);
        client.bind(&mut server, 2, &wl_seat::INTERFACE, 7);
        client.bind(&mut server, 2, &wl_compositor::INTERFACE, 3);
        client.send(&mut server, 5, 2, vec![Arg::NewId(NewId(6))]);
        client.send(&mut server, 3, 0, vec![Arg::NewId(NewId(9))]);
        client.drain(&mut server);
        let handles = add_windows(&mut server, &client);
        (server, client, handles)
    }

    /// Maps the windows 1 and 2, and returns their handles in the window
    /// list of `client`.
    fn add_windows(server: &mut Server, client: &TestClient) -> Vec<ObjectId> {
        toplevel(server, 1, 10, (400, 300));
        toplevel(server, 2, 11, (200, 100));
        for id in [1, 2] {
            let surface = server.surfaces.get_mut(&id).unwrap();
            surface.xdg = Some(super::super::xdg::XdgState::windowed(None, false));
        }
        server.update_toplevel_lists();
        events(server, client)
            .iter()
            .filter(|e| (e.0, e.1) == (6, 0))
            .map(|e| match e.2[0] {
                Arg::NewId(id) => id.0,
                _ => panic!("a handle"),
            })
            .collect()
    }

    fn events(server: &mut Server, client: &TestClient) -> Vec<(ObjectId, u16, Vec<Arg>)> {
        client.events(server, &|id| match id {
            1 => &wl_display::EVENTS,
            6 => &mikros_toplevel_list_v1::EVENTS,
            10 => &mikros_window_preview_manager_v1::EVENTS,
            11..=14 => &mikros_window_preview_v1::EVENTS,
            id if id >= SERVER_IDS => &mikros_toplevel_handle_v1::EVENTS,
            _ => &wl_registry::EVENTS,
        })
    }

    fn manager(server: &mut Server, client: &TestClient) {
        client.bind(server, 2, &mikros_window_preview_manager_v1::INTERFACE, 10);
    }

    fn create(server: &mut Server, client: &TestClient, id: u32, window: ObjectId) {
        let args = vec![
            Arg::NewId(NewId(id)),
            Arg::Object(Some(9)),
            Arg::Object(Some(window)),
        ];
        client.send(server, 10, 0, args);
    }

    fn set_rectangle(server: &mut Server, client: &TestClient, id: u32, r: [u32; 4]) {
        let [x, y, w, h] = r;
        let args = vec![
            Arg::Int(x as i32),
            Arg::Int(y as i32),
            Arg::Uint(w),
            Arg::Uint(h),
        ];
        client.send(server, id, 0, args);
    }

    fn commit(server: &mut Server, client: &TestClient) {
        client.send(server, 9, 6, vec![]);
    }

    #[test]
    fn draws_nothing_until_a_rectangle_with_an_area_is_committed() {
        let (mut server, client, handles) = setup(&["taskbar"]);
        manager(&mut server, &client);
        create(&mut server, &client, 11, handles[0]);
        assert_eq!(client.error(&mut server), None);
        assert!(server.window_previews().is_empty());

        set_rectangle(&mut server, &client, 11, [4, 5, 100, 50]);
        assert!(server.window_previews().is_empty());
        commit(&mut server, &client);
        let drawn = server.window_previews();
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].window, 1);
        assert_eq!(
            drawn[0].rect,
            Rect {
                x: 4,
                y: 5,
                width: 100,
                height: 50
            }
        );
        assert_eq!(drawn[0].radius, 0);

        set_rectangle(&mut server, &client, 11, [4, 5, 0, 50]);
        commit(&mut server, &client);
        assert!(server.window_previews().is_empty());
    }

    #[test]
    fn applies_the_radius_with_the_commit_and_limits_it_to_half_the_shorter_side() {
        let (mut server, client, handles) = setup(&["switcher", "taskbar"]);
        manager(&mut server, &client);
        create(&mut server, &client, 11, handles[1]);
        set_rectangle(&mut server, &client, 11, [0, 0, 100, 40]);
        client.send(&mut server, 11, 1, vec![Arg::Uint(10)]);
        commit(&mut server, &client);
        assert_eq!(server.window_previews()[0].radius, 10);

        client.send(&mut server, 11, 1, vec![Arg::Uint(500)]);
        assert_eq!(server.window_previews()[0].radius, 10);
        commit(&mut server, &client);
        assert_eq!(server.window_previews()[0].radius, 20);
    }

    #[test]
    fn says_gone_when_the_window_is_unmapped_and_draws_nothing_then() {
        let (mut server, client, handles) = setup(&["taskbar"]);
        manager(&mut server, &client);
        create(&mut server, &client, 11, handles[0]);
        set_rectangle(&mut server, &client, 11, [0, 0, 100, 40]);
        commit(&mut server, &client);
        client.drain(&mut server);

        server.surfaces.remove(&1);
        server.update_toplevel_lists();
        let gone: Vec<_> = events(&mut server, &client)
            .into_iter()
            .filter(|e| e.0 == 11)
            .collect();
        assert_eq!(gone.len(), 1);
        assert!(server.window_previews().is_empty());

        // Its requests stay valid until it is destroyed, and it says gone
        // once.
        set_rectangle(&mut server, &client, 11, [0, 0, 10, 10]);
        commit(&mut server, &client);
        server.update_toplevel_lists();
        assert_eq!(client.error(&mut server), None);
        assert!(events(&mut server, &client).iter().all(|e| e.0 != 11));
        client.send(&mut server, 11, 2, vec![]);
        assert_eq!(client.error(&mut server), None);
    }

    #[test]
    fn a_window_that_is_already_unmapped_gives_a_preview_that_says_gone_at_once() {
        let (mut server, client, handles) = setup(&["taskbar"]);
        manager(&mut server, &client);
        server.surfaces.remove(&2);
        client.drain(&mut server);
        create(&mut server, &client, 11, handles[1]);
        assert_eq!(client.error(&mut server), None);
        assert!(events(&mut server, &client).iter().any(|e| e.0 == 11));
    }

    #[test]
    fn forgets_the_previews_of_a_client_that_went_and_destroys_one_on_request() {
        let (mut server, client, handles) = setup(&["snap-offer", "taskbar"]);
        manager(&mut server, &client);
        create(&mut server, &client, 11, handles[0]);
        create(&mut server, &client, 12, handles[1]);
        for id in [11, 12] {
            set_rectangle(&mut server, &client, id, [0, 0, 10, 10]);
        }
        commit(&mut server, &client);
        assert_eq!(server.window_previews().len(), 2);

        client.send(&mut server, 11, 2, vec![]);
        assert_eq!(server.window_previews().len(), 1);
        server.disconnect(&mut super::super::tests::FakeImports::default(), client.id);
        assert!(server.previews.list.is_empty());
    }

    #[test]
    fn a_window_of_a_foreign_object_or_a_non_surface_is_a_protocol_error() {
        let (mut server, client, _) = setup(&["taskbar"]);
        manager(&mut server, &client);
        // 4 is the output, not a surface.
        let args = vec![
            Arg::NewId(NewId(11)),
            Arg::Object(Some(4)),
            Arg::Object(Some(4)),
        ];
        client.send(&mut server, 10, 0, args);
        assert_eq!(
            client.error(&mut server),
            Some(wl_display::error::INVALID_OBJECT)
        );
    }

    /// Whether the registry of a client of `roles`, or of an app when
    /// `roles` is None, lists the preview manager.
    fn lists_manager(roles: Option<&[&str]>) -> bool {
        let mut server = Server::new();
        let id = match roles {
            Some(roles) => {
                server.connect_component(roles.iter().map(|r| r.to_string()).collect(), "p".into())
            }
            None => server.connect_client("org.example.app".into()),
        };
        let client = TestClient {
            id,
            imports: Default::default(),
        };
        client.send(&mut server, 1, 1, vec![Arg::NewId(NewId(2))]);
        let name = Arg::String(Some("mikros_window_preview_manager_v1".into()));
        let listed = events(&mut server, &client);
        listed.iter().any(|e| e.2.get(1) == Some(&name))
    }

    #[test]
    fn offers_the_manager_only_to_the_roles_that_draw_previews() {
        for roles in [&["taskbar"][..], &["switcher"], &["snap-offer"]] {
            assert!(lists_manager(Some(roles)), "{roles:?}");
        }
        for roles in [&["menubar"][..], &[], &["desktop", "greeter"]] {
            assert!(!lists_manager(Some(roles)), "{roles:?}");
        }
        assert!(!lists_manager(None));
    }
}
