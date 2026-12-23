//! Scaling an image to cover an output (MIKSPEC-0075.R44): the scale that
//! fills the output with the proportions kept, and what lies beyond cut off
//! equally on both sides.

/// How many samples of the source one pixel of the result takes on a side,
/// at most.
const SAMPLES_MAX: usize = 4;

/// The pixels `source` of `width` by `height` scaled to cover `to_width` by
/// `to_height`. A pixel is of four bytes whose channels are treated alike.
/// The result of a size that the source has is the source, and a source with
/// no pixels gives none.
pub fn cover(
    source: &[u32],
    width: usize,
    height: usize,
    to_width: usize,
    to_height: usize,
) -> Vec<u32> {
    if width == 0 || height == 0 || to_width == 0 || to_height == 0 || source.len() < width * height
    {
        return Vec::new();
    }
    if (width, height) == (to_width, to_height) {
        return source[..width * height].to_vec();
    }

    // The scale, as the pixels of the result that one pixel of the source
    // covers, and where the result's first pixel lies in the scaled image.
    let scale = f64::max(
        to_width as f64 / width as f64,
        to_height as f64 / height as f64,
    );
    let cut_x = (width as f64 * scale - to_width as f64) / 2.0;
    let cut_y = (height as f64 * scale - to_height as f64) / 2.0;
    // A downscale averages the pixels that a pixel of the result covers.
    let samples = ((1.0 / scale).ceil() as usize).clamp(1, SAMPLES_MAX);

    let mut out = Vec::with_capacity(to_width * to_height);
    for y in 0..to_height {
        for x in 0..to_width {
            let mut sum = [0.0f64; 4];
            for sy in 0..samples {
                for sx in 0..samples {
                    let px = x as f64 + (sx as f64 + 0.5) / samples as f64;
                    let py = y as f64 + (sy as f64 + 0.5) / samples as f64;
                    let at = |p: f64, cut: f64, max: usize| {
                        (((p + cut) / scale) - 0.5).clamp(0.0, (max - 1) as f64)
                    };
                    let value = bilinear(
                        source,
                        width,
                        height,
                        at(px, cut_x, width),
                        at(py, cut_y, height),
                    );
                    for (s, v) in sum.iter_mut().zip(value) {
                        *s += v;
                    }
                }
            }

            let n = (samples * samples) as f64;
            let channel = |i: usize| (sum[i] / n).round().clamp(0.0, 255.0) as u32;
            out.push(channel(0) | channel(1) << 8 | channel(2) << 16 | channel(3) << 24);
        }
    }
    out
}

/// The channels of the source at the point (`x`, `y`), between the four
/// pixels around it.
fn bilinear(source: &[u32], width: usize, height: usize, x: f64, y: f64) -> [f64; 4] {
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(width - 1), (y0 + 1).min(height - 1));
    let (fx, fy) = (x - x0 as f64, y - y0 as f64);

    let mut value = [0.0; 4];
    for (i, v) in value.iter_mut().enumerate() {
        let channel = |px: usize, py: usize| f64::from((source[py * width + px] >> (8 * i)) & 0xff);
        let top = channel(x0, y0) * (1.0 - fx) + channel(x1, y0) * fx;
        let bottom = channel(x0, y1) * (1.0 - fx) + channel(x1, y1) * fx;
        *v = top * (1.0 - fy) + bottom * fy;
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(width: usize, height: usize, pixel: u32) -> Vec<u32> {
        vec![pixel; width * height]
    }

    #[test]
    fn keeps_an_image_of_the_size_of_the_output() {
        let source: Vec<u32> = (0..12).collect();
        assert_eq!(cover(&source, 4, 3, 4, 3), source);
    }

    #[test]
    fn gives_the_size_of_the_output_and_nothing_for_no_pixels() {
        assert_eq!(cover(&flat(10, 5, 7), 10, 5, 16, 9).len(), 144);
        assert_eq!(cover(&flat(40, 30, 7), 40, 30, 16, 9).len(), 144);
        assert!(cover(&[], 0, 0, 16, 9).is_empty());
        assert!(cover(&flat(2, 2, 1), 2, 2, 0, 9).is_empty());
        // A source that is shorter than it says is not read.
        assert!(cover(&flat(2, 2, 1)[..3], 2, 2, 4, 4).is_empty());
    }

    #[test]
    fn keeps_a_flat_colour() {
        let pixel = 0x80c0_4020;
        assert!(
            cover(&flat(10, 5, pixel), 10, 5, 16, 9)
                .iter()
                .all(|&p| p == pixel)
        );
        assert!(
            cover(&flat(64, 48, pixel), 64, 48, 16, 9)
                .iter()
                .all(|&p| p == pixel)
        );
    }

    /// The channel of `pixel` at `shift`.
    fn channel(pixel: u32, shift: u32) -> u32 {
        (pixel >> shift) & 0xff
    }

    #[test]
    fn crops_equally_on_both_sides_when_the_image_is_wider() {
        // Three columns, red, green, blue, scaled to a square of two by two:
        // the scale is 2, the width becomes 6, and the middle two of its
        // pixels remain, which lie between red and green, and between green
        // and blue, in the same way.
        let (r, g, b) = (0x0000_00ff, 0x0000_ff00, 0x00ff_0000);
        let out = cover(&[r, g, b], 3, 1, 2, 2);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0], out[2]);
        assert_eq!(out[1], out[3]);
        assert_eq!(channel(out[0], 16), 0);
        assert_eq!(channel(out[1], 0), 0);
        assert_eq!(channel(out[0], 0), channel(out[1], 16));
        assert!(channel(out[0], 8) > channel(out[0], 0));
    }

    #[test]
    fn crops_equally_above_and_below_when_the_image_is_taller() {
        let (r, g, b) = (0x0000_00ff, 0x0000_ff00, 0x00ff_0000);
        let out = cover(&[r, g, b], 1, 3, 2, 2);
        assert_eq!(out[0], out[1]);
        assert_eq!(out[2], out[3]);
        assert_eq!(channel(out[0], 16), 0);
        assert_eq!(channel(out[2], 0), 0);
        assert_eq!(channel(out[0], 0), channel(out[2], 16));
        assert!(channel(out[0], 8) > channel(out[0], 0));
    }

    #[test]
    fn averages_the_pixels_that_one_pixel_of_a_downscale_covers() {
        // A checkerboard of black and white at a quarter of its size gives
        // the grey between.
        let source: Vec<u32> = (0..16)
            .map(|i| {
                if (i / 4 + i % 4) % 2 == 0 {
                    0
                } else {
                    0xffff_ffff
                }
            })
            .collect();
        let out = cover(&source, 4, 4, 2, 2);
        for p in out {
            for shift in [0, 8, 16, 24] {
                let channel = (p >> shift) & 0xff;
                assert!((120..=135).contains(&channel), "{p:x}");
            }
        }
    }
}
