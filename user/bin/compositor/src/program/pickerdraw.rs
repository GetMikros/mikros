//! Drawing the layout picker (MIKSPEC-0110.R21, MIKSPEC-0110.R29): the panel
//! over the haze, and over it the outline of each slot, with the hovered slot
//! filled in the accent. The pictures are those of outlines of previews, by
//! size, radius and colour, and a negative radius is the filled picture.

use super::imports::{ShadowKey, Store};
use super::render::{Layer, Under};
use crate::server::{PANEL_RADIUS, PickerView, Rect, Rounded, SLOT_RADIUS};

/// The colour of the outline of the panel and of the slots.
// TODO(MIKSPEC-0110.R29): this colour is a placeholder.
const LINE: [u8; 3] = [235, 235, 235];

/// The drop shadow of the panel: how far it reaches, how far down it lies,
/// how dark it is at the edge (in thousandths), and the mark that tells it
/// in the list of drawn outlines.
// TODO(MIKSPEC-0110.R29): the blur is a placeholder.
const SHADOW_BLUR: i32 = 24;
// TODO(MIKSPEC-0110.R29): the offset is a placeholder.
const SHADOW_OFFSET: i32 = 8;
// TODO(MIKSPEC-0110.R29): the strength is a placeholder.
const SHADOW_STRENGTH: u32 = 350;
// TODO(MIKSPEC-0110.R29): the colour is a placeholder; the shadow is black.
const SHADOW_MARK: f32 = 6.0;

/// The picture that a drawn rectangle is.
type Key = (i32, i32, i32, [u8; 3]);

/// The marks, in the opacity that the list of drawn outlines holds, of the
/// parts of the picker, which tell them from the outlines of previews.
const PANEL_MARK: f32 = 3.0;
const SLOT_MARK: f32 = 4.0;
const HOVER_MARK: f32 = 5.0;

/// What a part of the picker draws: its rectangle, its picture and its mark.
struct Part {
    rect: Rect,
    key: Key,
    mark: f32,
}

/// The parts of the picker in the order that they are drawn: the panel, the
/// slots, and the fill of the hovered slot.
fn parts(view: &PickerView, accent: [u8; 3]) -> Vec<Part> {
    let panel = view.panel.rect;
    let mut out = vec![Part {
        rect: panel,
        key: (panel.width, panel.height, PANEL_RADIUS, LINE),
        mark: PANEL_MARK,
    }];

    for thumb in &view.panel.thumbs {
        for slot in &thumb.slots {
            let r = slot.rect;
            out.push(Part {
                rect: r,
                key: (r.width, r.height, SLOT_RADIUS, LINE),
                mark: SLOT_MARK,
            });

            if view.hovered == Some((thumb.arrangement, slot.slot)) {
                out.push(Part {
                    rect: r,
                    key: (r.width, r.height, -SLOT_RADIUS, accent),
                    mark: HOVER_MARK,
                });
            }
        }
    }
    out
}

/// The pictures that the picker needs, for `Store::ensure_outlines`.
pub fn wanted(view: &PickerView, accent: [u8; 3]) -> Vec<Key> {
    parts(view, accent).into_iter().map(|p| p.key).collect()
}

/// The key of the picture of the drop shadow of the panel.
fn shadow_key(view: &PickerView) -> ShadowKey {
    let r = view.panel.rect;
    (
        r.width,
        r.height,
        PANEL_RADIUS,
        SHADOW_BLUR,
        SHADOW_STRENGTH,
    )
}

/// The rectangle that the drop shadow covers, with its margin.
fn shadow_rect(view: &PickerView) -> Rect {
    let r = view.panel.rect;
    Rect {
        x: r.x - SHADOW_BLUR,
        y: r.y - SHADOW_BLUR + SHADOW_OFFSET,
        width: r.width + 2 * SHADOW_BLUR,
        height: r.height + 2 * SHADOW_BLUR,
    }
}

/// The picture of the drop shadow that the picker needs, for
/// `Store::ensure_shadows`.
pub fn wanted_shadow(view: &PickerView) -> ShadowKey {
    shadow_key(view)
}

/// The rectangles of the picker as the list of drawn outlines holds them, so
/// that a frame is drawn again when they change. The shadow counts only when
/// `store` has its picture, so that a frame is drawn again once a picture
/// that could not be made is made.
pub fn drawn(view: &PickerView, accent: [u8; 3], store: &Store) -> Vec<(Rect, i32, u32)> {
    let radius = |p: &Part| p.key.2;
    let shadow = (shadow_rect(view), PANEL_RADIUS, SHADOW_MARK.to_bits());
    let made = store.shadows.contains_key(&shadow_key(view));
    made.then_some(shadow)
        .into_iter()
        .chain(
            parts(view, accent)
                .iter()
                .map(|p| (p.rect, radius(p), p.mark.to_bits())),
        )
        .collect()
}

/// The layers of the picker: the panel, whose haze `area` covers, and over
/// it the slots.
pub fn layers<'a>(
    view: &PickerView,
    store: &'a Store,
    accent: [u8; 3],
    area: &'a [Rounded],
) -> Vec<Layer<'a>> {
    let rect = shadow_rect(view);
    let shadow = store
        .shadows
        .get(&shadow_key(view))
        .and_then(|b| b.pixels())
        .map(|pixels| Layer {
            pixels,
            x: rect.x,
            y: rect.y,
            size: (rect.width, rect.height),
            extent: (rect.width, rect.height),

            source: None,
            under: Under::Haze,
            haze: &[],
            blur: &[],
            opacity: 1.0,
            dim: 0.0,
            clip: None,
        });

    shadow
        .into_iter()
        .chain(parts(view, accent).into_iter().filter_map(|part| {
            let pixels = store.outlines.get(&part.key)?.pixels()?;
            let panel = part.mark == PANEL_MARK;

            Some(Layer {
                pixels,
                x: part.rect.x,
                y: part.rect.y,
                size: (part.rect.width, part.rect.height),
                extent: (part.rect.width, part.rect.height),

                source: None,
                under: Under::Haze,
                haze: if panel { area } else { &[] },
                blur: &[],
                opacity: 1.0,
                dim: 0.0,
                clip: panel.then_some((part.rect, PANEL_RADIUS)),
            })
        }))
        .collect()
}
