//! A display that the compositor shows its frames on: the first
//! connected connector in its preferred mode, on the first CRTC with its
//! primary plane, and two output images of that size, which the display
//! imports from their memory objects and which frames are drawn into and
//! shown in turn. Each image keeps the damage of the frames since it was
//! last drawn (MIKSPEC-0066.R17), all of it until it was drawn once. When
//! the display has a cursor plane, the pointer can be shown on it
//! (MIKSPEC-0074.R20) and moved without drawing a frame.

use super::render::{Renderer, Target};
use crate::displays::{self, Setting};
use mikros_rt::interfaces::__midl::OwnedHandle;
use mikros_rt::interfaces::mikros::base::Status;
use mikros_rt::interfaces::mikros::gpu::{
    Colorspace, Commit, CommitFlags, Connector, CrtcState, DisplayAsyncClient, DisplayEvent, Mode,
    ModeFlags, PlaneState, PlaneType, Rect,
};

use crate::completions::Completions;
use crate::displays::CONFIG;
use mikros_rt::sys;
use std::cell::{Cell, RefCell};
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::rc::Rc;
use std::task::Poll;

/// The DRM format of the output images, XRGB8888.
const XRGB8888: u32 = 0x3432_5258;
/// The DRM format of the cursor images, ARGB8888.
const ARGB8888: u32 = 0x3432_5241;
const PERM_READ: u32 = 1 << 0;
const PERM_WRITE: u32 = 1 << 1;

/// The display's cursor plane, and the two images that are shown on it in
/// turn: a new image is written into the one that is not shown.
struct CursorPlane {
    plane: u32,
    /// The most pixels across and down that the plane takes.
    limit: u32,
    images: [CursorImage; 2],

    /// The pointer image that each holds.
    holds: [Option<u64>; 2],
    /// What the display shows: the image and where its corner is.
    shown: Option<(usize, (i32, i32))>,
    /// What the next commit shows.
    want: Option<(usize, (i32, i32))>,
}

/// A cursor image on the display, mapped for writing. The mapping goes
/// with the image.
struct CursorImage {
    buffer: u32,
    pixels: *mut u32,
    /// Pixels per line.
    stride: usize,
    /// The process that maps it, and the bytes it maps.
    process: sys::Handle,
    len: u64,
}

impl Drop for CursorImage {
    fn drop(&mut self) {
        // SAFETY: the mapping was made by `cursor_plane`, and nothing
        // reads or writes the image once it is dropped.
        unsafe { sys::vm_unmap(self.process, self.pixels as u64, self.len) };
    }
}

/// The pointer image for the cursor plane: `size` pixels across and down
/// of premultiplied `0xAARRGGBB`, with the corner of its first pixel.
pub struct Want<'a> {
    /// Differs from that of any other pointer image.
    pub id: u64,
    pub pixels: &'a [u32],
    pub size: u32,
    pub corner: (i32, i32),
}

/// What the display reported and the output has not used yet.
#[derive(Default)]
pub struct Events {
    /// The commits that the display has shown and no commit has asked for.
    completed: RefCell<Completions>,
    /// Whether the connectors or their modes changed (MIKSPEC-0029.R9).
    hotplug: Cell<bool>,

    /// Whether the connection to the display is closed.
    closed: Cell<bool>,
    /// Wakes whoever waits for a commit.
    wake: super::Notify,
    /// The longest time from the display's completion of a commit to the
    /// compositor reading the event, since the last call of `take_delivery`,
    /// in nanoseconds.
    delivery: Cell<i64>,
    /// When the pump last read a completion, and the longest time from
    /// that to `commit` returning, since the last call of `take_woken`.
    read_at: Cell<i64>,
    woken: Cell<i64>,
    /// Set when the output is dropped, so that the pump lets go of the
    /// display.
    stopped: super::Notify,
}

impl Events {
    /// Makes the pump let go of the display.
    pub fn stop(&self) {
        self.stopped.notify();
    }
}

/// Reads the events of `display` into `events` until its connection is
/// closed or the output is dropped, and calls `wake_frames` when the
/// display reports a change of its connectors, so that the next frame
/// follows it (MIKSPEC-0066.R46).
pub async fn pump(display: Rc<DisplayAsyncClient>, events: Rc<Events>, wake_frames: impl Fn()) {
    let mut stopped = pin!(events.stopped.changed());

    loop {
        let mut next = pin!(display.next_event());
        let event = poll_fn(|cx| {
            if stopped.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            next.as_mut().poll(cx).map(Some)
        })
        .await;

        match event {
            None => return,
            Some(Ok(DisplayEvent::OnCommitComplete(c))) => {
                let late = mikros_rt::objects::now() - c.timestamp;
                events.delivery.set(events.delivery.get().max(late));
                events.read_at.set(mikros_rt::objects::now());
                events.completed.borrow_mut().add(c.commit_id);
                events.wake.notify();
            }
            Some(Ok(DisplayEvent::OnHotplug(_))) => {
                events.hotplug.set(true);
                wake_frames();
            }

            Some(Err(_)) => {
                events.closed.set(true);
                events.wake.notify();
                wake_frames();
                return;
            }
        }
    }
}

pub struct Output {
    display: Rc<DisplayAsyncClient>,
    events: Rc<Events>,
    mode: Mode,
    /// The modes to try, the one that is shown first, and how far in the
    /// list the output has gone after commits that failed
    /// (MIKSPEC-0066.R36).
    order: Vec<Mode>,

    tried: usize,
    /// How long the display took to answer commit requests since the last
    /// call of `take_asking`, in nanoseconds.
    asking: std::cell::Cell<i64>,
    /// Whether a commit with the mode that is shown succeeded, after which
    /// a failure does not move to the next mode.
    shown_ok: bool,
    /// The key of the display in `displays.yaml`.
    key: String,
    /// The mode that the settings name for the display, if one.
    named: Option<(u32, u32, u32)>,
    /// The size of the preferred mode of the connector when the mode was
    /// chosen.
    preferred: (u32, u32),

    connector: u32,
    crtc: u32,
    plane: u32,
    /// The output images, with their buffer IDs on the display.
    targets: Vec<(Target, u32)>,
    /// The image the next frame is drawn into.
    back: usize,

    /// What each image lacks of the frames since it was drawn: rectangles,
    /// or None for all of it.
    damage: Vec<Option<Vec<crate::server::Rect>>>,
    /// The cursor plane, when the display has one.
    cursor: Option<CursorPlane>,
    /// Whether the display may lack what a commit meant to show, so that
    /// the next one names all of the output as damaged.
    lost: bool,
}

/// The most damage rectangles that a plane state takes (MIKSPEC-0029.R3).
const DAMAGE_MAX: usize = 16;
/// The pixels that joining two damage rectangles may add to them. An area
/// costs about 0.8 ms of drawing for each layer over it, and a pixel far
/// less (measured), so a rectangle of 256 by 256 more is worth an area.
const COALESCE_EXTRA: i64 = 65_536;
/// How many rectangles an image may lack before it counts as lacking all of
/// the output.
const LACK_MAX: usize = 256;

/// How an output with `connector` is shown: the modes to try in order and
/// the size of the preferred mode (MIKSPEC-0066.R36).
struct Choice {
    order: Vec<Mode>,
    preferred: (u32, u32),
    named_gone: bool,
}

fn choose(connector: &Connector, named: Option<(u32, u32, u32)>) -> Result<Choice, &'static str> {
    let modes: Vec<displays::Mode> = connector
        .modes
        .iter()
        .map(|m| displays::Mode {
            width: m.width,
            height: m.height,
            refresh: m.refresh_millihertz,
            preferred: m.flags.contains(ModeFlags::PREFERRED),
        })
        .collect();

    let order = displays::order(&modes, named);
    if order.modes.is_empty() {
        return Err("no mode");
    }

    Ok(Choice {
        order: order
            .modes
            .iter()
            .map(|&i| copy(&connector.modes[i]))
            .collect(),
        preferred: order.size,
        named_gone: order.named_gone,
    })
}

/// A copy of `mode`.
fn copy(mode: &Mode) -> Mode {
    Mode {
        width: mode.width,
        height: mode.height,
        refresh_millihertz: mode.refresh_millihertz,
        flags: mode.flags,
    }
}

/// The two output images of the size of `mode`, imported into `display`.
async fn make_targets(
    display: &DisplayAsyncClient,
    renderer: &Renderer,
    mode: &Mode,
) -> Result<Vec<(Target, u32)>, String> {
    let mut targets = Vec::new();

    for _ in 0..2 {
        let (target, memory) = renderer
            .target(mode.width, mode.height)
            .map_err(|e| format!("an output image: {e:?}"))?;
        // SAFETY: the handle is ours, and the call takes it over.
        let memory = unsafe { OwnedHandle::from_raw(memory.into_raw_handle()) };

        let imported = display
            .import_memory(
                memory,
                mode.width,
                mode.height,
                XRGB8888,
                target.stride,
                target.offset,
            )
            .await;

        match imported {
            Ok(Ok(r)) => targets.push((target, r.buffer)),
            other => return Err(format!("ImportMemory: {other:?}")),
        }
    }
    Ok(targets)
}

impl Drop for Output {
    fn drop(&mut self) {
        self.events.stop();
    }
}

impl Output {
    /// Takes `display` over, with output images that `renderer` makes, and
    /// the cursor images that the process `process` maps.
    pub async fn new(
        display: Rc<DisplayAsyncClient>,
        events: Rc<Events>,
        renderer: &Renderer,
        process: sys::Handle,
        (settings, instance): (&[Setting], &str),
    ) -> Result<Output, String> {
        let resources = display
            .get_resources()
            .await
            .map_err(|e| format!("GetResources: {e:?}"))?
            .resources;

        let connector = resources
            .connectors
            .iter()
            .find(|c| c.connected)
            .ok_or("no connected connector")?;

        let key = displays::display_key(&connector.edid, instance, connector.id);
        let (setting, duplicate) = displays::setting_for(settings, &key);
        if duplicate {
            mikros_rt::log!(
                Error,
                "compositor: {CONFIG} names the display {key} more than once"
            );
        }

        let named = setting.and_then(|s| s.mode);
        let choice = choose(connector, named)?;
        if choice.named_gone {
            mikros_rt::log!(
                Error,
                "compositor: the display {key} does not report the mode that {CONFIG} names"
            );
        }
        let mode = copy(choice.order.first().ok_or("no mode")?);
        let preferred = choice.preferred;

        let (index, crtc) = resources
            .crtcs
            .iter()
            .enumerate()
            .find(|(i, _)| connector.possible_crtcs & (1 << i) != 0)
            .ok_or("no CRTC for the connector")?;

        let plane = resources
            .planes
            .iter()
            .find(|p| p.r#type == PlaneType::Primary && p.possible_crtcs & (1 << index) != 0)
            .ok_or("no primary plane")?
            .id;
        let cursor = Self::cursor_plane(&display, &resources, index, process).await;
        let targets = make_targets(&display, renderer, &mode).await?;

        Ok(Output {
            display,
            events,
            order: choice.order,
            tried: 0,
            asking: std::cell::Cell::new(0),
            shown_ok: false,

            key,
            named,
            preferred,
            connector: connector.id,
            crtc: *crtc,
            plane,
            mode,

            damage: vec![None; targets.len()],
            targets,
            back: 0,
            cursor,
            lost: false,
        })
    }

    /// The cursor plane of the CRTC at `index` with its two images, when
    /// it takes `ARGB8888` and the images can be made and mapped.
    async fn cursor_plane(
        display: &DisplayAsyncClient,
        resources: &mikros_rt::interfaces::mikros::gpu::DisplayResources,
        index: usize,
        process: sys::Handle,
    ) -> Option<CursorPlane> {
        let plane = resources.planes.iter().find(|p| {
            p.r#type == PlaneType::Cursor
                && p.possible_crtcs & (1 << index) != 0
                && p.formats
                    .iter()
                    .any(|f| f.format == ARGB8888 && f.modifier == 0)
        })?;

        let limit = plane.max_width.min(plane.max_height);
        let mut images = Vec::new();

        for _ in 0..2 {
            let made = display.create_dumb_buffer(limit, limit, ARGB8888).await;
            let Ok(Ok(r)) = made else {
                mikros_rt::log!(Warning, "compositor: no cursor image: {made:?}");
                return None;
            };
            let buffer = r.buffer;
            // The lines of the image must lie in the memory that maps it,
            // which the display tells and this does not take on trust.
            let wide = u64::from(buffer.stride) >= u64::from(limit) * 4;

            let fits = u64::from(buffer.stride) * u64::from(limit) <= buffer.size;
            if !wide || !fits {
                mikros_rt::log!(
                    Warning,
                    "compositor: a cursor image of {limit} pixels does not fit its {} bytes at stride {}",
                    buffer.size,
                    buffer.stride
                );
                return None;
            }
            let mut address = 0;

            // SAFETY: the out pointer is valid for the call.
            let status = unsafe {
                sys::vm_map(
                    process,
                    PERM_READ | PERM_WRITE,
                    0,
                    buffer.memory.raw(),
                    0,
                    buffer.size,
                    &mut address,
                )
            };

            if status != mikros_rt::OK {
                mikros_rt::log!(Warning, "compositor: mapping a cursor image: {status}");
                return None;
            }
            images.push(CursorImage {
                buffer: buffer.buffer,
                pixels: address as *mut u32,
                stride: buffer.stride as usize / 4,
                process,
                len: buffer.size,
            });
        }

        let [first, second]: [CursorImage; 2] = images.try_into().ok()?;
        mikros_rt::log!(
            Info,
            "compositor: the pointer goes on the cursor plane of the display, {limit} pixels across at most"
        );

        Some(CursorPlane {
            plane: plane.id,
            limit,
            images: [first, second],
            holds: [None, None],
            shown: None,
            want: None,
        })
    }

    /// The most pixels across that a pointer image for the cursor plane
    /// may have, or none without a cursor plane.
    pub fn cursor_limit(&self) -> Option<u32> {
        self.cursor.as_ref().map(|c| c.limit)
    }

    /// Chooses what the next commit shows on the cursor plane: the
    /// pointer image `want`, written into the image that is not shown
    /// unless one holds it already, or nothing.
    pub fn set_cursor(&mut self, want: Option<Want<'_>>) {
        let Some(cursor) = &mut self.cursor else {
            return;
        };
        let Some(want) = want else {
            cursor.want = None;
            return;
        };

        let at = match cursor.holds.iter().position(|h| *h == Some(want.id)) {
            Some(at) => at,
            None => {
                let at = match cursor.shown {
                    Some((shown, _)) => 1 - shown,
                    None => 0,
                };
                let image = &cursor.images[at];
                let limit = cursor.limit as usize;
                let size = (want.size as usize).min(limit);

                for y in 0..limit {
                    for x in 0..limit {
                        let pixel = match x < size && y < size {
                            true => want.pixels[y * want.size as usize + x],
                            false => 0,
                        };
                        // SAFETY: the pixel lies within the mapped image.
                        unsafe { image.pixels.add(y * image.stride + x).write_volatile(pixel) };
                    }
                }

                cursor.holds[at] = Some(want.id);
                at
            }
        };
        cursor.want = Some((at, want.corner));
    }

    /// The cursor plane's state in a commit: the wanted image, or the
    /// plane off when something is shown on it, or nothing to change.
    fn cursor_state(&self) -> Option<PlaneState> {
        let cursor = self.cursor.as_ref()?;
        let size = Rect {
            x: 0,
            y: 0,
            width: cursor.limit,
            height: cursor.limit,
        };

        match (cursor.want, cursor.shown) {
            (Some((image, (x, y))), _) => Some(PlaneState {
                plane: cursor.plane,
                crtc: self.crtc,
                buffer: cursor.images[image].buffer,
                src: Rect { ..size },
                dst: Rect { x, y, ..size },
                damage: Vec::new(),
                acquire_sync: 0,
                acquire_value: 0,
            }),

            (None, Some(_)) => Some(PlaneState {
                plane: cursor.plane,
                crtc: 0,
                buffer: 0,
                src: Rect { ..size },
                dst: Rect { ..size },
                damage: Vec::new(),
                acquire_sync: 0,
                acquire_value: 0,
            }),

            (None, None) => None,
        }
    }

    /// Shows the wanted cursor alone, without a frame, when the display
    /// does not show it already.
    pub async fn show_cursor(&mut self) -> Result<(), Status> {
        let Some(cursor) = &self.cursor else {
            return Ok(());
        };
        if cursor.want == cursor.shown {
            return Ok(());
        }
        let Some(state) = self.cursor_state() else {
            return Ok(());
        };

        let commit = Commit {
            flags: CommitFlags(0),
            crtcs: Vec::new(),
            planes: vec![state],
        };
        self.commit(commit).await?;
        if let Some(cursor) = &mut self.cursor {
            cursor.shown = cursor.want;
        }
        Ok(())
    }

    /// How long the display took to answer commit requests since the last
    /// call, in nanoseconds.
    pub fn take_asking(&self) -> i64 {
        self.asking.take()
    }

    /// The longest time from the display's completion of a commit to the
    /// compositor reading the event, since the last call, in nanoseconds.
    pub fn take_delivery(&self) -> i64 {
        self.events.delivery.take()
    }

    /// The longest time from the pump reading a completion to the commit
    /// that waits for it returning, since the last call, in nanoseconds.
    pub fn take_woken(&self) -> i64 {
        self.events.woken.take()
    }

    /// Commits `commit` and returns once the display shows it.
    async fn commit(&self, commit: Commit) -> Result<(), Status> {
        // Commits are made one at a time, so what the display showed
        // until now is of commits that nothing waits for.
        self.events.completed.borrow_mut().clear();

        let asked = mikros_rt::objects::now();
        let id = match self.display.commit(commit).await {
            Ok(Ok(r)) => r.commit_id,
            Ok(Err(status)) => return Err(status),
            Err(_) => return Err(Status::PeerClosed),
        };
        self.asking
            .set(self.asking.get() + (mikros_rt::objects::now() - asked));

        loop {
            if self.events.completed.borrow_mut().take(id) {
                let woken = mikros_rt::objects::now() - self.events.read_at.get();
                self.events.woken.set(self.events.woken.get().max(woken));
                return Ok(());
            }
            if self.events.closed.get() {
                return Err(Status::PeerClosed);
            }
            self.events.wake.changed().await;
        }
    }

    /// Reads the connector again when the display reported a change, and
    /// when its mode is no longer one of the connector's, or the preferred
    /// size changed, chooses the mode again and makes the output images
    /// again at its size. Returns whether it did (MIKSPEC-0066.R46).
    pub async fn refresh(&mut self, renderer: &Renderer) -> Result<bool, String> {
        if !self.events.hotplug.replace(false) {
            return Ok(false);
        }

        let resources = self
            .display
            .get_resources()
            .await
            .map_err(|e| format!("GetResources: {e:?}"))?
            .resources;

        let Some(connector) = resources
            .connectors
            .iter()
            .find(|c| c.id == self.connector && c.connected)
        else {
            return Ok(false);
        };

        let choice = choose(connector, self.named)?;
        if choice.named_gone {
            mikros_rt::log!(
                Error,
                "compositor: the display {} does not report the mode that {CONFIG} names",
                self.key
            );
        }

        let reported = connector.modes.iter().any(|m| {
            (m.width, m.height, m.refresh_millihertz)
                == (
                    self.mode.width,
                    self.mode.height,
                    self.mode.refresh_millihertz,
                )
        });
        if reported && choice.preferred == self.preferred {
            return Ok(false);
        }

        let mode = copy(choice.order.first().ok_or("no mode")?);
        self.remake(renderer, mode).await?;
        self.order = choice.order;
        self.tried = 0;
        self.preferred = choice.preferred;
        Ok(true)
    }

    /// Shows `mode` from now on, with output images made again at its
    /// size when that differs, and the whole output named as damaged.
    async fn remake(&mut self, renderer: &Renderer, mode: Mode) -> Result<(), String> {
        if (mode.width, mode.height) != self.size() {
            let targets = make_targets(&self.display, renderer, &mode).await?;

            for (target, buffer) in std::mem::replace(&mut self.targets, targets) {
                // The display may already have lost the buffer; the images
                // go either way.
                let _ = self.display.destroy_buffer(buffer);
                target.destroy(renderer);
            }
            self.damage = vec![None; self.targets.len()];
            self.back = 0;
        }

        self.mode = mode;
        self.shown_ok = false;
        self.lost = true;
        Ok(())
    }

    /// Goes on to the next mode to try after a commit with the mode that
    /// is shown failed: the modes of its size with lower refresh rates, and
    /// then the preferred mode (MIKSPEC-0066.R36). Returns whether there
    /// was one.
    pub async fn next_mode(&mut self, renderer: &Renderer) -> Result<bool, String> {
        if !displays::falls_back(self.shown_ok) {
            return Ok(false);
        }
        let Some(next) = self.order.get(self.tried + 1) else {
            return Ok(false);
        };

        let mode = copy(next);
        self.remake(renderer, mode).await?;
        self.tried += 1;
        Ok(true)
    }

    /// The mode that is shown, as width, height and refresh rate in
    /// millihertz.
    pub fn mode_shown(&self) -> (u32, u32, u32) {
        (
            self.mode.width,
            self.mode.height,
            self.mode.refresh_millihertz,
        )
    }

    pub fn size(&self) -> (u32, u32) {
        (self.mode.width, self.mode.height)
    }

    /// The image to draw the next frame into.
    pub fn back(&self) -> &Target {
        &self.targets[self.back].0
    }

    /// Adds a frame's damage, `rects` or all of the output when `whole`,
    /// to that of each image.
    /// The image that the last frame was drawn into does not hold it all
    /// (the drawing failed): the next frame draws all of it and names all
    /// of the output as damaged.
    pub fn invalidate(&mut self) {
        self.damage[self.back] = None;
        self.lost = true;
    }

    pub fn add_damage(&mut self, rects: &[crate::server::Rect], whole: bool) {
        for damage in &mut self.damage {
            if whole {
                *damage = None;
                continue;
            }
            // An image that is not shown for long lacks so many rectangles
            // that drawing all of it is cheaper.
            let too_many = damage.as_mut().is_some_and(|d| {
                d.extend_from_slice(rects);
                d.len() > LACK_MAX
            });
            if too_many {
                *damage = None;
            }
        }
    }

    /// What the image to draw the next frame into lacks: rectangles, or
    /// None for all of it.
    pub fn back_damage(&self) -> Option<Vec<crate::server::Rect>> {
        self.damage[self.back]
            .as_deref()
            .map(|rects| crate::server::coalesce_damage(rects, COALESCE_EXTRA))
    }

    /// Shows the image that the last frame was drawn into, which then
    /// lacks nothing, and returns once the display shows it. `changed` is
    /// what the frame changed, or None for all of the output.
    pub async fn show(&mut self, changed: Option<&[crate::server::Rect]>) -> Result<(), Status> {
        let (width, height) = self.size();
        let whole = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };

        let damage = match changed {
            None => vec![Rect { ..whole }],
            // Everything, when the display may lack an earlier commit.
            Some(_) if self.lost => vec![Rect { ..whole }],

            Some(rects) => crate::server::join_damage(rects, DAMAGE_MAX)
                .iter()
                .filter_map(|r| {
                    let (x0, y0) = (r.x.max(0) as u32, r.y.max(0) as u32);
                    let x1 = (r.x.saturating_add(r.width).max(0) as u32).min(width);
                    let y1 = (r.y.saturating_add(r.height).max(0) as u32).min(height);

                    (x1 > x0 && y1 > y0).then_some(Rect {
                        x: x0 as i32,
                        y: y0 as i32,
                        width: x1 - x0,
                        height: y1 - y0,
                    })
                })
                .collect(),
        };
        self.damage[self.back] = Some(Vec::new());

        let mut planes = vec![PlaneState {
            plane: self.plane,
            crtc: self.crtc,
            buffer: self.targets[self.back].1,
            src: Rect { ..whole },
            dst: Rect { ..whole },
            damage,
            acquire_sync: 0,
            acquire_value: 0,
        }];
        planes.extend(self.cursor_state());

        let commit = Commit {
            flags: CommitFlags(0),
            crtcs: vec![CrtcState {
                crtc: self.crtc,
                active: true,
                connector: self.connector,
                mode: Mode { ..self.mode },

                vrr: false,
                gamma: None,
                colorspace: Colorspace::Default,
                hdr: None,
            }],
            planes,
        };

        if let Err(status) = self.commit(commit).await {
            // What the commit meant to show may not be there.
            self.lost = true;
            return Err(status);
        }
        self.lost = false;
        self.shown_ok = true;

        if let Some(cursor) = &mut self.cursor {
            cursor.shown = cursor.want;
        }
        self.back = (self.back + 1) % self.targets.len();
        Ok(())
    }
}
