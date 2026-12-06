//! `mikros_window_preview_manager_v1` (MIKSPEC-0076.R39): a part of the shell
//! names a window and a rectangle of one of its surfaces, and the compositor
//! draws the window live in that rectangle. This module keeps the previews,
//! applies a rectangle and a radius with the commit of the surface, sends
//! `gone` when the window is unmapped, and tells the renderer what to draw
//! with `window_previews`.

use super::grid::Cells;
use super::scene::Shown;
use super::shape;
use super::{ClientId, ProtocolError, Rect, Request, Resource, Server, SurfaceId};
use crate::wayland::protocols::{
    mikros_window_preview_manager_v1, mikros_window_preview_v1, wl_surface,
};
use crate::wayland::wire::{Arg, DecodeError, ObjectId};
use std::collections::BTreeMap;

pub const VERSION: u32 = 1;
/// The roles of the clients that see the manager.
pub const ROLES: &[&str] = &["taskbar", "switcher", "snap-offer"];

/// The largest distance of a preview's position from the origin of its
/// surface, and the factors of the output's longer side and the least size
/// that bound its size.
const COORD_MAX: i32 = 1 << 24;
const SIZE_FACTOR: i32 = 4;
const SIZE_MIN: i32 = 4096;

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
    /// Where each preview was drawn at the last `take_damage`.
    drawn: BTreeMap<(ClientId, ObjectId), PreviewState>,
}

/// What a drawn preview showed: its rectangle on the output, the box that
/// was fitted into it, its radius, and the frame and cells of every window
/// of the group.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PreviewState {
    rect: Rect,
    bounds: Rect,
    radius: i32,
    members: Vec<Member>,
}

/// A window of a group: its surface, frame and cells, and whether it is
/// minimized.
type Member = (SurfaceId, Rect, Cells, bool);

/// The grey of a ghost, as red, green and blue.
// TODO(MIKSPEC-0110.R15): placeholder grey.
pub const GHOST_GREY: [u8; 3] = [150, 150, 158];

/// The radius of the corners of a ghost on screen for a window of the group
/// shown at the scale `scale`: the window radius scaled, at least 1.
// TODO(MIKSPEC-0110.R15): placeholder radius scale.
fn ghost_radius(scale: f64, size: (i32, i32)) -> i32 {
    let scaled = (f64::from(shape::RADIUS) * scale).round() as i32;
    scaled.clamp(1, (size.0.min(size.1) / 2).max(1))
}

/// A ghost of another window of a group that is drawn after the entry
/// `after` of the list that `shown_with_ghosts` returns, as a rounded
/// rectangle without content, clipped to `clip`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ghost {
    pub after: usize,
    pub rect: Rect,
    pub radius: i32,
    pub clip: (Rect, i32),
}

/// A preview that is drawn now: the entries of its window, scaled to fit
/// its rectangle, and where in the entries of the shown surfaces they go.
pub(super) struct Placed {
    key: (ClientId, ObjectId),
    /// The rectangle on the output, and the radius.
    rect: Rect,
    radius: i32,
    state: PreviewState,
    /// The ghosts of the other windows of the group: their places on the
    /// output and radii.
    ghosts: Vec<(Rect, i32)>,
    /// The surfaces of the window's tree and of the group's windows, and
    /// the scaled entries of the window's tree.
    surfaces: Vec<SurfaceId>,
    entries: Vec<Shown>,
    /// The index of the entry that the entries go after.
    after: usize,
}

/// A window to draw in a rectangle of a surface of a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    pub fn window_previews(&self) -> Vec<PreviewDraw> {
        self.previews
            .list
            .iter()
            .filter(|(_, p)| !p.gone && self.surfaces.contains_key(&p.surface))
            .filter_map(|(key, p)| {
                let rect = self.clamp_preview(p.applied.0?)?;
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

    /// `rect` as asked for by a part, with the position kept within
    /// `COORD_MAX` and the size within a few times the output, or none when
    /// it has no area.
    fn clamp_preview(&self, rect: Rect) -> Option<Rect> {
        if rect.width <= 0 || rect.height <= 0 {
            return None;
        }
        let side = self.screen.map_or(0, |(w, h)| w.max(h));
        let cap = side.saturating_mul(SIZE_FACTOR).max(SIZE_MIN);
        Some(Rect {
            x: rect.x.clamp(-COORD_MAX, COORD_MAX),
            y: rect.y.clamp(-COORD_MAX, COORD_MAX),
            width: rect.width.min(cap),
            height: rect.height.min(cap),
        })
    }

    /// The previews that are drawn, each with the entries of its window
    /// scaled uniformly to fit its rectangle, centered, clipped to the
    /// rectangle with the radius of the preview, and the index in `base`,
    /// the entries of `shown`, of the surface that holds the rectangle.
    pub(super) fn preview_places(&self, base: &[Shown]) -> Vec<Placed> {
        let windows = self.windows();
        let draws = self.window_previews();
        draws
            .iter()
            .filter_map(|draw| self.place_preview(draw, base, &windows))
            .collect()
    }

    /// The place of the preview `draw`, or none when its surface is not in
    /// `base`, or its window is not in `windows`, has no buffer or no area.
    fn place_preview(
        &self,
        draw: &PreviewDraw,
        base: &[Shown],
        windows: &[super::windows::Window],
    ) -> Option<Placed> {
        let after = base.iter().position(|e| e.surface == draw.surface)?;
        let window = windows.iter().find(|w| w.surface == draw.window)?;
        let frame = window.frame;
        let tree = self.window_tree(window.surface, frame)?;
        let rect = Rect {
            x: base[after].x.saturating_add(draw.rect.x),
            y: base[after].y.saturating_add(draw.rect.y),
            ..draw.rect
        };

        let (bounds, mut members) = self.group_of(draw.window, frame);
        members.sort_by_key(|m| m.0 != draw.window);
        let (layout, bounds, members) = Layout::of_group(bounds, members, rect)?;

        let others: Vec<Rect> = members
            .iter()
            .filter(|m| m.0 != draw.window)
            .map(|m| m.1)
            .collect();
        let ghosts = layout.ghosts(&others);

        let mut surfaces: Vec<SurfaceId> = tree.iter().map(|e| e.surface).collect();
        surfaces.extend(members.iter().map(|m| m.0));
        let entries = fit(tree, &layout, rect, draw.radius);
        Some(Placed {
            key: draw.object,
            rect,
            radius: draw.radius,
            state: PreviewState {
                rect,
                bounds,
                radius: draw.radius,
                members,
            },
            ghosts,
            surfaces,
            entries,
            after,
        })
    }

    /// The entries of the tree of the window `window` of the frame `frame`
    /// where it is, or none when it has no buffer or no area.
    fn window_tree(&self, window: SurfaceId, frame: Rect) -> Option<Vec<Shown>> {
        let buffer = self.surfaces.get(&window)?.current.buffer?;
        if frame.width <= 0 || frame.height <= 0 {
            return None;
        }
        let make = |id, root, buffer, x, y, dest, s: &super::Surface| {
            self.entry(id, root, buffer, (x, y), dest, s, None)
        };
        let dest = Some((frame.width, frame.height));
        let own = make(
            window,
            window,
            buffer,
            frame.x,
            frame.y,
            dest,
            &self.surfaces[&window],
        );
        let mut tree = Vec::new();
        self.push_tree(own, &make, &mut tree);
        Some(tree)
    }

    /// The mapped windows of the group `group` that are drawn, and `keep`
    /// whatever it is, with their frames and cells.
    fn group_members(&self, group: u32, keep: SurfaceId) -> Vec<Member> {
        let windows = self.windows();
        let seats = self.windows.tiles.seats(group);
        seats
            .into_iter()
            .filter_map(|(s, cells)| {
                let w = windows.iter().find(|w| w.surface == s)?;
                Some((s, w.frame, cells, w.minimized))
            })
            .filter(|m| !m.3 || m.0 == keep)
            .filter(|m| m.1.width > 0 && m.1.height > 0)
            .collect()
    }

    /// The box of the group of the window `window` of the frame `frame`,
    /// which holds the whole group with its empty slots, and the frame and
    /// cells of each of its windows. A window that holds no slot is a group
    /// of its own frame, with no cells.
    fn group_of(&self, window: SurfaceId, frame: Rect) -> (Rect, Vec<Member>) {
        let slot = self.with_window(window, |w| w.place.slot()).flatten();
        let minimized = self.with_window(window, |w| w.minimized).unwrap_or(false);
        let alone = || (frame, vec![(window, frame, 0, minimized)]);
        let Some(slot) = slot else {
            return alone();
        };
        let members = self.group_members(slot.group, window);
        let region = self
            .windows
            .tiles
            .grid(slot.group)
            .map(|g| g.bounds(self.work_area()));
        let frames: Vec<Rect> = members.iter().map(|m| m.1).chain(region).collect();
        match union(&frames) {
            Some(bounds) if members.iter().any(|m| m.0 == window) => (bounds, members),
            _ => alone(),
        }
    }

    /// `shown` with the windows of the previews drawn in their rectangles,
    /// above the content of the surface that holds each and below the
    /// subsurfaces above it.
    pub fn shown_with_previews(&self) -> Vec<Shown> {
        self.shown_with_ghosts().0
    }

    /// `shown_with_previews` and the ghosts of the other windows of the
    /// groups of the previewed windows, each after the last entry of its
    /// preview.
    pub fn shown_with_ghosts(&self) -> (Vec<Shown>, Vec<Ghost>) {
        let base = self.shown();
        let mut placed = self.preview_places(&base);
        if placed.is_empty() {
            return (base, Vec::new());
        }

        let mut out = Vec::with_capacity(base.len());
        let mut ghosts = Vec::new();
        for (i, entry) in base.into_iter().enumerate() {
            out.push(entry);
            for p in placed.iter_mut().filter(|p| p.after == i) {
                out.append(&mut p.entries);
                let clip = (p.rect, p.radius);
                let after = out.len() - 1;
                ghosts.extend(p.ghosts.iter().map(|&(rect, radius)| Ghost {
                    after,
                    rect,
                    radius,
                    clip,
                }));
            }
        }
        (out, ghosts)
    }

    /// The areas of the output to draw again for the previews, given the
    /// entries `base` that `shown` returned: where a preview or its window
    /// moved, changed size or went, and where a surface of its window was
    /// committed. Call it before the commits are forgotten.
    pub(super) fn preview_damage(&mut self, base: &[Shown]) -> Vec<Rect> {
        let mut damage = Vec::new();
        let mut now = BTreeMap::new();

        for p in self.preview_places(base) {
            let changed = self.previews.drawn.get(&p.key) != Some(&p.state)
                || p.surfaces.iter().any(|s| self.committed.contains_key(s));

            if changed {
                damage.push(p.rect);
                damage.extend(self.previews.drawn.get(&p.key).map(|d| d.rect));
            }
            now.insert(p.key, p.state);
        }

        for (key, old) in &self.previews.drawn {
            if !now.contains_key(key) {
                damage.push(old.rect);
            }
        }
        self.previews.drawn = now;
        damage
    }
}

/// The smallest rectangle that holds all of `rects`, or none for none.
fn union(rects: &[Rect]) -> Option<Rect> {
    let first = rects.first()?;
    let end = |r: &Rect| (r.x.saturating_add(r.width), r.y.saturating_add(r.height));
    let (mut x0, mut y0) = (first.x, first.y);
    let (mut x1, mut y1) = end(first);
    for r in &rects[1..] {
        let (ex, ey) = end(r);
        (x0, y0) = (x0.min(r.x), y0.min(r.y));
        (x1, y1) = (x1.max(ex), y1.max(ey));
    }
    Some(Rect {
        x: x0,
        y: y0,
        width: x1.saturating_sub(x0),
        height: y1.saturating_sub(y0),
    })
}

/// How the box `bounds` of a group goes into the rectangle `rect` of a
/// preview: one scale for both directions, centered.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    bounds: Rect,
    scale: f64,
    left: f64,
    top: f64,
}

impl Layout {
    /// The layout, or none when `bounds` has no area.
    fn new(bounds: Rect, rect: Rect) -> Option<Layout> {
        if bounds.width <= 0 || bounds.height <= 0 {
            return None;
        }
        let scale = (f64::from(rect.width) / f64::from(bounds.width))
            .min(f64::from(rect.height) / f64::from(bounds.height));
        let free = |side: i32, used: i32| (f64::from(side) - f64::from(used) * scale) / 2.0;
        Some(Layout {
            bounds,
            scale,
            left: f64::from(rect.x) + free(rect.width, bounds.width),
            top: f64::from(rect.y) + free(rect.height, bounds.height),
        })
    }

    /// The layout of the group of `members`, whose first window is the
    /// previewed one, in its box `bounds`, with the box and the members; when
    /// the box has no area, that of the previewed window alone.
    fn of_group(
        bounds: Rect,
        members: Vec<Member>,
        rect: Rect,
    ) -> Option<(Layout, Rect, Vec<Member>)> {
        if let Some(layout) = Layout::new(bounds, rect) {
            return Some((layout, bounds, members));
        }
        let own = *members.first()?;
        Some((
            Layout::new(own.1, rect)?,
            own.1,
            vec![(own.0, own.1, 0, own.3)],
        ))
    }

    /// The place on the output of the rectangle `r` of the group's box, at
    /// least 1 by 1.
    fn place(&self, r: Rect) -> Rect {
        let to = |at: i32, start: i32, origin: f64| {
            origin + (f64::from(at) - f64::from(start)) * self.scale
        };
        let (x0, y0) = (
            to(r.x, self.bounds.x, self.left).round(),
            to(r.y, self.bounds.y, self.top).round(),
        );
        let x1 = to(r.x.saturating_add(r.width), self.bounds.x, self.left).round();
        let y1 = to(r.y.saturating_add(r.height), self.bounds.y, self.top).round();
        Rect {
            x: x0 as i32,
            y: y0 as i32,
            width: ((x1 - x0) as i32).max(1),
            height: ((y1 - y0) as i32).max(1),
        }
    }

    /// The places and radii of the ghosts of windows of the frames `others`.
    fn ghosts(&self, others: &[Rect]) -> Vec<(Rect, i32)> {
        others
            .iter()
            .map(|&f| {
                let at = self.place(f);
                (at, ghost_radius(self.scale, (at.width, at.height)))
            })
            .collect()
    }
}

/// `tree`, the entries of a window of the group in the layout `layout`,
/// scaled and placed with it and clipped to `rect` with the radius `radius`,
/// without the areas of the haze.
fn fit(mut tree: Vec<Shown>, layout: &Layout, rect: Rect, radius: i32) -> Vec<Shown> {
    for e in &mut tree {
        let at = layout.place(Rect {
            x: e.x,
            y: e.y,
            width: e.width,
            height: e.height,
        });
        e.x = at.x;
        e.y = at.y;
        e.width = at.width;
        e.height = at.height;
        e.haze.clear();
        e.blur.clear();
        e.clip = Some((rect, radius));
    }
    tree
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

    /// A part whose preview 11 of the window 1 lies in the rectangle `r` of
    /// its surface 50, a panel at the top.
    fn drawn_part(r: [u32; 4]) -> (Server, TestClient) {
        let (mut server, client, handles) = setup(&["taskbar"]);
        manager(&mut server, &client);
        super::super::windows::tests::panel(
            &mut server,
            50,
            super::super::panel::Edge::Top,
            32,
            false,
        );
        let c = server.client(client.id).unwrap();
        c.objects.get_mut(&9).unwrap().resource = Resource::Surface(50);
        create(&mut server, &client, 11, handles[0]);
        set_rectangle(&mut server, &client, 11, r);
        server.preview_committed(50);
        (server, client)
    }

    fn frame_of(server: &Server, surface: SurfaceId) -> Rect {
        server
            .windows()
            .iter()
            .find(|w| w.surface == surface)
            .unwrap()
            .frame
    }

    #[test]
    fn draws_the_window_scaled_to_fit_the_rectangle_after_the_surface_that_holds_it() {
        let (server, _) = drawn_part([10, 20, 200, 100]);
        let frame = frame_of(&server, 1);
        let all = server.shown_with_previews();
        let at = all.iter().position(|e| e.surface == 50).unwrap();
        let part = &all[at];
        let inside = &all[at + 1];
        assert_eq!(inside.surface, 1);

        let rect = Rect {
            x: part.x + 10,
            y: part.y + 20,
            width: 200,
            height: 100,
        };
        assert_eq!(inside.clip, Some((rect, 0)));
        // 400 by 300 into 200 by 100 is a third, centered.
        let scale = 100.0 / f64::from(frame.height);
        let width = (f64::from(frame.width) * scale).round() as i32;
        assert!((inside.width - width).abs() <= 1 && inside.height == 100);
        assert!((inside.x - (rect.x + (200 - width) / 2)).abs() <= 1);
        assert_eq!(inside.y, rect.y);
        assert!(inside.haze.is_empty() && inside.blur.is_empty());
        // The window itself is drawn where it was, too.
        assert!(all.iter().filter(|e| e.surface == 1).count() >= 2);
    }

    #[test]
    fn still_draws_a_minimized_window_and_nothing_without_a_rectangle() {
        let (mut server, _) = drawn_part([0, 0, 100, 100]);
        server.set_minimized(1, true);
        assert!(server.shown().iter().all(|e| e.surface != 1));
        assert_eq!(
            server
                .shown_with_previews()
                .iter()
                .filter(|e| e.surface == 1)
                .count(),
            1
        );

        let (server, _) = drawn_part([0, 0, 0, 100]);
        assert_eq!(server.shown_with_previews().len(), server.shown().len());
    }

    #[test]
    fn damages_the_rectangle_when_the_window_changes_or_the_preview_moves() {
        let (mut server, client) = drawn_part([10, 20, 200, 100]);
        server.take_damage();
        assert!(server.take_damage().is_empty());
        let part = server
            .shown()
            .iter()
            .find(|e| e.surface == 50)
            .map(|e| (e.x, e.y))
            .unwrap();
        let rect = |x, y| Rect {
            x: part.0 + x,
            y: part.1 + y,
            width: 200,
            height: 100,
        };

        // A commit of the window damages the rectangle.
        server.committed.insert(
            1,
            vec![Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            }],
        );
        assert!(server.take_damage().contains(&rect(10, 20)));
        assert!(server.take_damage().is_empty());

        // A move damages the old and the new place.
        set_rectangle(&mut server, &client, 11, [30, 40, 200, 100]);
        server.preview_committed(50);
        let damage = server.take_damage();
        assert!(damage.contains(&rect(10, 20)) && damage.contains(&rect(30, 40)));

        // Its end damages the place.
        client.send(&mut server, 11, 2, vec![]);
        assert!(server.take_damage().contains(&rect(30, 40)));
    }

    #[test]
    fn keeps_a_rectangle_with_extreme_numbers_in_bounds() {
        let rects = [
            [i32::MAX as u32, i32::MAX as u32, 100, 50],
            [i32::MIN as u32, i32::MIN as u32, 100, 50],
            [(-5i32) as u32, (-7i32) as u32, u32::MAX, u32::MAX],
            [0, 0, 100, 50],
        ];
        for r in rects {
            let (mut server, client) = drawn_part(r);
            client.send(&mut server, 11, 1, vec![Arg::Uint(u32::MAX)]);
            server.preview_committed(50);
            let drawn = server.window_previews();
            assert_eq!(drawn.len(), 1);
            let d = &drawn[0];
            assert!(d.rect.x.abs() <= COORD_MAX && d.rect.y.abs() <= COORD_MAX);
            assert!(d.rect.width <= 4 * 1280 && d.rect.height <= 4 * 1280);
            assert!(d.radius <= d.rect.width.min(d.rect.height) / 2);
            // Neither the places nor the damage overflow.
            assert_eq!(server.preview_places(&server.shown()).len(), 1);
            let _ = server.take_damage();
        }
    }

    #[test]
    fn a_part_surface_far_right_with_a_far_rectangle_does_not_overflow() {
        let (server, _) = drawn_part([i32::MAX as u32, 3, 100, 50]);
        let mut base = server.shown();
        for e in base.iter_mut().filter(|e| e.surface == 50) {
            e.x = i32::MAX - 10;
        }
        assert_eq!(server.preview_places(&base).len(), 1);
    }

    fn r(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn the_box_of_two_three_and_four_windows_is_their_union() {
        assert_eq!(union(&[]), None);
        let two = [r(0, 0, 100, 100), r(100, 0, 100, 100)];
        assert_eq!(union(&two), Some(r(0, 0, 200, 100)));
        let three = [
            r(0, 0, 100, 200),
            r(100, 0, 100, 100),
            r(100, 100, 100, 100),
        ];
        assert_eq!(union(&three), Some(r(0, 0, 200, 200)));
        let four = [
            r(10, 10, 50, 50),
            r(60, 10, 50, 50),
            r(10, 60, 50, 50),
            r(60, 60, 50, 50),
        ];
        assert_eq!(union(&four), Some(r(10, 10, 100, 100)));
        let far = [r(i32::MAX - 5, 0, 100, 1), r(0, 0, 1, 1)];
        assert_eq!(union(&far).unwrap().width, i32::MAX);
    }

    #[test]
    fn the_layout_scales_both_directions_alike_and_centers() {
        let wide = Layout::new(r(0, 0, 400, 200), r(10, 20, 100, 100)).unwrap();
        assert_eq!(wide.scale, 0.25);
        assert_eq!(wide.place(r(0, 0, 400, 200)), r(10, 45, 100, 50));
        assert_eq!(wide.place(r(200, 100, 200, 100)), r(60, 70, 50, 25));
        assert!(Layout::new(r(0, 0, 0, 5), r(0, 0, 10, 10)).is_none());
        // A part of the box that is smaller than a pixel keeps one.
        assert_eq!(wide.place(r(0, 0, 1, 1)).width, 1);
    }

    #[test]
    fn ghosts_are_the_other_windows_at_their_scaled_places_with_a_radius() {
        let layout = Layout::new(r(0, 0, 400, 200), r(0, 0, 200, 100)).unwrap();
        assert!(layout.ghosts(&[]).is_empty());
        let ghosts = layout.ghosts(&[r(200, 0, 200, 200), r(0, 100, 200, 100)]);
        assert_eq!(ghosts[0], (r(100, 0, 100, 100), 5));
        assert_eq!(ghosts[1].0, r(0, 50, 100, 50));
        // The radius is at least 1 and at most half the shorter side.
        assert_eq!(ghost_radius(0.001, (2, 2)), 1);
        assert_eq!(ghost_radius(1.0, (8, 40)), 4);
    }

    /// The windows 1 and 2 in the two slots of one group, each with its
    /// frame fitted to its region, and a preview of the window 1 in the
    /// rectangle `rect` of the surface 50.
    fn group_part(rect: [u32; 4]) -> (Server, TestClient) {
        let (mut server, client) = drawn_part(rect);
        let area = server.work_area();
        let grid = super::super::grid::Grid::new(super::super::grid::Kind::Quarters, area);
        let group = server.windows.tiles.create(grid);
        for (id, cells) in [
            (1, super::super::solve::cell::LEFT),
            (2, super::super::solve::cell::RIGHT),
        ] {
            let slot = super::super::tiles::Slot { group, cells };
            server.windows.tiles.put(slot, id);
            server.with_window(id, |w| w.place.tile(slot, w.frame));
            server.fit_to_slot(id);
        }
        (server, client)
    }

    #[test]
    fn a_window_that_holds_a_slot_is_drawn_with_the_whole_group_and_a_ghost() {
        let (server, _) = group_part([0, 0, 300, 200]);
        let (all, ghosts) = server.shown_with_ghosts();
        let (own, mate) = (frame_of(&server, 1), frame_of(&server, 2));
        let bounds = union(&[own, mate]).unwrap();
        assert_eq!(ghosts.len(), 1);
        let ghost = ghosts[0];
        assert!(ghost.radius >= 1 && ghost.after < all.len());
        assert_eq!(all[ghost.after].surface, 1);
        assert_eq!(all[ghost.after].clip, Some(ghost.clip));

        // One scale for the window and the ghost.
        let inside = &all[ghost.after];
        let scale = f64::from(inside.width) / f64::from(own.width);
        let mate_width = (f64::from(mate.width) * scale).round() as i32;
        assert!((ghost.rect.width - mate_width).abs() <= 1);
        assert!(f64::from(bounds.width) * scale <= 300.5);
        assert!(ghost.rect.x >= inside.x + inside.width - 1);
    }

    #[test]
    fn a_floating_window_is_previewed_alone_without_ghosts() {
        let (server, _) = drawn_part([10, 20, 200, 100]);
        assert!(server.shown_with_ghosts().1.is_empty());
    }

    #[test]
    fn damages_the_rectangle_when_a_window_of_the_group_changes() {
        let (mut server, _) = group_part([10, 20, 300, 200]);
        server.take_damage();
        assert!(server.take_damage().is_empty());
        let part = server
            .shown()
            .iter()
            .find(|e| e.surface == 50)
            .map(|e| (e.x, e.y))
            .unwrap();
        let rect = r(part.0 + 10, part.1 + 20, 300, 200);

        // A commit of the other window.
        server.committed.insert(2, vec![r(0, 0, 1, 1)]);
        assert!(server.take_damage().contains(&rect));
        assert!(server.take_damage().is_empty());

        // A move of the other window's frame.
        let mate = frame_of(&server, 2);
        server.set_frame(
            2,
            Rect {
                width: mate.width - 20,
                ..mate
            },
        );
        assert!(server.take_damage().contains(&rect));
        assert!(server.take_damage().is_empty());

        // Its end: the other window leaves the group.
        server.unsnap(2);
        assert!(server.take_damage().contains(&rect));
        assert!(server.shown_with_ghosts().1.is_empty());
    }

    #[test]
    fn a_minimized_member_gives_no_ghost_and_restoring_it_brings_it_back() {
        let (mut server, _) = group_part([10, 20, 300, 200]);
        server.take_damage();
        let part = server
            .shown()
            .iter()
            .find(|e| e.surface == 50)
            .map(|e| (e.x, e.y));
        let part = part.unwrap();
        let rect = r(part.0 + 10, part.1 + 20, 300, 200);
        assert_eq!(server.shown_with_ghosts().1.len(), 1);

        server.set_minimized(2, true);
        assert!(server.shown_with_ghosts().1.is_empty());
        let base = server.shown();
        let places = server.preview_places(&base);
        assert_eq!(places[0].state.members.len(), 1);
        assert_eq!(
            places[0].state.bounds.width,
            frame_of(&server, 1).width.max(places[0].state.bounds.width)
        );
        assert!(server.take_damage().contains(&rect));
        assert!(server.take_damage().is_empty());

        server.set_minimized(2, false);
        assert_eq!(server.shown_with_ghosts().1.len(), 1);
        assert!(server.take_damage().contains(&rect));
    }

    #[test]
    fn a_box_without_an_area_previews_the_window_alone() {
        let far = r(i32::MAX, i32::MAX, 1, 1);
        let bounds = union(&[far]).unwrap();
        assert_eq!((bounds.width, bounds.height), (0, 0));
        let members = vec![(1, far, 3, false), (2, r(0, 0, 5, 5), 4, false)];
        let (layout, box_, kept) = Layout::of_group(bounds, members, r(0, 0, 100, 100)).unwrap();
        assert_eq!(box_, far);
        assert_eq!(kept, vec![(1, far, 0, false)]);
        assert_eq!(layout.bounds, far);
    }
}
