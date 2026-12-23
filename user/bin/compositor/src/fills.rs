//! The pictures of the fills over the gaps of tile groups
//! (MIKSPEC-0110.R25): around the gap a soft shadow, over it nothing, so
//! that the haze that the shader puts under it shows, and in its middle the
//! indicator of the handle, 3 logical pixels wide and 60 long
//! (MIKSPEC-0110.R25).

/// How far the shadow reaches beyond the fill, in pixels.
pub const MARGIN: i32 = 12;

/// The radius of the corners of a fill, whose shadow follows them
/// (MIKSPEC-0074.R56).
pub const RADIUS: i32 = 6;

/// The strength of the shadow at the edge of the fill.
const SHADOW: f32 = 0.22;

/// The indicator's width and length and how opaque it is.
const WIDTH: f32 = 3.0;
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

/// The width of the line of the outline of a preview, in logical pixels.
/// The width of the line, and the radii of the outlines, are choices of the
/// compositor.
pub const OUTLINE: i32 = 2;

/// The pixels of the outline of a rectangle of `width` by `height` pixels
/// whose corners have the radius `radius`, drawn in `colour`: premultiplied
/// ARGB8888, rows of `width`, a line of `OUTLINE` pixels along the edge, the
/// inside and the outside see-through.
pub fn outline(width: i32, height: i32, radius: i32, colour: [u8; 3]) -> Vec<u32> {
    let radius = (radius as f32).min(width.min(height) as f32 / 2.0);
    let half = (width as f32 / 2.0, height as f32 / 2.0);
    let mut out = Vec::with_capacity((width.max(0) * height.max(0)) as usize);

    for y in 0..height {
        for x in 0..width {
            // The signed distance from the centre of the pixel to the
            // rounded rectangle: negative inside.
            let q = (
                (x as f32 + 0.5 - half.0).abs() - (half.0 - radius),
                (y as f32 + 0.5 - half.1).abs() - (half.1 - radius),
            );
            let d = q.0.max(0.0).hypot(q.1.max(0.0)) + q.0.max(q.1).min(0.0) - radius;

            // The line lies between `OUTLINE` pixels inside the edge and the
            // edge, with a pixel's width of coverage at each side.
            let inner = (d + OUTLINE as f32 + 0.5).clamp(0.0, 1.0);
            let outer = (0.5 - d).clamp(0.0, 1.0);
            let alpha = inner * outer;

            let channel = |c: u8| (f32::from(c) * alpha).round() as u32;
            let byte = (alpha * 255.0).round() as u32;
            out.push(
                (byte << 24)
                    | (channel(colour[0]) << 16)
                    | (channel(colour[1]) << 8)
                    | channel(colour[2]),
            );
        }
    }
    out
}

/// The pixels of the drop shadow of a rounded rectangle of `width` by
/// `height` pixels with the corner radius `radius`: premultiplied ARGB8888,
/// black, rows of `width + 2 * blur`, so that the rectangle lies `blur`
/// pixels in from each edge. The alpha is `strength` at the edge of the
/// rectangle and falls off smoothly to nothing `blur` pixels outside it.
pub fn shadow(width: i32, height: i32, radius: i32, blur: i32, strength: f32) -> Vec<u32> {
    let (w, h) = (width + 2 * blur, height + 2 * blur);
    let radius = (radius as f32).min(width.min(height) as f32 / 2.0);
    let half = (width as f32 / 2.0, height as f32 / 2.0);
    let mut out = Vec::with_capacity((w.max(0) * h.max(0)) as usize);

    for y in 0..h {
        for x in 0..w {
            let q = (
                (x as f32 + 0.5 - blur as f32 - half.0).abs() - (half.0 - radius),
                (y as f32 + 0.5 - blur as f32 - half.1).abs() - (half.1 - radius),
            );
            let d = q.0.max(0.0).hypot(q.1.max(0.0)) + q.0.max(q.1).min(0.0) - radius;
            let falloff = (1.0 - d.max(0.0) / blur.max(1) as f32).clamp(0.0, 1.0);
            let alpha = strength * falloff * falloff;
            out.push(((alpha * 255.0).round() as u32) << 24);
        }
    }
    out
}

/// How opaque the fill of a hovered slot of the layout picker is.
const FILLED: f32 = 0.5;

/// The pixels of a rounded rectangle of `width` by `height` pixels with the
/// corner radius `radius`, filled with `colour` at the opacity `FILLED`:
/// premultiplied ARGB8888, rows of `width`, the outside see-through.
pub fn filled(width: i32, height: i32, radius: i32, colour: [u8; 3]) -> Vec<u32> {
    let radius = (radius as f32).min(width.min(height) as f32 / 2.0);
    let half = (width as f32 / 2.0, height as f32 / 2.0);
    let mut out = Vec::with_capacity((width.max(0) * height.max(0)) as usize);

    for y in 0..height {
        for x in 0..width {
            let q = (
                (x as f32 + 0.5 - half.0).abs() - (half.0 - radius),
                (y as f32 + 0.5 - half.1).abs() - (half.1 - radius),
            );
            let d = q.0.max(0.0).hypot(q.1.max(0.0)) + q.0.max(q.1).min(0.0) - radius;
            let alpha = (0.5 - d).clamp(0.0, 1.0) * FILLED;

            let channel = |c: u8| (f32::from(c) * alpha).round() as u32;
            let byte = (alpha * 255.0).round() as u32;
            out.push(
                (byte << 24)
                    | (channel(colour[0]) << 16)
                    | (channel(colour[1]) << 8)
                    | channel(colour[2]),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filled_rectangle_is_half_opaque_inside_and_see_through_at_its_corner() {
        let pixels = filled(30, 20, 8, [200, 100, 50]);
        let at = |x: i32, y: i32| pixels[(y * 30 + x) as usize];
        assert_eq!(at(15, 10) >> 24, 128);
        assert_eq!((at(15, 10) >> 16) & 0xff, 100);
        assert_eq!(at(0, 0), 0);
        assert_eq!(at(29, 19), 0);
        // Premultiplied: no channel is above the alpha.
        for p in &pixels {
            assert!((p >> 16) & 0xff <= p >> 24);
        }
    }

    #[test]
    fn the_outline_is_a_line_along_the_edge_with_rounded_corners() {
        let (w, h) = (40, 30);
        let pixels = outline(w, h, 10, [200, 100, 50]);
        assert_eq!(pixels.len() as i32, w * h);
        let at = |x: i32, y: i32| pixels[(y * w + x) as usize];

        // The middle of each edge is the colour, whole.
        for (x, y) in [
            (20, 0),
            (20, 1),
            (20, 28),
            (20, 29),
            (0, 15),
            (1, 15),
            (38, 15),
        ] {
            let pixel = at(x, y);
            assert_eq!(pixel >> 24, 255, "{x},{y}: {pixel:x}");
            assert_eq!((pixel >> 16) & 0xff, 200);
        }
        // The inside is see-through, and so is the very corner, which the
        // radius cuts off.
        assert_eq!(at(20, 15), 0);
        assert_eq!(at(20, 3), 0);
        assert_eq!(at(0, 0), 0);
        assert_eq!(at(w - 1, h - 1), 0);
        // The curve is on the way: a pixel on the arc is partly covered.
        let arc = at(2, 2);
        assert!(
            arc >> 24 > 0 && arc >> 24 < 255 || at(3, 3) >> 24 > 0,
            "{arc:x}"
        );
    }

    #[test]
    fn the_outline_is_premultiplied_and_never_brighter_than_its_colour() {
        for pixel in outline(24, 24, 6, [10, 20, 30]) {
            let alpha = pixel >> 24;
            for shift in [16, 8, 0] {
                assert!((pixel >> shift) & 0xff <= alpha, "{pixel:x}");
            }
        }
    }

    #[test]
    fn a_rectangle_smaller_than_its_radius_is_still_an_outline() {
        let pixels = outline(8, 6, 10, [255, 255, 255]);
        assert!(pixels.iter().any(|p| p >> 24 == 255));
        assert_eq!(pixels[(3 * 8 + 4) as usize], 0);
        assert!(outline(0, 0, 6, [1, 2, 3]).is_empty());
    }

    #[test]
    fn the_drop_shadow_is_strongest_at_the_edge_and_gone_far_outside() {
        let (w, h, blur) = (40, 30, 10);
        let pixels = shadow(w, h, 8, blur, 0.5);
        let stride = w + 2 * blur;
        assert_eq!(pixels.len() as i32, stride * (h + 2 * blur));
        let at = |x: i32, y: i32| pixels[(y * stride + x) as usize] >> 24;

        // Just outside the edge is nearly the strength, further out less.
        let edge = at(blur + 20, blur - 1);
        assert!(edge > 100, "{edge}");
        assert!(at(blur + 20, blur - 5) < edge);
        assert!(at(blur + 20, 0) < at(blur + 20, blur - 5));
        // Far outside, at the corner of the picture, nothing.
        assert_eq!(at(0, 0), 0);
        // Black: no colour channel.
        assert!(pixels.iter().all(|p| p & 0x00ff_ffff == 0));
    }

    #[test]
    fn the_drop_shadow_is_symmetric() {
        let (w, h, blur) = (40, 30, 10);
        let pixels = shadow(w, h, 8, blur, 0.4);
        let (sw, sh) = (w + 2 * blur, h + 2 * blur);
        for y in 0..sh {
            for x in 0..sw {
                let a = pixels[(y * sw + x) as usize];
                assert_eq!(a, pixels[(y * sw + (sw - 1 - x)) as usize]);
                assert_eq!(a, pixels[((sh - 1 - y) * sw + x) as usize]);
            }
        }
    }

    #[test]
    fn a_shadow_without_blur_is_a_picture_of_the_rectangle_size() {
        assert_eq!(shadow(6, 4, 2, 0, 0.5).len(), 24);
    }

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
