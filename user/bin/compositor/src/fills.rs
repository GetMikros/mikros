//! The pictures of the fills over the gaps of tile groups
//! (MIKSPEC-0074.R39): around the gap a soft shadow, over it nothing, so
//! that the haze that the shader puts under it shows, and in its middle the
//! indicator of the handle, 20 logical pixels wide and 60 long
//! (MIKSPEC-0074.R50).

/// How far the shadow reaches beyond the fill, in pixels.
pub const MARGIN: i32 = 12;

/// The radius of the corners of a fill, whose shadow follows them
/// (MIKSPEC-0074.R42).
pub const RADIUS: i32 = 10;

/// The strength of the shadow at the edge of the fill.
const SHADOW: f32 = 0.22;

/// The indicator's width and length and how opaque it is.
const WIDTH: f32 = 20.0;
const LENGTH: i32 = 60;
const INDICATOR: f32 = 0.9;

/// The pixels of the picture of a fill for a gap of `width` by `height`
/// pixels, `vertical` when it is taller than wide: premultiplied ARGB8888,
/// rows of `width + 2 * MARGIN`.
pub fn pixels(width: i32, height: i32, vertical: bool) -> Vec<u32> {
    let (w, h) = (width + 2 * MARGIN, height + 2 * MARGIN);
    let mut out = Vec::with_capacity((w * h) as usize);

    // The indicator is a segment, as long as the gap lets it be and
    // centered on it.
    let length = LENGTH.min(if vertical { height } else { width });
    let (cx, cy) = (
        MARGIN as f32 + width as f32 / 2.0,
        MARGIN as f32 + height as f32 / 2.0,
    );
    let half = (length as f32 - WIDTH).max(0.0) / 2.0;

    for y in 0..h {
        for x in 0..w {
            let inside =
                (MARGIN..MARGIN + width).contains(&x) && (MARGIN..MARGIN + height).contains(&y);

            let alpha = if inside {
                // The distance from the centre of the pixel to the segment.
                let (px, py) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let (along, across) = if vertical { (py, px) } else { (px, py) };
                let past = (along.abs() - half).max(0.0);
                let d = (past * past + across * across).sqrt();
                let cover = (WIDTH / 2.0 + 0.5 - d).clamp(0.0, 1.0);
                (cover * INDICATOR, true)
            } else {
                // The distance from the centre of the pixel to the rounded
                // rectangle of the fill.
                let radius = (RADIUS as f32).min(width.min(height) as f32 / 2.0);
                let half = (width as f32 / 2.0, height as f32 / 2.0);
                let q = (
                    (x as f32 + 0.5 - cx).abs() - (half.0 - radius),
                    (y as f32 + 0.5 - cy).abs() - (half.1 - radius),
                );
                let d =
                    (q.0.max(0.0).hypot(q.1.max(0.0)) + q.0.max(q.1).min(0.0) - radius).max(0.0);
                let falloff = (1.0 - d / MARGIN as f32).clamp(0.0, 1.0);
                (SHADOW * falloff * falloff, false)
            };

            let (a, white) = alpha;
            let byte = (a * 255.0).round() as u32;
            // Premultiplied: the indicator is white, the shadow black.
            out.push(if white {
                (byte << 24) | (byte << 16) | (byte << 8) | byte
            } else {
                byte << 24
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pixels: &[u32], width: i32, x: i32, y: i32) -> u32 {
        pixels[(y * (width + 2 * MARGIN) + x) as usize]
    }

    #[test]
    fn the_picture_has_a_shadow_around_and_the_indicator_in_the_middle() {
        let (w, h) = (6, 200);
        let pixels = pixels(w, h, true);
        assert_eq!(pixels.len() as i32, (w + 2 * MARGIN) * (h + 2 * MARGIN));

        // At the edge of the fill the shadow is at its strongest, black and
        // see-through, and it fades to nothing at the margin's end.
        let edge = at(&pixels, w, MARGIN - 1, MARGIN + 100);
        assert_eq!(edge & 0x00ff_ffff, 0);
        assert!(edge >> 24 > 20, "{edge:x}");
        assert_eq!(at(&pixels, w, 0, MARGIN + 100), 0);
        // In the fill, off the indicator, nothing is drawn.
        assert_eq!(at(&pixels, w, MARGIN, MARGIN + 10), 0);
        // The middle of the gap holds the white indicator.
        let middle = at(&pixels, w, MARGIN + 3, MARGIN + 100);
        assert_eq!(middle >> 24, 230, "{middle:x}");
        assert_eq!(middle & 0xff, 230);
        // It is 60 long: 29 pixels above and below its middle are on it, and
        // 40 are not.
        assert!(at(&pixels, w, MARGIN + 3, MARGIN + 100 - 28) >> 24 > 100);
        assert_eq!(at(&pixels, w, MARGIN + 3, MARGIN + 100 - 40), 0);
    }

    #[test]
    fn a_horizontal_gap_has_a_horizontal_indicator() {
        let (w, h) = (200, 6);
        let pixels = pixels(w, h, false);
        assert!(at(&pixels, w, MARGIN + 100, MARGIN + 3) >> 24 > 200);
        assert_eq!(at(&pixels, w, MARGIN + 10, MARGIN + 3), 0);
    }

    #[test]
    fn a_short_gap_has_a_shorter_indicator() {
        let pixels = pixels(6, 20, true);
        assert!(at(&pixels, 6, MARGIN + 3, MARGIN + 10) >> 24 > 200);
    }
}
