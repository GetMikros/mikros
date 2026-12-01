//! The haze of an output (MIKSPEC-0066.R47): a copy of its wallpaper,
//! blurred, adapted to the wallpaper, tinted with the theme's scheme and
//! given a noise, made on the CPU only when the wallpaper or the theme
//! changes. The copy is made at a quarter of
//! the output's size, blurred there with three box blurs, which together
//! come close to a Gaussian, tinted, and scaled back up to the output's
//! size with bilinear filtering, so that the renderer takes the pixel at
//! an output position as it is. Its values follow the shell's designs: a
//! background blur of 96 pixels, and white at 70% and then at 30% over it
//! in the light scheme, black at 65% and then at 32% in the dark one, which
//! the adaptation then changes within its limits.

use crate::theme::{Scheme, Theme};
use std::time::Duration;

/// How long a new haze takes to replace the old one.
pub const FADE: Duration = Duration::from_millis(250);

/// The factor by which the copy is smaller than the output while it is
/// blurred.
const SCALE: usize = 4;

/// The radius of each box blur at the reduced size. Three boxes 49 pixels
/// wide come close to a Gaussian of a standard deviation of 24 pixels
/// there, 98 at the output's size: stronger than the design's blur, which
/// read as too weak over a wallpaper.
const RADIUS: usize = 24;

/// The colour of the tint: white in the light scheme and black in the dark
/// one (MIKSPEC-0066.R47).
fn tint(scheme: Scheme) -> f32 {
    match scheme {
        Scheme::Light => 255.0,
        Scheme::Dark => 0.0,
    }
}

/// The flat colour, as XRGB8888, under haze of a window that is not
/// focused and on an output without a wallpaper.
pub fn flat(scheme: Scheme) -> u32 {
    match scheme {
        Scheme::Light => 0x00ed_eded,
        Scheme::Dark => 0x0011_1111,
    }
}

/// The translucent colour, as premultiplied ARGB8888, under blur, which
/// the CPU driver draws instead of blurring what lies beneath: the first
/// layer of the haze's fill, white at 70% or black at 65%.
pub fn translucent(scheme: Scheme) -> u32 {
    match scheme {
        Scheme::Light => 0xb3b3_b3b3,
        Scheme::Dark => 0xa600_0000,
    }
}

/// What the haze depends on besides the wallpaper: the keys of the theme
/// that make it (MIKSPEC-0066.R48).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub scheme: Scheme,
    /// The amplitude of the noise in percent of the full range of a colour.
    pub noise: u32,
    /// How much of the colour correction applies, from 0 to 100.
    pub vibrancy: u32,
    /// How see-through the tint is, from 0 to 100.
    pub transparency: u32,
}

impl Look {
    /// The look that the theme asks for.
    pub fn of(theme: &Theme) -> Look {
        Look {
            scheme: theme.scheme,
            noise: theme.noise,
            vibrancy: theme.vibrancy,
            transparency: theme.material_transparency,
        }
    }
}

impl Default for Look {
    fn default() -> Look {
        Look {
            scheme: Scheme::default(),
            noise: 2,
            vibrancy: 50,
            transparency: 50,
        }
    }
}

/// The limits of the values that the adaptation gives
/// (MIKSPEC-0066.R47).
const STRENGTH: (f32, f32) = (0.2, 0.9);
const EXPOSURE: (f32, f32) = (0.6, 1.4);
const CONTRAST: (f32, f32) = (0.8, 1.2);
const SATURATION: (f32, f32) = (0.7, 1.3);

/// The strength that the tint starts at before the contrast of text raises
/// it: between the weakest that the limits allow, which is too thin to
/// read as a material, and the 79% of the design's fills, which is too thick.
const START: f32 = 0.7;

/// The contrast that text and icons need to the colour of a material, with a
/// small margin over 4.5 for the rounding of the pixels and the noise
/// (MIKSPEC-0066.R47).
const NEEDED: f32 = 4.5 * 1.03;

/// The factors that the adaptation gives, which the copy is corrected
/// with.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Factors {
    exposure: f32,
    contrast: f32,
    saturation: f32,
}

impl Factors {
    /// The factors of a wallpaper whose copy has the average luminance
    /// `luminance` and the average saturation `saturation`: a dark one is
    /// lifted and a bright one lowered, a flat one gets more contrast and a
    /// vivid one less, a dull one more saturation and a vivid one less.
    fn adapted(luminance: f32, saturation: f32) -> Factors {
        let clamp = |v: f32, (low, high): (f32, f32)| v.clamp(low, high);
        Factors {
            exposure: clamp(1.0 + (0.5 - luminance.sqrt()) * 0.8, EXPOSURE),
            contrast: clamp(1.2 - 0.4 * saturation, CONTRAST),
            saturation: clamp(1.3 - 0.3 * saturation, SATURATION),
        }
    }

    /// The factors with the correction scaled by `vibrancy`, from 0 to 100
    /// (MIKSPEC-0066.R47): 0 applies none, 50 all and 100 twice as much.
    fn scaled(self, vibrancy: u32) -> Factors {
        let scale = |f: f32| 1.0 + (f - 1.0) * vibrancy as f32 / 50.0;
        Factors {
            exposure: scale(self.exposure),
            contrast: scale(self.contrast),
            saturation: scale(self.saturation),
        }
    }

    /// `c`, in the range of a colour, corrected: its exposure, its contrast
    /// about the middle and its saturation about its grey.
    fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        let c = c.map(|v| v * self.exposure);
        let c = c.map(|v| (v - 127.5) * self.contrast + 127.5);
        let grey = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        c.map(|v| (grey + (v - grey) * self.saturation).clamp(0.0, 255.0))
    }
}

/// The relative luminance of WCAG 2 of a colour in the range of a colour.
fn luminance(c: [f32; 3]) -> f32 {
    let [r, g, b] = c.map(|v| {
        let v = v / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// The saturation of a colour, from 0 to 1, as the one of HSV.
fn saturation(c: [f32; 3]) -> f32 {
    let (high, low) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    if high <= 0.0 {
        0.0
    } else {
        (high - low) / high
    }
}

/// The contrast ratio of WCAG 2 between the colour of text and icons of the
/// scheme, black for the light one and white for the dark one, and `c`.
fn contrast_to_text(scheme: Scheme, c: [f32; 3]) -> f32 {
    let text: f32 = match scheme {
        Scheme::Light => 0.0,
        Scheme::Dark => 1.0,
    };
    let other = luminance(c);
    (text.max(other) + 0.05) / (text.min(other) + 0.05)
}

/// The strength of the tint after `transparency`, from 0 to 100, which 0
/// makes the tint alone, 50 leaves as it is and 100 removes
/// (MIKSPEC-0066.R47).
fn with_transparency(strength: f32, transparency: u32) -> f32 {
    let t = transparency as f32;
    if t <= 50.0 {
        strength + (1.0 - strength) * (50.0 - t) / 50.0
    } else {
        strength * (100.0 - t) / 50.0
    }
}

/// The averages of the colours of `small`, as a colour, and the average
/// luminance and saturation of its pixels.
fn averages(small: &[[f32; 3]]) -> ([f32; 3], f32, f32) {
    let n = small.len().max(1) as f32;
    let (mut sum, mut light, mut vivid) = ([0.0; 3], 0.0, 0.0);
    for &c in small {
        (0..3).for_each(|k| sum[k] += c[k]);
        light += luminance(c);
        vivid += saturation(c);
    }
    (sum.map(|s| s / n), light / n, vivid / n)
}

/// The weakest strength of the tint from `START` up, within its limits,
/// with which the colour of text keeps its contrast with `average`, the
/// average colour of the adapted copy, or none when the limits do not allow
/// any.
fn strength_for(scheme: Scheme, tint: f32, average: [f32; 3]) -> Option<f32> {
    let mut strength = START;
    loop {
        let mixed = average.map(|c| c * (1.0 - strength) + tint * strength);
        if contrast_to_text(scheme, mixed) >= NEEDED {
            return Some(strength);
        }
        if strength >= STRENGTH.1 {
            return None;
        }
        strength = (strength + 0.01).min(STRENGTH.1);
    }
}

/// A value of the noise, from -1 to 1, at a pixel: one fixed pattern, which
/// is the same in every frame and every copy.
fn pattern(x: usize, y: usize) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1) ^ (y as u32).wrapping_mul(0x85eb_ca6b);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 23) as f32 - 1.0
}

/// The haze of a wallpaper of `width` by `height` XRGB8888 pixels with
/// `stride` pixels a row, as `width * height` XRGB8888 pixels.
pub fn haze(pixels: &[u32], width: usize, height: usize, stride: usize, look: Look) -> Vec<u32> {
    if width == 0 || height == 0 {
        return Vec::new();
    }

    let (w, h) = (width.div_ceil(SCALE), height.div_ceil(SCALE));

    let mut small = reduce(pixels, width, height, stride);
    for _ in 0..3 {
        small = blur(&small, w, h, 1, w);
        small = blur(&small, h, w, w, 1);
    }
    let colour = tint(look.scheme);
    let (_, light, vivid) = averages(&small);
    let adapted = Factors::adapted(light, vivid);

    // The strength is chosen with a vibrancy of at most 50 and without the
    // transparency, which are applied to what it gives.
    let chosen = adapted.scaled(look.vibrancy.min(50));
    let corrected: Vec<_> = small.iter().map(|&c| chosen.apply(c)).collect();
    let (average, _, _) = averages(&corrected);
    let Some(strength) = strength_for(look.scheme, colour, average) else {
        let flat = flat(look.scheme);
        return vec![flat; width * height];
    };

    let factors = adapted.scaled(look.vibrancy);
    let share = with_transparency(strength, look.transparency);
    for pixel in &mut small {
        *pixel = factors
            .apply(*pixel)
            .map(|c| c * (1.0 - share) + colour * share);
    }
    let mut out = enlarge(&small, w, h, width, height);
    add_noise(&mut out, width, look.noise);
    out
}

/// Adds the noise of an amplitude of `percent` of the full range of a
/// colour, the same in the three channels.
fn add_noise(pixels: &mut [u32], width: usize, percent: u32) {
    if percent == 0 {
        return;
    }
    let amplitude = 255.0 * percent as f32 / 100.0;
    for (i, p) in pixels.iter_mut().enumerate() {
        let n = pattern(i % width, i / width) * amplitude;
        *p = pixel(channels(*p).map(|c| c + n));
    }
}

/// How much of the new haze a frame shows `elapsed` after it was made.
pub fn faded_in(elapsed: Duration) -> f32 {
    (elapsed.as_secs_f32() / FADE.as_secs_f32()).min(1.0)
}

/// The red, green and blue of an XRGB8888 pixel.
fn channels(pixel: u32) -> [f32; 3] {
    [(pixel >> 16) & 0xff, (pixel >> 8) & 0xff, pixel & 0xff].map(|c| c as f32)
}

fn pixel(c: [f32; 3]) -> u32 {
    let [r, g, b] = c.map(|c| c.round().clamp(0.0, 255.0) as u32);
    (r << 16) | (g << 8) | b
}

/// The averages of the blocks of SCALE by SCALE pixels, the last ones of
/// a row or a column smaller where the size is not a multiple of it.
fn reduce(pixels: &[u32], width: usize, height: usize, stride: usize) -> Vec<[f32; 3]> {
    let (w, h) = (width.div_ceil(SCALE), height.div_ceil(SCALE));
    let mut small = vec![[0.0; 3]; w * h];

    for (i, out) in small.iter_mut().enumerate() {
        let (x0, y0) = ((i % w) * SCALE, (i / w) * SCALE);
        let (x1, y1) = ((x0 + SCALE).min(width), (y0 + SCALE).min(height));
        let mut sum = [0.0; 3];
        for y in y0..y1 {
            for &p in &pixels[y * stride + x0..y * stride + x1] {
                let c = channels(p);
                (0..3).for_each(|k| sum[k] += c[k]);
            }
        }

        let n = ((x1 - x0) * (y1 - y0)) as f32;
        *out = sum.map(|s| s / n);
    }
    small
}

/// A box blur of RADIUS along `lines` lines of `length` pixels, a pixel
/// `step` apart and a line `next` apart, with the edge pixels repeated
/// beyond the edges.
fn blur(src: &[[f32; 3]], length: usize, lines: usize, step: usize, next: usize) -> Vec<[f32; 3]> {
    let mut out = vec![[0.0; 3]; src.len()];
    let width = (2 * RADIUS + 1) as f32;
    let at = |line: usize, i: isize| {
        let i = i.clamp(0, length as isize - 1) as usize;
        src[line * next + i * step]
    };

    for line in 0..lines {
        let mut sum = [0.0; 3];
        for i in -(RADIUS as isize)..=RADIUS as isize {
            let c = at(line, i);
            (0..3).for_each(|k| sum[k] += c[k]);
        }

        for i in 0..length {
            out[line * next + i * step] = sum.map(|s| s / width);
            let (enter, leave) = (
                at(line, (i + RADIUS + 1) as isize),
                at(line, i as isize - RADIUS as isize),
            );
            (0..3).for_each(|k| sum[k] += enter[k] - leave[k]);
        }
    }
    out
}

/// `small`, `w` by `h`, scaled to `width` by `height` with bilinear
/// filtering between the centres of its pixels.
fn enlarge(small: &[[f32; 3]], w: usize, h: usize, width: usize, height: usize) -> Vec<u32> {
    let place = |x: usize, n: usize| {
        let u = ((x as f32 + 0.5) / SCALE as f32 - 0.5).clamp(0.0, (n - 1) as f32);
        let i = (u as usize).min(n.saturating_sub(2));
        (i, (i + 1).min(n - 1), u - i as f32)
    };
    let columns: Vec<_> = (0..width).map(|x| place(x, w)).collect();
    let mut out = Vec::with_capacity(width * height);

    for y in 0..height {
        let (y0, y1, fy) = place(y, h);
        for &(x0, x1, fx) in &columns {
            let mix =
                |a: [f32; 3], b: [f32; 3], f: f32| [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * f);
            let top = mix(small[y0 * w + x0], small[y0 * w + x1], fx);
            let bottom = mix(small[y1 * w + x0], small[y1 * w + x1], fx);
            out.push(pixel(mix(top, bottom, fy)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLOUR: u32 = 0x0028_5aa0;

    /// The look without a correction and without noise, whose haze is the
    /// design's tint and the blur only.
    fn plain(scheme: Scheme) -> Look {
        Look {
            scheme,
            noise: 0,
            vibrancy: 0,
            transparency: 50,
        }
    }

    #[test]
    fn tints_a_flat_wallpaper_evenly() {
        let wallpaper = vec![COLOUR; 37 * 21];
        let light = haze(&wallpaper, 37, 21, 37, plain(Scheme::Light));
        assert_eq!(light.len(), 37 * 21);
        // Black text on this blue needs a good deal of white over it, and no
        // more than that.
        let first = light[0];
        assert!(light.iter().all(|&p| p == first), "{first:x}");
        let average = channels(first);
        assert!(contrast_to_text(Scheme::Light, average) >= NEEDED);
        // It is more see-through than a tint of 70% and 30% of white.
        assert!(first >> 16 & 0xff < 0xd2, "{first:x}");
        // White text keeps its contrast on it with the tint that it starts at.
        let dark = haze(&wallpaper, 37, 21, 37, plain(Scheme::Dark));
        assert!(dark.iter().all(|&p| p == 0x000c_1b30), "{:x}", dark[0]);
    }

    #[test]
    fn skips_the_padding_of_rows() {
        let mut wallpaper = vec![0x00ff_0000; 16 * 8];
        for row in wallpaper.chunks_mut(16) {
            row[..12].fill(COLOUR);
        }
        let hazed = haze(&wallpaper, 12, 8, 16, plain(Scheme::Dark));
        assert!(hazed.iter().all(|&p| p == 0x000c_1b30));
    }

    #[test]
    fn blurs_an_edge_smoothly() {
        let (width, height) = (400, 40);

        let wallpaper: Vec<u32> = (0..width * height)
            .map(|i| {
                if i % width < width / 2 {
                    0
                } else {
                    0x00ff_ffff
                }
            })
            .collect();
        let hazed = haze(&wallpaper, width, height, width, plain(Scheme::Dark));

        let row: Vec<u32> = hazed[..width].iter().map(|p| p & 0xff).collect();
        assert!(row[0] <= 2, "{}", row[0]);
        assert!(row[width - 1] >= 74, "{}", row[width - 1]);
        assert!(row.windows(2).all(|w| w[0] <= w[1]));
        // The blur spreads the edge over far more than one pixel.
        let between = row.iter().filter(|&&c| c > 2 && c < 74).count();

        assert!(between > 100, "{between}");
        assert!(
            (row[width / 2] as i32 - 38).abs() <= 2,
            "{}",
            row[width / 2]
        );
    }

    #[test]
    fn fades_in_over_a_quarter_second() {
        assert_eq!(faded_in(Duration::ZERO), 0.0);
        assert_eq!(faded_in(Duration::from_millis(125)), 0.5);
        assert_eq!(faded_in(Duration::from_secs(1)), 1.0);
    }

    #[test]
    fn lifts_dark_wallpapers_and_lowers_bright_ones_within_the_limits() {
        let dark = Factors::adapted(luminance([0.0; 3]), 0.0);
        let bright = Factors::adapted(luminance([255.0; 3]), 0.0);
        assert_eq!(dark.exposure, 1.4);
        assert_eq!(bright.exposure, 0.6);
        let vivid = Factors::adapted(0.25, 1.0);
        assert!((vivid.contrast - 0.8).abs() < 1e-6);
        assert!((vivid.saturation - 1.0).abs() < 1e-6);
        let dull = Factors::adapted(0.25, 0.0);
        assert_eq!(dull.contrast, 1.2);
        assert_eq!(dull.saturation, 1.3);
        assert!((dull.exposure - 1.0).abs() < 1e-6);
    }

    #[test]
    fn scales_the_correction_by_the_vibrancy() {
        let f = Factors {
            exposure: 1.2,
            contrast: 0.9,
            saturation: 1.1,
        };
        assert_eq!(f.scaled(0).exposure, 1.0);
        assert_eq!(f.scaled(50), f);
        assert!((f.scaled(100).exposure - 1.4).abs() < 1e-6);
        assert!((f.scaled(100).contrast - 0.8).abs() < 1e-6);
        assert!((f.scaled(100).saturation - 1.2).abs() < 1e-6);
    }

    #[test]
    fn makes_the_tint_more_or_less_see_through() {
        assert_eq!(with_transparency(0.8, 0), 1.0);
        assert_eq!(with_transparency(0.8, 50), 0.8);
        assert_eq!(with_transparency(0.8, 100), 0.0);
        assert!((with_transparency(0.8, 25) - 0.9).abs() < 1e-6);
        assert!((with_transparency(0.8, 75) - 0.4).abs() < 1e-6);
    }

    #[test]
    fn measures_luminance_and_saturation() {
        assert_eq!(luminance([0.0; 3]), 0.0);
        assert!((luminance([255.0; 3]) - 1.0).abs() < 1e-6);
        assert_eq!(saturation([128.0; 3]), 0.0);
        assert_eq!(saturation([255.0, 0.0, 0.0]), 1.0);
        assert_eq!(saturation([0.0; 3]), 0.0);
        let ratio = contrast_to_text(Scheme::Light, [255.0; 3]);
        assert!((ratio - 21.0).abs() < 1e-3, "{ratio}");
        let ratio = contrast_to_text(Scheme::Dark, [0.0; 3]);
        assert!((ratio - 21.0).abs() < 1e-3, "{ratio}");
    }

    #[test]
    fn raises_the_strength_until_the_text_has_its_contrast() {
        // Black text on a mid-grey needs more white over it than the design
        // gives of a light wallpaper that is darker than the tint.
        let strength = strength_for(Scheme::Light, 255.0, [60.0; 3]).unwrap();
        assert!(strength > 0.2 && strength <= 0.9, "{strength}");
        let mixed = [60.0 * (1.0 - strength) + 255.0 * strength; 3];
        assert!(contrast_to_text(Scheme::Light, mixed) >= NEEDED);
        // A colour that no strength within the limits helps has none.
        assert_eq!(strength_for(Scheme::Light, 0.0, [0.0; 3]), None);
    }

    #[test]
    fn keeps_the_contrast_of_text_over_any_wallpaper_at_the_default_look() {
        for scheme in [Scheme::Light, Scheme::Dark] {
            for colour in [0x0000_0000, 0x00ff_ffff, COLOUR, 0x00ff_0000, 0x0080_8080] {
                let wallpaper = vec![colour; 24 * 24];
                let hazed = haze(
                    &wallpaper,
                    24,
                    24,
                    24,
                    Look {
                        scheme,
                        ..Look::default()
                    },
                );
                let average = averages(&hazed.iter().map(|&p| channels(p)).collect::<Vec<_>>()).0;
                // The noise moves a pixel by up to 2%, 6 of 255.
                let ratio = contrast_to_text(scheme, average);
                assert!(ratio >= NEEDED, "{scheme:?} {colour:x}: {ratio}");
            }
        }
    }

    #[test]
    fn adds_a_fixed_zero_mean_noise_of_the_amplitude_of_the_theme() {
        let wallpaper = vec![0x0080_8080; 64 * 64];
        let plain_copy = haze(&wallpaper, 64, 64, 64, plain(Scheme::Light));
        let look = Look {
            noise: 5,
            ..plain(Scheme::Light)
        };
        let noisy = haze(&wallpaper, 64, 64, 64, look);
        assert_eq!(noisy, haze(&wallpaper, 64, 64, 64, look));

        let base = (plain_copy[0] & 0xff) as i32;
        let (mut sum, mut most) = (0, 0);
        for (&a, &b) in plain_copy.iter().zip(&noisy) {
            // Equal in the three channels.
            let d = (b & 0xff) as i32 - (a & 0xff) as i32;
            assert_eq!(d, ((b >> 8) & 0xff) as i32 - ((a >> 8) & 0xff) as i32);
            assert_eq!(d, ((b >> 16) & 0xff) as i32 - ((a >> 16) & 0xff) as i32);
            sum += d;
            most = most.max(d.abs());
        }
        // 5% of 255 is 13, and the mean over 4096 pixels is near 0.
        assert!((10..=13).contains(&most), "{most} on {base}");
        assert!((sum / 4096).abs() <= 1, "{sum}");
        assert_eq!(
            haze(&wallpaper, 64, 64, 64, plain(Scheme::Light)),
            plain_copy
        );
    }

    #[test]
    fn corrects_more_with_more_vibrancy_and_tints_less_with_more_transparency() {
        let wallpaper = vec![0x0030_3030; 16 * 16];
        let at = |vibrancy, transparency| {
            let look = Look {
                vibrancy,
                transparency,
                ..plain(Scheme::Dark)
            };
            haze(&wallpaper, 16, 16, 16, look)[0] & 0xff
        };
        // The correction changes the colour, and more of it changes it
        // more, and a more see-through tint lets the wallpaper's own colour
        // through.
        let (none, design, twice) = (at(0, 50), at(50, 50), at(100, 50));
        assert!(none != twice, "{none} {design} {twice}");
        assert!(at(0, 100) > at(0, 50));
        assert_eq!(at(0, 100), 0x30);
        assert_eq!(at(0, 0), 0);
    }
}
