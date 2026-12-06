//! The buffers and timelines of clients: buffers imported into the
//! renderer, and kernel timelines kept as handles, whose release points
//! the compositor reaches with the timeline system calls. The store also
//! holds the output's wallpaper, its pixels and a buffer of them that the
//! renderer draws, and its haze (MIKSPEC-0066.R18), made again whenever
//! the wallpaper or the theme's scheme changes, with the one before it
//! while the new one fades in.

use super::host::HostBuffer;
use super::render::{ClientBuffer, Renderer};
use crate::haze::Look;
use crate::server::{BufferId, Imports, Layout, Memory, Point, Rect, TimelineId};
use crate::settings::File;
use crate::wayland::wire::Fd;
use std::collections::BTreeMap;

/// The DRM formats of the buffers that the renderer draws, and the
/// linear modifier, which is the only one.
pub const FORMATS: [(u32, u64); 2] = [(XRGB8888, LINEAR), (ARGB8888, LINEAR)];
const XRGB8888: u32 = 0x3432_5258;
const ARGB8888: u32 = 0x3432_5241;
const LINEAR: u64 = 0;
/// The kernel's object type of a timeline.
const OBJECT_TIMELINE: u32 = 14;

/// How many pictures of outlines of previews are kept before those that a
/// frame does not want are forgotten.
const OUTLINES_KEPT: usize = 12;

/// How many pictures of drop shadows are kept before those that a frame
/// does not want are forgotten.
const SHADOWS_KEPT: usize = 4;

/// What makes a picture of a drop shadow: width, height, corner radius,
/// blur, and the strength in thousandths.
pub type ShadowKey = (i32, i32, i32, i32, u32);

/// The imported buffers and timelines, by the IDs the server knows them by,
/// and the output's wallpaper and haze.
#[derive(Default)]
pub struct Store {
    pub buffers: BTreeMap<BufferId, ClientBuffer>,
    pub wallpaper: Option<Wallpaper>,
    pub haze: Option<Haze>,

    /// The keys of the theme that make the haze.
    pub look: Look,
    /// The pictures of the fills over gaps, by the size of the gap and
    /// whether it is vertical.
    pub fills: BTreeMap<(i32, i32, bool), HostBuffer>,
    /// The fills that the last frame drew, which a frame draws all of the
    /// output again when they change.
    pub fills_drawn: Vec<(Rect, u32)>,
    /// How far the dim of the wallpaper had come in the last frame
    /// (MIKSPEC-0074.R48), which a frame draws all of the output again when
    /// it changes.
    pub dim_drawn: f32,
    /// The pictures of the outlines of previews, by size, radius and colour.
    pub outlines: BTreeMap<(i32, i32, i32, [u8; 3]), HostBuffer>,
    /// The outlines that the last frame drew, which a frame draws all of the
    /// output again when they change.
    pub outlines_drawn: Vec<(Rect, i32, u32)>,
    /// The pictures of drop shadows, by size, radius, blur and strength.
    pub shadows: BTreeMap<ShadowKey, HostBuffer>,
    /// Whether the haze changed, which changes all of the output.
    pub damaged_all: bool,
    /// The size of the mode of the output, which the wallpaper is scaled
    /// to, once a frame has shown it.
    output: Option<(u32, u32)>,
    timelines: BTreeMap<TimelineId, Fd>,
    next: u64,
}

/// The wallpaper that the `desktop` handed over, and the picture that the
/// compositor draws, which is the image scaled to cover the output
/// (MIKSPEC-0075.R44).
pub struct Wallpaper {
    /// The image as the `desktop` gave it and its size.
    source: Vec<u32>,
    size: (u32, u32),
    /// The picture's pixels, which are `source` when it has the output's
    /// size, so that nothing is held twice.
    fitted: Option<Vec<u32>>,
    pub buffer: HostBuffer,
}

impl Wallpaper {
    fn pixels(&self) -> &[u32] {
        self.fitted.as_deref().unwrap_or(&self.source)
    }
}

/// The output's haze, the one before it while the new one fades in, and
/// when the new one was made, in nanoseconds of the monotonic clock.
pub struct Haze {
    pub new: HostBuffer,
    pub old: Option<HostBuffer>,
    pub made: i64,
}

impl Store {
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// How many timelines the store holds.
    pub fn timelines_held(&self) -> usize {
        self.timelines.len()
    }

    /// The handle of the timeline `id`, while the server knows it.
    pub fn timeline(&self, id: TimelineId) -> Option<u32> {
        self.timelines.get(&id).map(|t| t.as_raw_handle())
    }

    /// Makes the haze of the wallpaper again, with the scheme, keeping the
    /// last one to fade from.
    pub fn remake_haze(&mut self, renderer: &Renderer) {
        let Some(wallpaper) = &self.wallpaper else {
            return;
        };
        let (width, height) = (wallpaper.buffer.width, wallpaper.buffer.height);
        let (w, h) = (width as usize, height as usize);

        let started = mikros_rt::objects::now();
        let pixels = crate::haze::haze(wallpaper.pixels(), w, h, w, self.look);
        mikros_rt::log!(
            Info,
            "compositor: made the haze of {width}x{height} in {} ms",
            (mikros_rt::objects::now() - started) / 1_000_000
        );
        let new = match renderer.host_pixels(&pixels, width, height) {
            Ok(new) => new,
            Err(e) => {
                mikros_rt::log!(Error, "compositor: making the haze: {e:?}");
                return;
            }
        };

        let made = mikros_rt::objects::now();
        let old = match self.haze.take() {
            Some(haze) => {
                if let Some(older) = haze.old {
                    renderer.forget_host(older);
                }
                Some(haze.new)
            }
            None => None,
        };

        self.haze = Some(Haze { new, old, made });
        self.damaged_all = true;
    }

    /// Makes the wallpaper of `source`, of `size`, scaled to cover the
    /// output, the wallpaper that is drawn, and makes the haze again.
    fn install_wallpaper(
        &mut self,
        renderer: &Renderer,
        source: Vec<u32>,
        size: (u32, u32),
    ) -> Result<(), String> {
        let (out_width, out_height) = self.output.unwrap_or(size);
        let fitted = ((out_width, out_height) != size).then(|| {
            let (w, h) = (size.0 as usize, size.1 as usize);
            crate::cover::cover(&source, w, h, out_width as usize, out_height as usize)
        });

        let pixels = fitted.as_deref().unwrap_or(&source);
        let buffer = renderer
            .host_picture(pixels, out_width, out_height, false)
            .map_err(|e| format!("{e:?}"))?;
        let wallpaper = Wallpaper {
            source,
            size,
            fitted,
            buffer,
        };

        if let Some(old) = self.wallpaper.replace(wallpaper) {
            renderer.forget_host(old.buffer);
        }
        self.remake_haze(renderer);
        Ok(())
    }

    /// Tells the store the size of the output's mode, and scales the
    /// wallpaper to it again when that changed.
    pub fn fit_output(&mut self, renderer: &Renderer, width: u32, height: u32) {
        if self.output == Some((width, height)) {
            return;
        }
        self.output = Some((width, height));
        if let Some(old) = self.wallpaper.take() {
            let (source, size) = (old.source, old.size);
            renderer.forget_host(old.buffer);
            if let Err(e) = self.install_wallpaper(renderer, source, size) {
                mikros_rt::log!(Error, "compositor: scaling the wallpaper: {e}");
            }
        }
    }

    /// Makes the picture of a fill over a gap of `width` by `height`
    /// pixels, if there is none yet.
    pub fn ensure_fill(&mut self, renderer: &Renderer, width: i32, height: i32, vertical: bool) {
        let key = (width, height, vertical);
        if self.fills.contains_key(&key) {
            return;
        }

        // A drag makes a picture for each size that the gap is.
        if self.fills.len() >= 8 {
            for (_, old) in std::mem::take(&mut self.fills) {
                renderer.forget_host(old);
            }
        }
        let pixels = crate::fills::pixels(width, height, vertical);
        let side = 2 * crate::fills::MARGIN;
        match renderer.host_picture(&pixels, (width + side) as u32, (height + side) as u32, true) {
            Ok(picture) => {
                self.fills.insert(key, picture);
            }
            Err(e) => mikros_rt::log!(Error, "compositor: making a fill: {e:?}"),
        }
    }

    /// Makes the pictures of the outlines `wanted`, which are the size, the
    /// radius and the colour of each, where there are none yet, and forgets
    /// those that a frame does not want when many are kept: a drag shows
    /// outlines of a few sizes, but the output and the accent change them
    /// over time.
    pub fn ensure_outlines(&mut self, renderer: &Renderer, wanted: &[(i32, i32, i32, [u8; 3])]) {
        for &key in wanted {
            if self.outlines.contains_key(&key) {
                continue;
            }
            let (width, height, radius, colour) = key;
            // A negative radius stands for the picture filled with the colour.
            let pixels = if radius < 0 {
                crate::fills::filled(width, height, -radius, colour)
            } else {
                crate::fills::outline(width, height, radius, colour)
            };
            match renderer.host_picture(&pixels, width as u32, height as u32, true) {
                Ok(picture) => {
                    self.outlines.insert(key, picture);
                }
                Err(e) => mikros_rt::log!(Error, "compositor: making an outline: {e:?}"),
            }
        }
        if self.outlines.len() > OUTLINES_KEPT {
            self.forget_outlines_but(renderer, wanted);
        }
    }

    /// Makes the pictures of the drop shadows `wanted`, where there are none
    /// yet, and forgets those that a frame does not want when many are kept.
    pub fn ensure_shadows(&mut self, renderer: &Renderer, wanted: &[ShadowKey]) {
        for &key in wanted {
            let (width, height, radius, blur, strength) = key;
            if self.shadows.contains_key(&key) {
                continue;
            }
            let pixels =
                crate::fills::shadow(width, height, radius, blur, strength as f32 / 1000.0);
            let size = ((width + 2 * blur) as u32, (height + 2 * blur) as u32);
            match renderer.host_picture(&pixels, size.0, size.1, true) {
                Ok(picture) => {
                    self.shadows.insert(key, picture);
                }
                Err(e) => mikros_rt::log!(Error, "compositor: making a shadow: {e:?}"),
            }
        }
        if self.shadows.len() > SHADOWS_KEPT {
            self.forget_shadows_but(renderer, wanted);
        }
    }

    /// Forgets the pictures of drop shadows that are not `wanted`.
    fn forget_shadows_but(&mut self, renderer: &Renderer, wanted: &[ShadowKey]) {
        let old: Vec<_> = self
            .shadows
            .keys()
            .filter(|k| !wanted.contains(k))
            .copied()
            .collect();
        for key in old {
            if let Some(picture) = self.shadows.remove(&key) {
                renderer.forget_host(picture);
            }
        }
    }

    /// Forgets the pictures of outlines that are not `wanted`.
    fn forget_outlines_but(&mut self, renderer: &Renderer, wanted: &[(i32, i32, i32, [u8; 3])]) {
        let old: Vec<_> = self
            .outlines
            .keys()
            .filter(|k| !wanted.contains(k))
            .copied()
            .collect();
        for key in old {
            if let Some(picture) = self.outlines.remove(&key) {
                renderer.forget_host(picture);
            }
        }
    }

    /// Forgets the haze before the new one once that one has faded in.
    pub fn faded_in(&mut self, renderer: &Renderer) {
        if let Some(old) = self.haze.as_mut().and_then(|h| h.old.take()) {
            renderer.forget_host(old);
        }
    }

    /// Reaches `point`, a release point of a buffer that no frame reads
    /// any more.
    pub fn reach(&self, point: Point) {
        if let Some(timeline) = self.timeline(point.timeline) {
            // SAFETY: the call takes no pointers. A value below the
            // timeline's, which a client could have signalled, fails
            // harmlessly.
            let _ = unsafe { mikros_rt::sys::timeline_signal(timeline, point.value) };
        }
    }
}

/// The path of the user's settings file `file`, below the home folder that
/// the session manager gives.
pub fn user_settings(file: File) -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    let relative = match file {
        File::Theme => crate::theme::USER,
        File::Shell => crate::shellconf::USER,
        File::Accessibility => crate::accessibility::USER,
    };
    Some(format!("{home}/{relative}"))
}

/// The store, with the renderer that imports buffers into it.
pub struct Importer<'a> {
    pub renderer: &'a Renderer,
    pub store: &'a mut Store,
}

impl Imports for Importer<'_> {
    fn buffer(&mut self, memory: Memory, handle: Fd, layout: Layout) -> Option<BufferId> {
        if !FORMATS.contains(&(layout.format, layout.modifier)) {
            return None;
        }
        let shape = (layout.width, layout.height, layout.stride, layout.offset);
        let alpha = layout.format == ARGB8888;

        let buffer = self
            .renderer
            .import(handle, memory == Memory::Token, shape, alpha)
            .ok()?;
        let id = self.store.id();
        self.store.buffers.insert(id, buffer);
        Some(id)
    }

    fn timeline(&mut self, handle: Fd) -> Option<TimelineId> {
        let mut record = [0u8; 24];
        let len = mikros_rt::objects::info(handle.as_raw_handle(), 1, &mut record).ok()?;
        let kind = u32::from_ne_bytes(record[16..20].try_into().expect("four bytes"));
        if len < record.len() || kind != OBJECT_TIMELINE {
            return None;
        }
        let id = self.store.id();
        self.store.timelines.insert(id, handle);
        Some(id)
    }

    fn drop_buffer(&mut self, buffer: BufferId) {
        if let Some(buffer) = self.store.buffers.remove(&buffer) {
            self.renderer.forget(buffer);
        }
    }

    fn drop_timeline(&mut self, timeline: TimelineId) {
        self.store.timelines.remove(&timeline);
    }

    fn memory(&mut self, bytes: &[u8]) -> Option<Fd> {
        let size = (bytes.len() as u64).next_multiple_of(4096);
        let memory = mikros_rt::objects::memory(size, 0).ok()?;
        mikros_rt::objects::write_memory(memory.raw(), 0, bytes).ok()?;
        // SAFETY: the handle is ours, and is handed over once.
        Some(unsafe { Fd::from_raw_handle(memory.into_raw()) })
    }

    fn read_settings(&mut self, file: File) -> Option<String> {
        let text = std::fs::read(user_settings(file)?).ok()?;
        Some(String::from_utf8_lossy(&text).into_owned())
    }

    fn write_settings(&mut self, file: File, text: &str) -> bool {
        let Some(path) = user_settings(file) else {
            return false;
        };
        // A new file in the same folder that replaces the old one by
        // renaming (MIKSPEC-0082.R6).
        let new = format!("{path}.new");
        let written = std::path::Path::new(&path)
            .parent()
            .is_none_or(|folder| std::fs::create_dir_all(folder).is_ok())
            && std::fs::write(&new, text).is_ok()
            && std::fs::rename(&new, &path).is_ok();
        if !written {
            let _ = std::fs::remove_file(&new);
        }
        written
    }

    fn remove_settings(&mut self, file: File) -> bool {
        user_settings(file).is_some_and(|path| match std::fs::remove_file(path) {
            Ok(()) => true,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        })
    }

    fn set_wallpaper(&mut self, buffer: BufferId) -> bool {
        let Some(source) = self.store.buffers.get(&buffer) else {
            return false;
        };
        let size = (source.width, source.height);
        let installed = match self.renderer.read(source) {
            Ok(pixels) => self.store.install_wallpaper(self.renderer, pixels, size),
            Err(e) => Err(format!("{e:?}")),
        };

        if let Err(e) = &installed {
            mikros_rt::log!(Error, "compositor: copying the wallpaper: {e}");
        }
        installed.is_ok()
    }
}
