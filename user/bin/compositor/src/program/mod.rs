//! The compositor on Mikros. It serves the `Seat` channel, through which
//! the session manager gives it the display and the input devices, shows
//! the toplevels of its clients on the display, and serves each client's
//! Wayland channel: a channel message's requests go to the server, and the
//! events they cause go back once they are handled. A frame is drawn
//! whenever something changed, and whenever an acquire point that a
//! buffer waits for is reached: each surface shows the newest buffer
//! whose acquire point is reached when the frame starts, which no frame
//! waits for (MIKSPEC-0074.R14). The wallpaper and the buffers are drawn
//! into an output image, the release points of buffers that no surface
//! shows any more are reached, and the image is shown.

mod files;
mod host;
mod imports;
mod keys;
mod layers;
mod mouse;
mod output;
mod parts;
mod pickerdraw;
mod pipeline;
mod pointer;
mod render;
mod session;
mod themes;

use crate::connections;
use crate::fills;
use crate::haze;
use crate::notify::Notify;
use crate::restarts::{LIMIT, Restarts};
use crate::server::{
    BufferId, ClientId, Cursor, DIM_OPACITY, GHOST_GREY, Ghost, Point, Rect, Rounded, Server,
    SurfaceId, shape_name,
};
use crate::wayland::wire::{CHANNEL_BYTES, CHANNEL_HANDLES, Fd};
use imports::{Importer, Store};
use mikros_rt::exec::{Executor, Reactor, Spawner};
use mikros_rt::interfaces::__midl::{ClientEnd, OwnedHandle, ServerEnd, endpoints};
use mikros_rt::interfaces::mikros::desktop::{CompositorAsyncServer, CompositorRequest};
use mikros_rt::interfaces::mikros::gpu::{
    Capabilities, Device as Gpu, DeviceAsyncClient as GpuClient, DisplayAsyncClient,
};

use mikros_rt::interfaces::mikros::process::LauncherAsyncClient;
use mikros_rt::interfaces::mikros::service::{ClientIdentity, DirectoryAsyncClient};
use mikros_rt::interfaces::mikros::session::{SeatAsyncServer, SeatRequest};
use output::{Output, Want};
use render::{Haze, Layer, Look, Renderer, Under};
use std::cell::{Cell, RefCell};

use std::collections::{BTreeMap, BTreeSet};
use std::future::{Future, poll_fn};
use std::os::mikros::startup;
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::task::Poll;
use std::time::Duration;

/// The `USER` startup handles: the `Login` channel of greeter mode, and
/// the `Seat` channel.
const USER: u32 = 16;
/// The `Compositor` channel, on which the session manager forwards the
/// connections of clients (MIKSPEC-0066.R40).
const CONNECTIONS_ID: u32 = 1;

const SESSION_ID: u32 = 2;
const LOGIN_ID: u32 = 3;
const SEAT_ID: u32 = 7;
const SAME_RIGHTS: u32 = 1 << 31;
const GPU: &str = "device.gpu";
/// The colour behind every surface, until the theme gives one.
const BACKGROUND: [f32; 4] = [0.11, 0.12, 0.14, 1.0];

/// The time between the frames of a haze that fades in, in nanoseconds.
const FADE_FRAME: i64 = 16_000_000;

/// The mark of a ghost of a preview in the list of drawn outlines.
const GHOST_MARK: f32 = 7.0;

/// The key of the picture of a ghost: a filled rounded rectangle in grey.
fn ghost_key(g: &Ghost) -> (i32, i32, i32, [u8; 3]) {
    (g.rect.width, g.rect.height, -g.radius, GHOST_GREY)
}

pub struct Compositor {
    /// Whether the compositor runs in greeter mode, and the app IDs of the
    /// parts it started, which are the clients it serves there.
    greeter_mode: bool,
    started: RefCell<BTreeSet<String>>,
    reactor: Reactor,
    spawner: Spawner,
    /// The compositor's `Launcher` client, which starts the shell's parts
    /// and waits for them.
    launcher: Rc<LauncherAsyncClient>,
    directory: DirectoryAsyncClient,
    server: RefCell<Server>,

    renderer: Renderer,
    store: RefCell<Store>,
    /// The display, once the session manager gave one.
    output: RefCell<Option<Output>>,
    /// The instance of the display shown on, which is shown on again when
    /// the session manager gives it again.
    display_instance: RefCell<Option<String>>,

    /// The channels of the clients.
    channels: RefCell<BTreeMap<ClientId, OwnedHandle>>,
    /// Set when a surface committed, or the display came.
    changed: Notify,
    /// The pointer and its cursor (MIKSPEC-0066.R28).
    pointer: RefCell<pointer::Pointer>,

    /// Whether the next frame changes all of the output, and the cursor
    /// that the last frame drew, with where (MIKSPEC-0066.R17).
    damaged_all: Cell<bool>,
    /// How long the slowest request that the server handled since the last
    /// report took, in nanoseconds.
    slowest_request: Cell<i64>,
    /// Whether a request of the Settings app wrote a file, which the next
    /// reading of the files takes into account.
    settings_written: Cell<bool>,
    /// The problems of the settings files that the log has told.
    reported: RefCell<Vec<String>>,
    drawn_cursor: Cell<Option<(Cursor, Rect)>>,
    /// The image of a client's cursor surface that the cursor plane shows,
    /// and how many times a cursor surface was committed, which tells when
    /// it is out of date.
    plane_surface: RefCell<Option<PlaneSurface>>,
    cursor_commits: Cell<u64>,
    plane_made: Cell<u64>,
    /// The compositor itself, for the tasks it starts.
    me: std::rc::Weak<Compositor>,

    /// The clients whose events wait until their channels take more.
    flushing: RefCell<std::collections::BTreeSet<ClientId>>,
    /// The acquire points that a task watches, with what ends the watch
    /// (`watch_acquires`).
    acquiring: RefCell<BTreeMap<(crate::server::TimelineId, u64), Rc<Notify>>>,
    /// The keymap that the keyboards share, once one came, and the
    /// layout it was compiled from (`keys`).
    keymap: RefCell<Option<mikros_xkb::Keymap>>,

    layout: RefCell<Option<crate::keyboard::Layout>>,
    /// The identities that the session manager forwarded with the
    /// connections of the clients, which the permission broker is asked
    /// about (`layers`).
    identities: RefCell<BTreeMap<ClientId, ClientIdentity>>,
}

/// The startup handle `id` of the `USER` role, as mikros-rt's handle.
fn take(id: u32) -> Option<OwnedHandle> {
    let handle = startup::take_handle(USER, id)?;
    // SAFETY: the handle is ours, and is handed over once.
    Some(unsafe { OwnedHandle::from_raw(handle.into_raw_handle()) })
}

/// The most bytes and handles of events that a client may leave unread
/// (MIKSPEC-0074.R26).
const UNREAD_BYTES_MAX: usize = 4 << 20;
const UNREAD_FDS_MAX: usize = 1024;
/// The signals of a channel that it takes more, and that its peer closed.
const WRITABLE: u32 = 1 << 1;
const PEER_CLOSED: u32 = 1 << 2;

/// The value that the kernel timeline `timeline` has reached.
fn timeline_value(timeline: u32) -> Option<u64> {
    let mut value = 0;
    // SAFETY: the out pointer is valid for the call.
    let status = unsafe { mikros_rt::sys::timeline_get(timeline, &mut value) };
    (status == mikros_rt::OK).then_some(value)
}

fn duplicate(raw: u32) -> Option<OwnedHandle> {
    let mut out = 0;
    // SAFETY: the out pointer is valid for the call.
    let status = unsafe { mikros_rt::sys::handle_duplicate(raw, SAME_RIGHTS, &mut out) };
    // SAFETY: the kernel just created the handle for us.
    (status == mikros_rt::OK).then(|| unsafe { OwnedHandle::from_raw(out) })
}

/// Milliseconds of the monotonic clock, for frame callbacks.
/// The settings of the displays that `displays.yaml` holds, none when the
/// file is absent or invalid, which is logged with the line and column of
/// the first error (MIKSPEC-0082.R5).
fn display_settings() -> Vec<crate::displays::Setting> {
    use crate::displays::{CONFIG, parse};

    match std::fs::read(CONFIG) {
        Ok(text) => parse(&text).unwrap_or_else(|e| {
            mikros_rt::log!(Error, "compositor: {CONFIG}: {e}");
            Vec::new()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            mikros_rt::log!(Error, "compositor: reading {CONFIG}: {e}");
            Vec::new()
        }
    }
}

fn milliseconds() -> u32 {
    (mikros_rt::objects::now() / 1_000_000) as u32
}

/// A client's cursor surface as the cursor plane shows it: the buffer it
/// came from, how many commits of cursor surfaces had been made, and its
/// premultiplied `0xAARRGGBB` pixels, `size` across and down.
struct PlaneSurface {
    buffer: BufferId,
    commits: u64,
    id: u64,
    size: u32,
    pixels: Vec<u32>,
}

impl Compositor {
    /// Lets go of the pointer's buttons and surface when `status` says that
    /// the connection to the display is closed (MIKSPEC-0066.R39).
    fn display_lost(&self, status: &mikros_rt::interfaces::mikros::base::Status) {
        if matches!(
            status,
            mikros_rt::interfaces::mikros::base::Status::PeerClosed
        ) {
            let time = milliseconds();

            self.server.borrow_mut().pointer_seat_lost(time);
            self.flush_all();
        }
    }

    /// Serves the `Seat` channel: the first display becomes the output,
    /// also when it is given again after it was taken away, and the
    /// keyboards are read for the keys that switch screens.
    async fn serve_seat(self: Rc<Self>, seat: OwnedHandle) {
        let server = Rc::new(SeatAsyncServer::new(
            ServerEnd::new(seat),
            self.reactor.clone(),
        ));

        while let Ok(request) = server.next().await {
            match request {
                SeatRequest::AddDisplay(added) => {
                    let shown_on = self.display_instance.borrow().clone();

                    if shown_on.is_some_and(|shown_on| shown_on != added.instance) {
                        continue;
                    }
                    *self.display_instance.borrow_mut() = Some(added.instance.clone());
                    *self.output.borrow_mut() = None;
                    let display =
                        Rc::new(DisplayAsyncClient::new(added.display, self.reactor.clone()));
                    let events = Rc::new(output::Events::default());
                    let me = self.clone();

                    self.spawner
                        .spawn(output::pump(display.clone(), events.clone(), move || {
                            me.changed.notify()
                        }));

                    let pumped = events.clone();

                    let settings = display_settings();

                    match Output::new(
                        display,
                        events,
                        &self.renderer,
                        std::os::mikros::process::current().as_raw_handle(),
                        (&settings, &added.instance),
                    )
                    .await
                    {
                        Ok(output) => {
                            let (width, height) = output.size();

                            mikros_rt::log!(
                                Info,
                                "compositor: showing {width}x{height} on the display {}",
                                added.instance
                            );
                            self.server
                                .borrow_mut()
                                .set_screen((width as i32, height as i32));
                            *self.output.borrow_mut() = Some(output);
                            self.changed.notify();
                        }

                        Err(e) => {
                            // The pump lets go of the display, which closes.
                            pumped.stop();
                            mikros_rt::log!(
                                Error,
                                "compositor: the display {}: {e}",
                                added.instance
                            );
                        }
                    }
                }

                SeatRequest::AddInput(added) => {
                    let (instance, device) = (added.instance, added.device);
                    let reading =
                        self.clone()
                            .read_input(server.clone(), instance, device, added.accepted);
                    self.spawner.spawn(reading);
                }
                // The compositor shows only the desktop's screen.
                SeatRequest::SetScreen(_) => {}
            }
        }
    }

    /// Serves the `Compositor` channel, on which the session manager
    /// forwards the connections of clients with their identities
    /// (MIKSPEC-0066.R40). A client of the opener or the file picker is
    /// refused, as the compositor serves neither yet.
    async fn serve_connections(self: Rc<Self>, connections: OwnedHandle) {
        let server = CompositorAsyncServer::new(ServerEnd::new(connections), self.reactor.clone());

        while let Ok(request) = server.next().await {
            match request {
                CompositorRequest::Connect(connect) => {
                    let app_id = connect.identity.app_id.clone();
                    if !connections::accepts(self.greeter_mode, &self.started.borrow(), &app_id) {
                        mikros_rt::log!(
                            Info,
                            "compositor: refused a client of {app_id}, which greeter mode does not serve"
                        );
                        continue;
                    }

                    mikros_rt::log!(Info, "compositor: a client of {app_id} connected");
                    let this = self.clone();
                    self.spawner.spawn(async move {
                        this.serve_client(connect.client, connect.identity).await
                    });
                }

                CompositorRequest::ConnectOpener(connect) => {
                    let app_id = connect.identity.app_id;
                    mikros_rt::log!(
                        Info,
                        "compositor: {app_id} asked for the opener, which is not served yet"
                    );
                }

                CompositorRequest::ConnectFilePicker(connect) => {
                    let app_id = connect.identity.app_id;
                    mikros_rt::log!(
                        Info,
                        "compositor: {app_id} asked for the file picker, which is not served yet"
                    );
                }
            }
        }
        mikros_rt::log!(Info, "compositor: the Compositor channel closed");
    }

    /// Serves the Wayland channel of the client of `app_id` until it
    /// closes or breaks the protocol.
    async fn serve_client(self: Rc<Self>, channel: OwnedHandle, identity: ClientIdentity) {
        let client = self
            .server
            .borrow_mut()
            .connect_client(identity.app_id.clone());
        self.identities.borrow_mut().insert(client, identity);
        self.serve(client, channel).await;
    }

    /// Serves the Wayland channel of a shell component of `roles` and
    /// `app_id`, which the compositor created.
    async fn serve_component(
        self: Rc<Self>,
        channel: OwnedHandle,
        roles: Vec<String>,
        app_id: String,
    ) {
        let client = self.server.borrow_mut().connect_component(roles, app_id);
        self.serve(client, channel).await;
    }

    /// Serves the Wayland channel of `client` until it closes or breaks
    /// the protocol.
    async fn serve(self: Rc<Self>, client: ClientId, channel: OwnedHandle) {
        let raw = channel.raw();
        self.channels.borrow_mut().insert(client, channel);

        loop {
            let (bytes, handles) = match mikros_rt::midl::channel_read(raw) {
                Ok(message) => message,
                Err(mikros_rt::midl::SHOULD_WAIT) => {
                    if self.reactor.readable(raw).await.is_err() {
                        break;
                    }
                    continue;
                }
                Err(_) => break,
            };

            // SAFETY: the kernel gave us these handles.
            let fds = handles
                .into_iter()
                .map(|h| unsafe { Fd::from_raw_handle(h) })
                .collect();

            {
                let mut store = self.store.borrow_mut();
                let mut importer = Importer {
                    renderer: &self.renderer,
                    store: &mut store,
                };
                let mut server = self.server.borrow_mut();
                server.set_clock(mikros_rt::objects::now().max(0) as u64 / 1_000_000);
                let started = mikros_rt::objects::now();
                server.dispatch(&mut importer, client, &bytes, fds);
                let took = mikros_rt::objects::now() - started;
                self.slowest_request
                    .set(self.slowest_request.get().max(took));
            }
            self.flush(client);
            self.ask_layer_questions();
            // A change that the Settings app made applies at once.
            let written = self.server.borrow_mut().take_settings_written();
            if written {
                self.settings_written.set(true);
            }

            self.changed.notify();
            let error = match self.server.borrow_mut().client(client) {
                None => Some(String::from("the client is gone")),
                Some(c) => c.error.as_ref().map(|e| format!("{e:?}")),
            };

            if let Some(error) = error {
                mikros_rt::log!(
                    Error,
                    "compositor: client {client} broke the protocol: {error}"
                );
                break;
            }
        }

        self.channels.borrow_mut().remove(&client);
        self.identities.borrow_mut().remove(&client);
        let mut store = self.store.borrow_mut();
        let mut importer = Importer {
            renderer: &self.renderer,
            store: &mut store,
        };
        self.server.borrow_mut().disconnect(&mut importer, client);
        self.changed.notify();
    }

    /// Sends a client the events it has, whole messages in each channel
    /// message. Those that its full channel does not take wait, and are
    /// sent once it can take more; a client that leaves more of them than
    /// it may is disconnected, by closing its channel, which ends its
    /// serve loop (MIKSPEC-0074.R26).
    fn flush(&self, client: ClientId) {
        let Some(channel) = self.channels.borrow().get(&client).map(|c| c.raw()) else {
            return;
        };

        let mut server = self.server.borrow_mut();
        let Some(c) = server.client(client) else {
            return;
        };

        while let Some((bytes, fds)) = c.out.front() {
            debug_assert!(bytes.len() <= CHANNEL_BYTES && fds.len() <= CHANNEL_HANDLES);
            let handles: Vec<u32> = fds.iter().map(|fd| fd.as_raw_handle()).collect();

            match mikros_rt::midl::channel_write(channel, bytes, &handles) {
                // The handles went with the message.
                Ok(()) => {
                    for fd in c.out.sent() {
                        let _ = fd.into_raw_handle();
                    }
                }

                Err(mikros_rt::midl::SHOULD_WAIT) => break,
                // The serve loop ends a channel that broke.
                Err(_) => return,
            }
        }
        let (bytes, fds) = c.out.queued();
        let app_id = c.app_id.clone().unwrap_or_default();

        drop(server);
        if bytes == 0 {
            return;
        }
        let exceeded = match (bytes > UNREAD_BYTES_MAX, fds > UNREAD_FDS_MAX) {
            (true, _) => Some("4 MiB of unread events"),
            (_, true) => Some("1024 handles of unread events"),
            _ => None,
        };

        if let Some(limit) = exceeded {
            mikros_rt::log!(
                Error,
                "compositor: closed the connection of {app_id}, past {limit}"
            );
            self.channels.borrow_mut().remove(&client);
            return;
        }

        if !self.flushing.borrow_mut().insert(client) {
            return;
        }
        let (Some(me), Some(watched)) = (self.me.upgrade(), duplicate(channel)) else {
            self.flushing.borrow_mut().remove(&client);
            return;
        };

        self.spawner.spawn(async move {
            let writable = me.reactor.signals(watched.raw(), WRITABLE | PEER_CLOSED);
            let _ = writable.await;
            me.flushing.borrow_mut().remove(&client);
            me.flush(client);
        });
    }

    fn flush_all(&self) {
        let clients: Vec<ClientId> = self.channels.borrow().keys().copied().collect();
        for client in clients {
            self.flush(client);
        }
    }

    /// Watches each acquire point that a buffer waits for, once, on a
    /// duplicate of its timeline's handle, and wakes the frame loop once
    /// it is reached. The watch of a point that no buffer waits for any
    /// more ends.
    fn watch_acquires(self: &Rc<Self>) {
        let awaited: std::collections::BTreeSet<_> = self
            .server
            .borrow()
            .awaited()
            .into_iter()
            .map(|p| (p.timeline, p.value))
            .collect();

        self.acquiring.borrow_mut().retain(|key, ended| {
            let keep = awaited.contains(key);
            if !keep {
                ended.notify();
            }
            keep
        });

        for key @ (timeline, value) in awaited {
            if self.acquiring.borrow().contains_key(&key) {
                continue;
            }
            let handle = self.store.borrow().timeline(timeline);
            let Some(handle) = handle.and_then(duplicate) else {
                continue;
            };
            let ended = Rc::new(Notify::default());
            self.acquiring.borrow_mut().insert(key, ended.clone());
            let me = self.clone();

            self.spawner.spawn(async move {
                let mut reached = pin!(me.reactor.timeline(handle.raw(), value));
                let mut ended = pin!(ended.changed());

                let woken = poll_fn(|cx| {
                    if reached.as_mut().poll(cx).is_ready() {
                        return Poll::Ready(true);
                    }
                    match ended.as_mut().poll(cx) {
                        Poll::Ready(()) => Poll::Ready(false),
                        Poll::Pending => Poll::Pending,
                    }
                })
                .await;

                if woken {
                    me.acquiring.borrow_mut().remove(&key);
                    me.changed.notify();
                }
            });
        }
    }

    /// Draws and shows a frame whenever something changed.
    async fn frames(self: Rc<Self>) {
        let mut stats = crate::stats::Frames::default();
        let mut last_start = None::<i64>;
        let mut reported = mikros_rt::objects::now();
        loop {
            self.changed.changed().await;
            let Some(mut output) = self.output.borrow_mut().take() else {
                continue;
            };

            // The display changed the modes of its connector: the frame is
            // drawn at the size of the mode that the output has now
            // (MIKSPEC-0066.R46).
            match output.refresh(&self.renderer).await {
                Ok(true) => {
                    let (width, height) = output.size();

                    mikros_rt::log!(Info, "compositor: showing {width}x{height} now");
                    self.server
                        .borrow_mut()
                        .set_screen((width as i32, height as i32));
                    self.flush_all();
                }
                Ok(false) => {}
                Err(e) => mikros_rt::log!(Error, "compositor: the new mode: {e}"),
            }

            // The pointer goes to what now lies under it.
            {
                let mut server = self.server.borrow_mut();
                server.set_clock(mikros_rt::objects::now().max(0) as u64 / 1_000_000);
                // A window that its client did not answer in time gets the
                // fallback size (MIKSPEC-0074.R70).
                server.expire_probes();
                server.expire_key_resizes();
                server.refocus();
                server.pointer_frame();
            }

            // Each surface shows the newest of its buffers whose acquire
            // point is reached now, and the frame loop wakes when one of
            // those that buffers still wait for is reached.
            {
                let store = self.store.borrow();
                let reached = |point: Point| match store.timeline(point.timeline) {
                    Some(timeline) => timeline_value(timeline).is_none_or(|v| v >= point.value),
                    None => true,
                };
                self.server.borrow_mut().settle(reached);
                // The maximized windows follow a change of the work area.
                self.server.borrow_mut().sync_maximized();
            }

            self.watch_acquires();
            // What the frame shows, and the cursor of the client under the
            // pointer.
            let (shown, ghosts) = self.server.borrow().shown_with_ghosts();
            // The fills over the gaps of tile groups, whose pictures are made
            // now, and whether frames must follow each other for them.
            let (gap_fills, fills_animating) = {
                let server = self.server.borrow();
                (server.fills(), server.fills_animating())
            };
            // The outlines of the ghosts of pending intents, in the accent,
            // and whether frames must follow each other while they fade
            // (MIKSPEC-0110.R22).
            let (outlines, swap_targets, accent, previews_animating, picker, dim) = {
                let server = self.server.borrow();
                let outlines = server.outlines();
                let targets = server.swap_targets();
                (
                    outlines,
                    targets,
                    server.theme().accent,
                    server.previews_animating(),
                    server.picker(),
                    server.wallpaper_dim(),
                )
            };
            let dim_animating = self.server.borrow().wallpaper_dim_animating();

            {
                let mut store = self.store.borrow_mut();
                // The wallpaper is drawn at the size of the output's mode
                // (MIKSPEC-0075.R44).
                let (width, height) = output.size();
                store.fit_output(&self.renderer, width, height);
                for f in &gap_fills {
                    store.ensure_fill(&self.renderer, f.rect.width, f.rect.height, f.vertical);
                }
                let drawn: Vec<(Rect, u32)> = gap_fills
                    .iter()
                    .map(|f| (f.rect, f.opacity.to_bits()))
                    .collect();
                if dim != store.dim_drawn {
                    store.dim_drawn = dim;
                    store.damaged_all = true;
                }
                if drawn != store.fills_drawn {
                    store.fills_drawn = drawn;
                    store.damaged_all = true;
                }

                // The swap targets are drawn with the picture of an outline
                // of their size and radius, one layer each.
                let wanted: Vec<_> = outlines
                    .iter()
                    .map(|o| (o.rect.width, o.rect.height, o.radius, accent))
                    .chain(
                        swap_targets
                            .iter()
                            .map(|t| (t.rect.width, t.rect.height, t.radius, accent)),
                    )
                    .chain(picker.iter().flat_map(|v| pickerdraw::wanted(v, accent)))
                    .chain(ghosts.iter().map(ghost_key))
                    .collect();
                store.ensure_outlines(&self.renderer, &wanted);
                let shadows: Vec<_> = picker.iter().map(pickerdraw::wanted_shadow).collect();
                store.ensure_shadows(&self.renderer, &shadows);

                // A swap target is drawn whole, which an opacity of 2 stands
                // for, so that it is told from an outline of the same size.
                let drawn: Vec<(Rect, i32, u32)> = outlines
                    .iter()
                    .map(|o| (o.rect, o.radius, o.opacity.to_bits()))
                    .chain(
                        swap_targets
                            .iter()
                            .map(|t| (t.rect, t.radius, 2.0_f32.to_bits())),
                    )
                    .chain(
                        picker
                            .iter()
                            .flat_map(|v| pickerdraw::drawn(v, accent, &store)),
                    )
                    .chain(
                        ghosts
                            .iter()
                            .map(|g| (g.rect, g.radius, GHOST_MARK.to_bits())),
                    )
                    .collect();

                if drawn != store.outlines_drawn {
                    store.outlines_drawn = drawn;
                    store.damaged_all = true;
                }
            }

            let (cursor, at) = {
                let server = self.server.borrow();
                (
                    server.cursor(),
                    (server.pointer.x as i32, server.pointer.y as i32),
                )
            };

            let cursor_surface = match cursor {
                Cursor::Surface { surface, hotspot } => self
                    .server
                    .borrow()
                    .surfaces()
                    .find(|(id, _)| **id == surface)
                    .and_then(|(_, s)| Some((s.current.buffer?, hotspot))),
                _ => None,
            };

            // What changed: the server's damage, the cursor's old and new
            // area when it moved, changed or is animated, or everything
            // (MIKSPEC-0066.R17).
            let mut damage = self.server.borrow_mut().take_damage();

            let cursor_committed = match cursor {
                Cursor::Surface { surface, .. } => {
                    self.server.borrow_mut().take_cursor_damage(surface)
                }
                _ => false,
            };
            if cursor_committed {
                self.cursor_commits.set(self.cursor_commits.get() + 1);
            }

            let (drawn, fading, next_cursor, changed) = {
                let mut store = self.store.borrow_mut();
                let whole = std::mem::take(&mut store.damaged_all);
                drop(store);
                let store = self.store.borrow();
                let mut pointer = self.pointer.borrow_mut();
                // The pointer above everything (MIKSPEC-0066.R17): a shape
                // of the cursor theme, or the client's own cursor surface
                // (MIKSPEC-0066.R28).
                let now_ms = milliseconds().into();
                let mut next_cursor = None;

                // On the display's cursor plane when it has one that takes
                // the shape, and the shape's corner is on the output
                // (MIKSPEC-0074.R20); otherwise drawn into the frame.
                let on_plane = match (output.cursor_limit(), cursor) {
                    (Some(limit), Cursor::Shape(shape)) => pointer
                        .plane_image(now_ms, shape_name(shape), at, limit)
                        .filter(|i| i.corner.0 >= 0 && i.corner.1 >= 0)
                        .map(|i| {
                            next_cursor = i.next;

                            output.set_cursor(Some(Want {
                                id: i.id,
                                pixels: i.pixels,
                                size: i.size,
                                corner: i.corner,
                            }));
                        })
                        .is_some(),

                    // A client's cursor surface that fits the plane, with its
                    // corner on the output, as its pixels with the alpha
                    // that its format has (MIKSPEC-0066.R28).
                    (Some(limit), Cursor::Surface { .. }) => cursor_surface
                        .and_then(|(buffer, (hx, hy))| {
                            let b = store.buffers.get(&buffer)?;
                            let (width, height) = (b.width, b.height);
                            let corner = (at.0 - hx, at.1 - hy);

                            if width == 0
                                || height == 0
                                || width.max(height) > limit
                                || corner.0 < 0
                                || corner.1 < 0
                            {
                                return None;
                            }

                            let commits = self.cursor_commits.get();
                            let mut cached = self.plane_surface.borrow_mut();
                            let current = cached
                                .as_ref()
                                .is_some_and(|c| c.buffer == buffer && c.commits == commits);

                            if !current {
                                let read = self.renderer.read(b).ok()?;
                                let size = width.max(height) as usize;
                                let mut pixels = vec![0u32; size * size];
                                for y in 0..height as usize {
                                    for x in 0..width as usize {
                                        let p = read[y * width as usize + x];
                                        pixels[y * size + x] =
                                            if b.alpha { p } else { p | 0xff00_0000 };
                                    }
                                }
                                self.plane_made.set(self.plane_made.get() + 1);

                                // Said once for each size, not at every
                                // commit of an animated cursor.
                                if cached.as_ref().is_none_or(|c| c.size as usize != size) {
                                    mikros_rt::log!(
                                        Info,
                                        "compositor: a client's cursor surface of {width}x{height} goes on the cursor plane"
                                    );
                                }
                                *cached = Some(PlaneSurface {
                                    buffer,

                                    commits,
                                    // Apart from the ids of the theme's images.
                                    id: (1 << 63) | self.plane_made.get(),
                                    size: size as u32,
                                    pixels,
                                });
                            }

                            let c = cached.as_ref()?;
                            output.set_cursor(Some(Want {
                                id: c.id,
                                pixels: &c.pixels,
                                size: c.size,
                                corner,
                            }));
                            Some(())
                        })
                        .is_some(),
                    _ => false,
                };

                if !on_plane {
                    output.set_cursor(None);
                }

                let cursor_part = match (cursor, cursor_surface) {
                    _ if on_plane => None,
                    (Cursor::Shape(shape), _) => pointer
                        .image(&self.renderer, now_ms, shape_name(shape), at)
                        .and_then(|(image, corner, next)| {
                            next_cursor = next;
                            Some((image.pixels()?, corner, (image.width, image.height)))
                        }),

                    (Cursor::Surface { .. }, Some((buffer, (hx, hy)))) => store
                        .buffers
                        .get(&buffer)
                        .map(|b| (b.pixels(), (at.0 - hx, at.1 - hy), (b.width, b.height))),
                    _ => None,
                };

                let cursor_rect = cursor_part.map(|(_, (x, y), (width, height))| Rect {
                    x,
                    y,
                    width: width as i32,
                    height: height as i32,
                });
                let drawn_now = cursor_rect.map(|r| (cursor, r));
                let last = self.drawn_cursor.replace(drawn_now);
                if last != drawn_now || next_cursor.is_some() || cursor_committed {
                    damage.extend(last.map(|l| l.1));
                    damage.extend(cursor_rect);
                }

                let fading_now = store.haze.as_ref().is_some_and(|h| h.old.is_some());
                let whole = whole || fading_now || self.damaged_all.take();
                output.add_damage(&damage, whole);
                let target_damage = output.back_damage();
                let target = output.back();
                // The haze of the output's size, fading in for 250 ms
                // after it was made (MIKSPEC-0066.R18).
                let elapsed =
                    (mikros_rt::objects::now() - store.haze.as_ref().map_or(0, |h| h.made)).max(0);

                let haze = store
                    .haze
                    .as_ref()
                    .filter(|h| (h.new.width, h.new.height) == (target.width, target.height))
                    .map(|h| Haze {
                        new: &h.new,
                        old: h.old.as_ref().unwrap_or(&h.new),
                        fade: match h.old {
                            Some(_) => haze::faded_in(Duration::from_nanos(elapsed as u64)),
                            None => 1.0,
                        },
                    });

                // The wallpaper below every surface (MIKSPEC-0075.R22).
                let wallpaper = store.wallpaper.as_ref().and_then(|w| {
                    let pixels = w.buffer.pixels()?;

                    Some(Layer {
                        pixels,
                        x: 0,
                        y: 0,
                        size: (pixels.width as i32, pixels.height as i32),
                        extent: (pixels.width as i32, pixels.height as i32),
                        source: None,
                        under: Under::Flat,
                        haze: &[],
                        blur: &[],
                        opacity: 1.0,
                        dim: dim * DIM_OPACITY,
                        clip: None,
                    })
                });

                // Every toplevel is told that it is activated, so each
                // shows the haze, as panels do.
                let kept: Vec<usize> = (0..shown.len())
                    .filter(|&i| store.buffers.contains_key(&shown[i].buffer))
                    .collect();
                let surfaces: Vec<(SurfaceId, Layer)> = shown
                    .iter()
                    .filter_map(|s| {
                        Some((
                            s.root,
                            Layer {
                                pixels: store.buffers.get(&s.buffer)?.pixels(),
                                x: s.x,
                                y: s.y,

                                size: (s.width, s.height),
                                extent: s.extent,
                                source: s.source,
                                under: Under::Haze,
                                haze: &s.haze,
                                blur: &s.blur,
                                opacity: 1.0,
                                dim: 0.0,
                                clip: s.clip,
                            },
                        ))
                    })
                    .collect();

                // The fill over a gap lies directly above the last layer of
                // the window that it is above (MIKSPEC-0110.R25).
                let margin = fills::MARGIN;
                let fill_areas: Vec<[Rounded; 1]> = gap_fills
                    .iter()
                    .map(|f| {
                        [Rounded::plain(Rect {
                            x: margin,
                            y: margin,
                            width: f.rect.width,
                            height: f.rect.height,
                        })]
                    })
                    .collect();

                // Each fill is two layers of one picture: the shadow and the
                // handle's indicator, and over them the haze, whose corners
                // are rounded (MIKSPEC-0074.R56).
                let fill_layers = |i: usize| {
                    let f = &gap_fills[i];
                    let key = (f.rect.width, f.rect.height, f.vertical);
                    let pixels = store.fills.get(&key)?.pixels()?;
                    let size = (f.rect.width + 2 * margin, f.rect.height + 2 * margin);
                    let layer = |haze, clip| Layer {
                        pixels,
                        x: f.rect.x - margin,
                        y: f.rect.y - margin,
                        size,
                        extent: size,
                        source: None,
                        under: Under::Haze,
                        haze,
                        blur: &[],
                        opacity: f.opacity,
                        dim: 0.0,
                        clip,
                    };
                    let round = Some((f.rect, fills::RADIUS));
                    Some([layer(&[], None), layer(&fill_areas[i], round)])
                };

                let mut layers: Vec<Layer> = wallpaper.into_iter().collect();
                let last_of = |root| surfaces.iter().rposition(|(r, _)| *r == root);
                let placed: Vec<Option<usize>> =
                    gap_fills.iter().map(|f| last_of(f.above)).collect();
                let placed_outlines: Vec<Option<usize>> =
                    outlines.iter().map(|o| last_of(o.above)).collect();

                // A ghost goes after the last layer that was made from an
                // entry up to the one that it follows.
                let placed_ghosts: Vec<Option<usize>> = ghosts
                    .iter()
                    .map(|g| kept.iter().rposition(|&k| k <= g.after))
                    .collect();

                // A ghost is a filled picture of its size and radius in the
                // grey, clipped to the rectangle of its preview.
                let ghost_layer = |i: usize| {
                    let g = &ghosts[i];
                    let pixels = store.outlines.get(&ghost_key(g))?.pixels()?;
                    let size = (g.rect.width, g.rect.height);
                    Some(Layer {
                        pixels,
                        x: g.rect.x,
                        y: g.rect.y,
                        size,
                        extent: size,
                        source: None,
                        under: Under::Haze,
                        haze: &[],
                        blur: &[],
                        opacity: 1.0,
                        dim: 0.0,
                        clip: Some(g.clip),
                    })
                };

                // The outline of a preview is a picture of its own size, in
                // the accent, drawn over the windows (MIKSPEC-0110.R22).
                let outline_layer = |i: usize| {
                    let o = &outlines[i];
                    let key = (o.rect.width, o.rect.height, o.radius, accent);
                    let pixels = store.outlines.get(&key)?.pixels()?;
                    let size = (o.rect.width, o.rect.height);
                    Some(Layer {
                        pixels,
                        x: o.rect.x,
                        y: o.rect.y,
                        size,
                        extent: size,
                        source: None,
                        under: Under::Haze,
                        haze: &[],
                        blur: &[],
                        opacity: o.opacity,
                        dim: 0.0,
                        clip: None,
                    })
                };

                // A swap target is one layer: the picture of an outline of its
                // size, in the accent, drawn over the haze of its rounded
                // rectangle (MIKSPEC-0110.R27).
                let target_areas: Vec<[Rounded; 1]> = swap_targets
                    .iter()
                    .map(|t| {
                        [Rounded::plain(Rect {
                            x: 0,
                            y: 0,
                            width: t.rect.width,
                            height: t.rect.height,
                        })]
                    })
                    .collect();

                let target_layer = |i: usize| {
                    let t = &swap_targets[i];
                    let key = (t.rect.width, t.rect.height, t.radius, accent);
                    let pixels = store.outlines.get(&key)?.pixels()?;
                    let size = (t.rect.width, t.rect.height);
                    Some(Layer {
                        pixels,
                        x: t.rect.x,
                        y: t.rect.y,
                        size,
                        extent: size,
                        source: None,
                        under: Under::Haze,
                        haze: &target_areas[i],
                        blur: &[],
                        opacity: 1.0,
                        dim: 0.0,
                        clip: Some((t.rect, t.radius)),
                    })
                };

                // The panel of the layout picker takes the haze under it.
                let picker_area = picker.as_ref().map(|v| {
                    [Rounded::plain(Rect {
                        x: 0,
                        y: 0,
                        width: v.panel.rect.width,
                        height: v.panel.rect.height,
                    })]
                });

                for (i, (_, layer)) in surfaces.into_iter().enumerate() {
                    layers.push(layer);
                    for (n, at) in placed.iter().enumerate() {
                        if *at == Some(i)
                            && let Some(fill) = fill_layers(n)
                        {
                            layers.extend(fill);
                        }
                    }
                    for (n, at) in placed_ghosts.iter().enumerate() {
                        if *at == Some(i)
                            && let Some(ghost) = ghost_layer(n)
                        {
                            layers.push(ghost);
                        }
                    }
                    for (n, at) in placed_outlines.iter().enumerate() {
                        if *at == Some(i)
                            && let Some(outline) = outline_layer(n)
                        {
                            layers.push(outline);
                        }
                    }
                }

                // The swap targets lie above all windows and their outlines.
                layers.extend((0..swap_targets.len()).filter_map(target_layer));

                // The layout picker lies above them.
                if let (Some(view), Some(area)) = (&picker, &picker_area) {
                    layers.extend(pickerdraw::layers(view, &store, accent, area));
                }

                if let Some((pixels, (x, y), _)) = cursor_part {
                    layers.push(Layer {
                        pixels,
                        x,
                        y,
                        size: (pixels.width as i32, pixels.height as i32),

                        extent: (pixels.width as i32, pixels.height as i32),
                        source: None,
                        under: Under::Flat,
                        haze: &[],
                        blur: &[],
                        opacity: 1.0,
                        dim: 0.0,
                        clip: None,
                    });
                }

                let look = Look {
                    flat: haze::flat(store.look.scheme),
                    translucent: haze::translucent(store.look.scheme),
                };
                let fading = haze.as_ref().is_some_and(|h| h.fade < 1.0)
                    || fills_animating
                    || previews_animating
                    || dim_animating;

                // The image is drawn and shown where it lacks something,
                // which a new output lacks all of; an image that lacks
                // nothing is neither.
                let changed = match target_damage {
                    None => Some(None),
                    Some(rects) if rects.is_empty() => None,
                    Some(rects) => Some(Some(rects)),
                };

                // The colour behind the wallpaper, with the same dim over it.
                let [r, g, b, a] = BACKGROUND;
                let shade = 1.0 - dim * DIM_OPACITY;
                let background = [r * shade, g * shade, b * shade, a];

                let started = mikros_rt::objects::now();
                let drawn = match &changed {
                    None => Ok(()),
                    Some(rects) => self.renderer.draw(
                        target,
                        background,
                        &layers,
                        haze.as_ref(),
                        &look,
                        rects.as_deref(),
                    ),
                };

                if let Some(rects) = &changed {
                    let took = mikros_rt::objects::now() - started;
                    stats.drawn(rects.is_none(), fading, took);
                    if let Some(last) = last_start.replace(started) {
                        stats.gap(started - last);
                    }
                }
                (drawn, fading, next_cursor, changed)
            };

            let now = mikros_rt::objects::now();
            if now - reported >= crate::stats::PERIOD {
                reported = now;
                let size = output.size();
                let held = self.held();
                let slowest = self.slowest_request.take();
                if let Some(line) = stats.report(
                    size,
                    held,
                    slowest,
                    output.take_asking(),
                    output.take_delivery(),
                    output.take_woken(),
                ) {
                    mikros_rt::log!(Info, "{line}");
                }
            }

            let drawn_ok = drawn.is_ok();
            if let Err(e) = drawn {
                mikros_rt::log!(Error, "compositor: drawing a frame: {e:?}");
                // Nothing is shown of a frame that was not drawn: the next
                // draws all of it.
                output.invalidate();
                self.changed.notify();
            }

            if !fading {
                self.store.borrow_mut().faded_in(&self.renderer);
            }
            // No frame reads the buffers that surfaces no longer show.
            let releases = self.server.borrow_mut().take_releases();
            for point in releases {
                self.store.borrow().reach(point);
            }
            let mut presented = false;
            let show_started = mikros_rt::objects::now();

            match &changed {
                Some(_) if !drawn_ok => {}
                Some(changed) => match output.show(changed.as_deref()).await {
                    Ok(()) => {
                        presented = true;
                        stats.shown(mikros_rt::objects::now() - show_started);
                    }
                    Err(e) => {
                        let (w, h, r) = output.mode_shown();
                        mikros_rt::log!(
                            Error,
                            "compositor: showing a frame in {w}x{h} at {r} mHz: {e:?}"
                        );
                        self.display_lost(&e);

                        // The next mode to try, unless the display is gone
                        // (MIKSPEC-0066.R36).
                        if !matches!(e, mikros_rt::interfaces::mikros::base::Status::PeerClosed) {
                            match output.next_mode(&self.renderer).await {
                                Ok(true) => {
                                    let (width, height) = output.size();
                                    self.server
                                        .borrow_mut()
                                        .set_screen((width as i32, height as i32));
                                    self.changed.notify();
                                }

                                Ok(false) => {}
                                Err(e) => {
                                    mikros_rt::log!(Error, "compositor: the next mode: {e}")
                                }
                            }
                        }
                    }
                },

                // Only the pointer changed, which the cursor plane shows
                // without a frame.
                None => {
                    if let Err(e) = output.show_cursor().await {
                        mikros_rt::log!(Error, "compositor: showing the pointer: {e:?}");
                        self.display_lost(&e);
                    }
                }
            }

            // Unless the display was given again meanwhile.
            if self.output.borrow().is_none() {
                *self.output.borrow_mut() = Some(output);
            }
            self.server.borrow_mut().frames_done(milliseconds());
            if presented {
                self.server
                    .borrow_mut()
                    .frame_presented(mikros_rt::objects::now().max(0) as u64);
            }
            self.flush_all();

            // While the haze fades in, frames follow each other, and an
            // animated cursor asks for a frame when its next one is due.
            let wait = match (fading, next_cursor) {
                (true, _) => Some(FADE_FRAME),
                (false, Some(ms)) => Some(ms as i64 * 1_000_000),
                (false, None) => None,
            };

            // A fullscreen toplevel that waits for a buffer of its size is
            // shown when the wait ends (MIKSPEC-0074.R58).
            let due = {
                let server = self.server.borrow();
                [
                    server.next_size_wait_end(),
                    server.next_probe_deadline(),
                    server.next_key_resize_end(),
                    server.next_picker_rest(),
                ]
                .into_iter()
                .flatten()
                .min()
            };
            let now_ms = mikros_rt::objects::now().max(0) as u64 / 1_000_000;
            let sized = due.map(|at| at.saturating_sub(now_ms) as i64 * 1_000_000);
            let wait = match (wait, sized) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };

            if let Some(wait) = wait {
                let next = mikros_rt::objects::now() + wait;
                let _ = self.reactor.sleep_until(next).await;
                self.changed.notify();
            }
        }
    }
}

impl Compositor {
    /// What clients hold, counted for the statistics line.
    fn held(&self) -> crate::stats::Held {
        let store = self.store.borrow();
        let (objects, surfaces, regions) = self.server.borrow().object_counts();
        crate::stats::Held {
            buffers: store.buffers.len(),
            timelines: store.timelines_held(),
            objects,
            surfaces,
            regions,
            acquiring: self.acquiring.borrow().len(),
        }
    }

    /// Starts the greeter, the one part of greeter mode, with the `Login`
    /// channel, and serves its Wayland connection, starting it again when
    /// it exits.
    async fn greet(self: Rc<Self>, login: OwnedHandle) {
        match parts::find("greeter") {
            Ok(part) => {
                self.keep_part(part, Some(login), "the greeter".into())
                    .await
            }

            Err(e) => mikros_rt::log!(Error, "compositor: no greeter: {e:?}"),
        }
    }

    /// Starts every part of the packages of a user session, one after
    /// another, and serves their Wayland connections (MIKSPEC-0075.R38). A
    /// package that cannot be found leaves its roles empty.
    async fn start_shell(self: Rc<Self>) {
        for (key, package) in parts::session_packages() {
            let package = match package {
                Ok(package) => package,
                Err(e) => {
                    mikros_rt::log!(Error, "compositor: no {key}: {e:?}");
                    continue;
                }
            };

            let found = match parts::parts_of(&package) {
                Ok(found) => found,
                Err(e) => {
                    mikros_rt::log!(Error, "compositor: the {key} {package}: {e:?}");
                    continue;
                }
            };

            for part in found {
                let name = format!("the part {} of {package}", part.roles.join(" "));
                let first = self.clone().start_part(&part, None, &name).await;
                self.spawner
                    .spawn(self.clone().keep_started(part, None, name, first));
            }
        }
    }

    /// Starts `part`, called `name` in the log, with `login` in greeter
    /// mode, and keeps it running (MIKSPEC-0075.R21).
    async fn keep_part(
        self: Rc<Self>,
        part: parts::Part,
        login: Option<OwnedHandle>,
        name: String,
    ) {
        let first = self.clone().start_part(&part, login.as_ref(), &name).await;
        self.keep_started(part, login, name, first).await;
    }

    /// Serves `part`, which `first` started unless its start failed, and
    /// starts it again each time its component exits, at most five times
    /// within 60 seconds; after that its roles stay empty, and windows,
    /// focus and the shortcuts that need no component keep working.
    async fn keep_started(
        self: Rc<Self>,
        part: parts::Part,
        login: Option<OwnedHandle>,
        name: String,
        first: Option<Started>,
    ) {
        let mut restarts = Restarts::default();

        let mut started = first;

        loop {
            if let Some(Started { serving, exited }) = started.take() {
                let ended = Rc::new(Notify::default());
                let signal = ended.clone();
                self.spawner.spawn(async move {
                    serving.await;
                    signal.notify();
                });

                exited.await;
                // Its connection ends with it, which frees its roles for
                // the part that starts next.
                ended.changed().await;
            }

            if !restarts.allow(mikros_rt::objects::now()) {
                mikros_rt::log!(
                    Error,
                    "compositor: {name} stopped more than {LIMIT} times within a minute; leaving its roles empty"
                );
                return;
            }
            mikros_rt::log!(Info, "compositor: starting {name} again");
            started = self.clone().start_part(&part, login.as_ref(), &name).await;
        }
    }

    /// Starts `part`, called `name` in the log, with a copy of `login` in
    /// greeter mode, and returns the serving of its Wayland connection and
    /// the wait for its exit, which logs it, once it has started.
    async fn start_part(
        self: Rc<Self>,
        part: &parts::Part,
        login: Option<&OwnedHandle>,
        name: &str,
    ) -> Option<Started> {
        let Ok((ours, theirs)) = mikros_rt::midl::channel_create() else {
            return None;
        };

        // SAFETY: the kernel just made both ends for us.
        let (ours, theirs) =
            unsafe { (OwnedHandle::from_raw(ours), OwnedHandle::from_raw(theirs)) };

        let login = match login {
            Some(login) => match duplicate(login.raw()) {
                Some(copy) => Some(copy),
                None => {
                    mikros_rt::log!(Error, "compositor: no copy of the login channel for {name}");
                    return None;
                }
            },
            None => None,
        };

        let pid = match parts::start(&self.launcher, part, theirs, login).await {
            Ok(pid) => pid,
            Err(e) => {
                mikros_rt::log!(Error, "compositor: starting {name}: {e}");
                return None;
            }
        };
        mikros_rt::log!(Info, "compositor: started {name} as pid {pid}");
        self.started.borrow_mut().insert(part.app_id.clone());
        let launcher = self.launcher.clone();
        let name = name.to_owned();

        let exited = async move {
            match parts::exited(&launcher, pid).await {
                Ok(0) => mikros_rt::log!(Info, "compositor: {name} exited"),
                Ok(code) => mikros_rt::log!(Error, "compositor: {name} exited with {code}"),
                Err(e) => mikros_rt::log!(Error, "compositor: waiting for {name}: {e}"),
            }
        };

        let serving = self
            .clone()
            .serve_component(ours, part.roles.clone(), part.app_id.clone());
        Some(Started {
            serving: Box::pin(serving),
            exited: Box::pin(exited),
        })
    }
}

/// A part that has started: the serving of its Wayland connection, which
/// ends with the connection, and the wait for its exit.
struct Started {
    serving: Pin<Box<dyn Future<Output = ()>>>,
    exited: Pin<Box<dyn Future<Output = ()>>>,
}

/// The device name of the render device that clients should allocate
/// buffers on: the first GPU device with `RENDER`.
async fn render_device(directory: &DirectoryAsyncClient, reactor: &Reactor) -> Option<String> {
    let listed = directory.list(GPU.into()).await.ok()?.ok()?;

    for instance in listed.instances {
        if !instance.starts_with(|c: char| c.is_ascii_lowercase()) {
            continue;
        }
        let Ok((client, server)) = endpoints::<Gpu>() else {
            continue;
        };
        let connected = directory
            .connect(GPU.into(), Some(instance.clone()), server.into_handle())
            .await;

        if !matches!(connected, Ok(Ok(_))) {
            continue;
        }
        let device = GpuClient::new(client, reactor.clone());
        if let Ok(r) = device.get_info().await
            && r.info.capabilities.contains(Capabilities::RENDER)
        {
            return Some(format!("gpu/{instance}"));
        }
    }
    None
}

pub fn main() {
    let Some(directory) = duplicate(std::os::mikros::directory().as_raw_handle()) else {
        std::process::exit(1);
    };
    // The messages go to the log service: the session manager gives no
    // standard error.
    let directory = ClientEnd::new(directory);
    mikros_rt::log::connect(&directory);
    // A panic's message goes to the log too.
    std::panic::set_hook(Box::new(|info| {
        mikros_rt::log!(Error, "compositor: {info}");
    }));

    let Some(seat) = take(SEAT_ID) else {
        mikros_rt::log!(Error, "compositor: the Seat channel is missing");
        std::process::exit(1);
    };
    // In greeter mode, the Login channel goes to the greeter; in a user
    // session, the session manager asks its questions on Session.
    let login = take(LOGIN_ID);
    let session = take(SESSION_ID);
    let connections = take(CONNECTIONS_ID);

    let renderer = match Renderer::new() {
        Ok(renderer) => renderer,
        Err(e) => {
            mikros_rt::log!(Error, "compositor: no Vulkan device: {e:?}");
            std::process::exit(1);
        }
    };
    let Ok(mut executor) = Executor::new() else {
        std::process::exit(1);
    };
    let reactor = executor.reactor().clone();
    let spawner = executor.spawner().clone();

    let launcher = match parts::launcher(&reactor) {
        Ok(launcher) => launcher,
        Err(e) => {
            mikros_rt::log!(Error, "compositor: {e}");
            std::process::exit(1);
        }
    };

    let directory = DirectoryAsyncClient::new(directory, reactor.clone());
    let mut server = Server::new();
    server.buffer_formats = imports::FORMATS.to_vec();
    // The values of activation tokens, which clients must not guess.
    let mut seed = [0u8; 8];
    if mikros_rt::objects::random(&mut seed).is_err() {
        mikros_rt::log!(Error, "compositor: no random bytes for activation tokens");
    }

    server.seed_tokens(u64::from_ne_bytes(seed));
    let compositor = Rc::new_cyclic(|me| Compositor {
        greeter_mode: login.is_some(),
        started: RefCell::default(),
        me: me.clone(),
        flushing: RefCell::default(),
        reactor: reactor.clone(),

        spawner: spawner.clone(),
        launcher: Rc::new(launcher),
        directory,
        server: RefCell::new(server),
        renderer,
        store: RefCell::default(),
        output: RefCell::new(None),

        display_instance: RefCell::new(None),
        channels: RefCell::default(),
        changed: Notify::default(),
        pointer: RefCell::new(pointer::Pointer::new()),
        damaged_all: Cell::new(false),
        slowest_request: Cell::new(0),
        settings_written: Cell::new(false),
        reported: RefCell::default(),
        drawn_cursor: Cell::new(None),
        plane_surface: RefCell::new(None),

        cursor_commits: Cell::new(0),
        plane_made: Cell::new(0),
        acquiring: RefCell::default(),
        keymap: RefCell::new(None),
        layout: RefCell::new(None),
        identities: RefCell::default(),
    });

    let c = compositor.clone();
    executor.block_on(async move {
        if let Some(name) = render_device(&c.directory, &c.reactor).await {
            c.server.borrow_mut().buffer_device = name;
        }
        c.spawner.spawn(c.clone().themes());
        c.spawner.spawn(c.clone().watch_layer_permission());
        c.spawner.spawn(c.clone().frames());
        match login {
            Some(login) => c.spawner.spawn(c.clone().greet(login)),
            None => c.spawner.spawn(c.clone().start_shell()),
        }

        if let Some(session) = session {
            c.spawner.spawn(session::serve(c.reactor.clone(), session));
        }
        if let Some(connections) = connections {
            c.spawner.spawn(c.clone().serve_connections(connections));
        }
        c.clone().serve_seat(seat).await;
    });
}
