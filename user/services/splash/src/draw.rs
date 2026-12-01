//! What the splash draws (MIKSPEC-0106.R2, MIKSPEC-0106.R6, MIKSPEC-0106.R8):
//! the colour of the screen, a frame of the logo in the middle of it at its
//! own size, with its alpha over the colour, and below it the progress bar,
//! a track and a fill with rounded ends, which the code draws and no asset.

use crate::bmp::Image;

/// The bar: its width, its height, and how far below the logo it lies, in
/// pixels.
pub const BAR_WIDTH: usize = 240;
pub const BAR_HEIGHT: usize = 6;
pub const BAR_GAP: usize = 56;

/// The share of the track and of the fill that the bar's colour covers, in
/// percent.
const TRACK: u32 = 18;
const FILL: u32 = 92;

/// The place of the frame `logo` on a screen of `width` by `height`: the
/// upper left corner, which is in the middle of the screen, and may lie
/// above or left of it when the frame is larger than the screen.
fn logo_corner(screen: (usize, usize), logo: &Image) -> (isize, isize) {
    (
        (screen.0 as isize - logo.width as isize) / 2,
        (screen.1 as isize - logo.height as isize) / 2,
    )
}

/// The upper left corner of the bar, below the logo.
fn bar_corner(screen: (usize, usize), logo: &Image) -> (usize, usize) {
    let (_, top) = logo_corner(screen, logo);
    let below = (top + logo.height as isize + BAR_GAP as isize).max(0) as usize;
    (screen.0.saturating_sub(BAR_WIDTH) / 2, below)
}

/// `a` over `b`, as red, green and blue, with `alpha` from 0 to 255.
fn mix(a: [u8; 3], b: [u8; 3], alpha: u32) -> [u8; 3] {
    [0, 1, 2]
        .map(|k| ((u32::from(a[k]) * alpha + u32::from(b[k]) * (255 - alpha) + 127) / 255) as u8)
}

fn rgb(pixel: u32) -> [u8; 3] {
    [(pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8]
}

fn pack(c: [u8; 3]) -> u32 {
    (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2])
}

/// How much of the pixel at `(x, y)`, in the bar's own coordinates, a
/// capsule of `width` by `BAR_HEIGHT` covers, from 0 to 255.
fn capsule(x: usize, y: usize, width: usize) -> u32 {
    let r = BAR_HEIGHT as f32 / 2.0;
    let (cx, cy) = ((x as f32 + 0.5).clamp(r, (width as f32 - r).max(r)), r);
    let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt() - r;
    ((0.5 - d).clamp(0.0, 1.0) * 255.0).round() as u32
}

/// Draws a frame of `target`, `screen.0` by `screen.1` pixels of XRGB8888
/// with `stride` pixels a row: the background, the frame `logo` and the bar
/// with its fill at `fill` percent.
pub fn draw(
    target: &mut [u32],
    stride: usize,
    screen: (usize, usize),
    background: [u8; 3],
    logo: &Image,
    fill: u32,
) {
    for y in 0..screen.1 {
        target[y * stride..y * stride + screen.0].fill(pack(background));
    }

    let (left, top) = logo_corner(screen, logo);
    for y in 0..logo.height as usize {
        for x in 0..logo.width as usize {
            let (sx, sy) = (left + x as isize, top + y as isize);
            if sx < 0 || sy < 0 || sx as usize >= screen.0 || sy as usize >= screen.1 {
                continue;
            }
            let p = logo.pixels[y * logo.width as usize + x];
            let at = sy as usize * stride + sx as usize;
            target[at] = pack(mix(rgb(p), rgb(target[at]), p >> 24));
        }
    }

    let (bx, by) = bar_corner(screen, logo);
    let filled = BAR_WIDTH * fill.min(100) as usize / 100;
    for y in 0..BAR_HEIGHT {
        for x in 0..BAR_WIDTH {
            let (sx, sy) = (bx + x, by + y);
            if sx >= screen.0 || sy >= screen.1 {
                continue;
            }
            let at = sy * stride + sx;
            let track = capsule(x, y, BAR_WIDTH) * TRACK / 100;
            let mut colour = mix([255, 255, 255], rgb(target[at]), track);
            if x < filled {
                let fill = capsule(x, y, filled.max(BAR_HEIGHT)) * FILL / 100;
                colour = mix([255, 255, 255], colour, fill);
            }
            target[at] = pack(colour);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (usize, usize) = (400, 300);
    const BACKGROUND: [u8; 3] = [16, 16, 24];

    fn logo() -> Image {
        // Four pixels: opaque white, half-transparent white, and two clear.
        Image {
            width: 2,
            height: 2,
            pixels: vec![0xffff_ffff, 0x80ff_ffff, 0x0000_0000, 0x00ff_0000],
        }
    }

    fn screen(fill: u32) -> Vec<u32> {
        let mut target = vec![0; SCREEN.0 * SCREEN.1];
        draw(&mut target, SCREEN.0, SCREEN, BACKGROUND, &logo(), fill);
        target
    }

    #[test]
    fn draws_the_background_and_the_logo_in_the_middle_with_its_alpha() {
        let target = screen(0);
        assert_eq!(target[0], pack(BACKGROUND));
        assert_eq!(target[SCREEN.0 * SCREEN.1 - 1], pack(BACKGROUND));
        // The logo is 2 by 2: its corner at (199, 149).
        let at = |x: usize, y: usize| target[y * SCREEN.0 + x];
        assert_eq!(at(199, 149), 0x00ff_ffff);
        let half = rgb(at(200, 149));
        assert!(half[0] > 130 && half[0] < 140, "{half:?}");
        // Alpha 0 shows the background, whatever the colour of the pixel.
        assert_eq!(at(199, 150), pack(BACKGROUND));
        assert_eq!(at(200, 150), pack(BACKGROUND));
    }

    #[test]
    fn draws_a_track_below_the_logo_that_the_fill_covers_from_the_left() {
        let (bx, by) = bar_corner(SCREEN, &logo());
        assert_eq!((bx, by), (80, 149 + 2 + BAR_GAP));
        let row = by + BAR_HEIGHT / 2;
        let bright = |x: usize, target: &[u32]| rgb(target[row * SCREEN.0 + x])[0];

        let empty = screen(0);
        let track = bright(bx + BAR_WIDTH / 2, &empty);
        assert!(track > BACKGROUND[0] && track < 60, "{track}");
        // Half full: the left half is brighter than the track, the right not.
        let half = screen(50);
        assert!(bright(bx + BAR_WIDTH / 4, &half) > 200);
        assert_eq!(bright(bx + 3 * BAR_WIDTH / 4, &half), track);
        // Full: all of it, up to the rounded ends.
        let full = screen(100);
        assert!(bright(bx + BAR_WIDTH / 2, &full) > 200);
        assert!(bright(bx + BAR_WIDTH - 10, &full) > 200);
    }

    #[test]
    fn rounds_the_ends_of_the_bar() {
        let (bx, by) = bar_corner(SCREEN, &logo());
        let full = screen(100);
        let corner = rgb(full[by * SCREEN.0 + bx]);
        // The upper left corner of the capsule is not covered.
        assert!(corner[0] < 40, "{corner:?}");
        let middle = rgb(full[(by + BAR_HEIGHT / 2) * SCREEN.0 + bx + BAR_WIDTH / 2]);
        assert!(middle[0] > 200);
    }

    #[test]
    fn a_frame_larger_than_the_screen_is_cut_at_its_edges() {
        let big = Image {
            width: 600,
            height: 400,
            pixels: vec![0xff00_ff00; 600 * 400],
        };
        let mut target = vec![0; SCREEN.0 * SCREEN.1];
        draw(&mut target, SCREEN.0, SCREEN, BACKGROUND, &big, 0);
        assert_eq!(target[0], 0x0000_ff00);
        assert_eq!(target[target.len() - 1], 0x0000_ff00);
    }
}
