//! The first frame of a splash boot (MIKSPEC-0106.R2) and the words that make a
//! boot a splash boot (MIKSPEC-0106.R1, MIKSPEC-0106.R3): the framebuffer is
//! filled with the colour of the upper left pixel of `splash.bmp`, which is
//! drawn in the middle of it without scaling, a pixel of alpha 0 of a 32-bit
//! file showing the background.

use alloc::string::String;
use alloc::vec::Vec;
use boot_protocol::Framebuffer;

/// The word that makes a verbose boot, which the bootloader appends when Shift
/// is held.
pub const OFF: &str = "splash=off";

/// Whether the boot is a splash boot as far as the command line says: the last
/// option `splash` is `on`.
pub fn requested(cmdline: &str) -> bool {
    crate::cmdline::option(cmdline, "splash") == Some("on")
}

/// `line` with the word `splash=off` at its end.
pub fn with_off(line: String) -> String {
    match line.is_empty() {
        true => OFF.into(),
        false => alloc::format!("{line} {OFF}"),
    }
}

/// A decoded image: pixels as ARGB8888, rows from the top.
struct Image {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// The BMP file `bytes` of 24 or 32 bits for each pixel without compression
/// (or with bit fields in the usual order), from the bottom up or the top down.
fn decode(bytes: &[u8]) -> Option<Image> {
    if bytes.get(..2)? != b"BM" {
        return None;
    }
    let offset = word(bytes, 10)? as usize;
    let header = word(bytes, 14)? as usize;
    let width = word(bytes, 18)? as i32;
    let signed = word(bytes, 22)? as i32;
    let depth = u16::from_le_bytes(bytes.get(28..30)?.try_into().ok()?);
    let compression = word(bytes, 30)?;

    let (height, top_down) = (signed.unsigned_abs() as usize, signed < 0);
    let usable = header >= 40 && (compression == 0 || (compression == 3 && depth == 32));
    if !usable || width <= 0 || height == 0 || width > 16384 || height > 16384 {
        return None;
    }
    if depth != 24 && depth != 32 {
        return None;
    }
    // With bit fields only the usual order, blue, green, red, is read.
    if compression == 3
        && (word(bytes, 54)?, word(bytes, 58)?, word(bytes, 62)?) != (0xff_0000, 0xff00, 0xff)
    {
        return None;
    }

    let width = width as usize;
    let bytes_per = depth as usize / 8;
    let stride = (width * bytes_per).next_multiple_of(4);
    if bytes.len() < offset + stride * height {
        return None;
    }
    let mut pixels = Vec::with_capacity(width * height);
    for row in 0..height {
        let source = if top_down { row } else { height - 1 - row };
        let line = &bytes[offset + source * stride..][..stride];
        for x in 0..width {
            let p = &line[x * bytes_per..][..bytes_per];
            let alpha = if depth == 32 { u32::from(p[3]) } else { 255 };
            pixels.push(
                (alpha << 24) | (u32::from(p[2]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[0]),
            );
        }
    }
    Some(Image {
        width,
        height,
        pixels,
    })
}

/// How a channel's 8 bits are put into a pixel of the framebuffer: the shift
/// and the number of bits of its mask.
fn field(mask: u32) -> (u32, u32) {
    (mask.trailing_zeros(), mask.count_ones())
}

/// The pixel of the framebuffer for the colour `rgb`.
fn pack(fb: &Framebuffer, rgb: [u32; 3]) -> u32 {
    let put = |value: u32, mask: u32| {
        let (shift, bits) = field(mask);
        if bits == 0 {
            return 0;
        }
        ((value >> (8 - bits.min(8))) << shift) & mask
    };
    put(rgb[0], fb.red_mask) | put(rgb[1], fb.green_mask) | put(rgb[2], fb.blue_mask)
}

/// Draws the first frame into `memory`, the framebuffer `fb` of 32-bit pixels:
/// all of it in the colour of the upper left pixel of the BMP file `file`,
/// which is then drawn in the middle without scaling; black when there is no
/// file or it is not valid.
pub fn draw_first_frame(memory: &mut [u8], fb: &Framebuffer, file: Option<&[u8]>) {
    let (width, height, stride) = (fb.width as usize, fb.height as usize, fb.stride as usize);
    let image = file.and_then(decode);
    let colour = |p: u32| [(p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff];
    let background = pack(fb, image.as_ref().map_or([0; 3], |i| colour(i.pixels[0])));

    let mut put = |x: usize, y: usize, pixel: u32| {
        let at = (y * stride + x) * 4;
        if let Some(slot) = memory.get_mut(at..at + 4) {
            slot.copy_from_slice(&pixel.to_le_bytes());
        }
    };
    for y in 0..height {
        for x in 0..width {
            put(x, y, background);
        }
    }

    let Some(image) = image else {
        return;
    };
    let (left, top) = (
        (width as isize - image.width as isize) / 2,
        (height as isize - image.height as isize) / 2,
    );
    let back = colour_of(background, fb);

    for y in 0..image.height {
        for x in 0..image.width {
            let (sx, sy) = (left + x as isize, top + y as isize);
            if sx < 0 || sy < 0 || sx as usize >= width || sy as usize >= height {
                continue;
            }
            let p = image.pixels[y * image.width + x];
            let alpha = p >> 24;
            if alpha == 0 {
                continue;
            }
            let c = colour(p);
            let mixed = [0, 1, 2].map(|k| (c[k] * alpha + back[k] * (255 - alpha) + 127) / 255);
            put(sx as usize, sy as usize, pack(fb, mixed));
        }
    }
}

/// The colour that the packed pixel `pixel` stands for, as 8-bit channels.
fn colour_of(pixel: u32, fb: &Framebuffer) -> [u32; 3] {
    let get = |mask: u32| {
        let (shift, bits) = field(mask);
        if bits == 0 {
            return 0;
        }
        ((pixel & mask) >> shift) << (8 - bits.min(8))
    };
    [get(fb.red_mask), get(fb.green_mask), get(fb.blue_mask)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A framebuffer of 6 by 4 pixels with a stride of 8, blue in the low byte.
    fn framebuffer() -> Framebuffer {
        Framebuffer {
            width: 6,
            height: 4,
            stride: 8,
            red_mask: 0x00ff_0000,
            green_mask: 0x0000_ff00,
            blue_mask: 0x0000_00ff,
            ..Framebuffer::default()
        }
    }

    /// A 32-bit BMP of `width` by `height` pixels, rows from the bottom up,
    /// each pixel as blue, green, red, alpha.
    fn bmp(width: usize, rows_bottom_up: &[Vec<[u8; 4]>]) -> Vec<u8> {
        let data: Vec<u8> = rows_bottom_up.iter().flatten().flatten().copied().collect();
        let mut out = b"BM".to_vec();
        out.extend((54 + data.len() as u32).to_le_bytes());
        out.extend([0; 4]);
        out.extend(54u32.to_le_bytes());
        out.extend(40u32.to_le_bytes());
        out.extend((width as i32).to_le_bytes());
        out.extend((rows_bottom_up.len() as i32).to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend([0; 24]);
        out.extend(data);
        out
    }

    fn pixel(memory: &[u8], x: usize, y: usize) -> u32 {
        let at = (y * 8 + x) * 4;
        u32::from_le_bytes(memory[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn knows_a_splash_boot_from_the_last_word() {
        assert!(requested("root=bootfs splash=on"));
        assert!(!requested("root=bootfs"));
        assert!(!requested("splash=on splash=off"));
        assert!(requested("splash=off splash=on quiet"));
        assert_eq!(
            with_off("root=bootfs splash=on".into()),
            "root=bootfs splash=on splash=off"
        );
        assert_eq!(with_off(String::new()), "splash=off");
        assert!(!requested(&with_off("splash=on".into())));
    }

    #[test]
    fn fills_with_black_without_a_file_or_with_one_that_is_not_valid() {
        let fb = framebuffer();
        let mut memory = vec![0xaa; 8 * 4 * 4];
        draw_first_frame(&mut memory, &fb, None);
        assert!((0..4).all(|y| (0..6).all(|x| pixel(&memory, x, y) == 0)));
        let mut memory = vec![0xaa; 8 * 4 * 4];
        draw_first_frame(&mut memory, &fb, Some(b"not a picture"));
        assert_eq!(pixel(&memory, 3, 2), 0);
        // The padding of a row is not touched.
        assert_eq!(pixel(&memory, 7, 0), 0xaaaa_aaaa);
    }

    #[test]
    fn fills_with_the_upper_left_pixel_and_draws_the_file_in_the_middle() {
        let fb = framebuffer();
        // 2 by 2: the top row is the file's second row. The upper left pixel
        // is dark blue; the others are white, a clear one and a red.
        let file = bmp(
            2,
            &[
                vec![[255, 255, 255, 255], [0, 0, 255, 255]],
                vec![[64, 0, 0, 255], [255, 255, 255, 0]],
            ],
        );

        let mut memory = vec![0; 8 * 4 * 4];
        draw_first_frame(&mut memory, &fb, Some(&file));
        // The background is the upper left pixel.
        assert_eq!(pixel(&memory, 0, 0), 0x0000_0040);
        assert_eq!(pixel(&memory, 5, 3), 0x0000_0040);
        // The picture is 2 by 2 with its corner at (2, 1): the top row is a
        // pixel of the background colour and a clear one, the bottom row white
        // and red.
        assert_eq!(pixel(&memory, 2, 1), 0x0000_0040);
        assert_eq!(pixel(&memory, 3, 1), 0x0000_0040);
        assert_eq!(pixel(&memory, 2, 2), 0x00ff_ffff);
        assert_eq!(pixel(&memory, 3, 2), 0x00ff_0000);
    }

    #[test]
    fn puts_the_channels_where_the_masks_say() {
        let mut fb = framebuffer();
        (fb.red_mask, fb.blue_mask) = (0x0000_00ff, 0x00ff_0000);
        let file = bmp(1, &[vec![[0, 0, 255, 255]]]);
        let mut memory = vec![0; 8 * 4 * 4];
        draw_first_frame(&mut memory, &fb, Some(&file));
        // Red in the low byte.
        assert_eq!(pixel(&memory, 0, 0), 0x0000_00ff);
    }
}
