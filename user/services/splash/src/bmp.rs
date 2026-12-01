//! The BMP files of the frames of the animation (MIKSPEC-0106.R8): 32 bits
//! for each pixel, with alpha, of the layout of the Windows bitmap that the
//! files of the splash use: a file header, an information header of 40 bytes
//! or more, the pixels in rows from the bottom up, or from the top down when
//! the height is negative. Files of 24 bits are read as well, with the alpha of
//! every pixel opaque.

/// A decoded image: `width * height` pixels, as ARGB8888, not premultiplied.
#[derive(Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

/// The most pixels along a side that an image may have, which keeps a damaged
/// file from asking for much memory.
const MAX_SIDE: u32 = 8192;

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn half(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

/// The image in `bytes`, or why it is not one that the splash reads.
pub fn decode(bytes: &[u8]) -> Result<Image, String> {
    let bad = |what: &str| format!("not a BMP file that the splash reads: {what}");
    if bytes.get(..2) != Some(b"BM") {
        return Err(bad("no BM"));
    }
    let offset = word(bytes, 10).ok_or_else(|| bad("short"))? as usize;
    let header = word(bytes, 14).ok_or_else(|| bad("short"))? as usize;
    if header < 40 {
        return Err(bad("an information header of fewer than 40 bytes"));
    }

    let width = word(bytes, 18).ok_or_else(|| bad("short"))? as i32;
    let signed_height = word(bytes, 22).ok_or_else(|| bad("short"))? as i32;
    let depth = half(bytes, 28).ok_or_else(|| bad("short"))?;
    let compression = word(bytes, 30).ok_or_else(|| bad("short"))?;
    let (height, top_down) = (signed_height.unsigned_abs(), signed_height < 0);

    if width <= 0 || height == 0 || width as u32 > MAX_SIDE || height > MAX_SIDE {
        return Err(bad("a size that is not from 1 to 8192"));
    }
    if depth != 24 && depth != 32 {
        return Err(bad("not 24 or 32 bits for each pixel"));
    }
    // The masks of the channels: those of the header with bit fields, and the
    // usual ones otherwise.
    let masks = match (compression, depth) {
        (0, _) => [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000],
        (3, 32) => {
            let at = |i: usize| word(bytes, 54 + 4 * i).ok_or_else(|| bad("short"));
            [
                at(0)?,
                at(1)?,
                at(2)?,
                if header >= 56 { at(3)? } else { 0xff00_0000 },
            ]
        }
        _ => return Err(bad("compressed")),
    };

    let width = width as usize;
    let pixel_bytes = depth as usize / 8;
    let stride = (width * pixel_bytes).next_multiple_of(4);
    let need = offset + stride * height as usize;
    if bytes.len() < need {
        return Err(bad("short"));
    }

    let channel = |value: u32, mask: u32| -> u32 {
        if mask == 0 {
            return 255;
        }
        let shift = mask.trailing_zeros();
        let max = mask >> shift;
        ((value & mask) >> shift) * 255 / max
    };

    let mut pixels = vec![0u32; width * height as usize];
    for row in 0..height as usize {
        let source = if top_down {
            row
        } else {
            height as usize - 1 - row
        };
        let line = &bytes[offset + source * stride..][..stride];

        for x in 0..width {
            let p = &line[x * pixel_bytes..][..pixel_bytes];
            let value = u32::from_le_bytes([p[0], p[1], p[2], if depth == 32 { p[3] } else { 0 }]);
            let (r, g, b) = (
                channel(value, masks[0]),
                channel(value, masks[1]),
                channel(value, masks[2]),
            );
            let a = if depth == 32 {
                channel(value, masks[3])
            } else {
                255
            };
            pixels[row * width + x] = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
    Ok(Image {
        width: width as u32,
        height,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A BMP of `rows`, from the bottom up unless `top_down`, whose pixels are
    /// bytes in the order blue, green, red, alpha for 32 bits.
    fn bmp(width: i32, depth: u16, top_down: bool, rows: &[Vec<u8>]) -> Vec<u8> {
        let mut data = Vec::new();
        for row in rows {
            data.extend(row);
            data.resize(data.len().next_multiple_of(4), 0);
        }
        let mut out = b"BM".to_vec();
        out.extend((54 + data.len() as u32).to_le_bytes());
        out.extend([0; 4]);
        out.extend(54u32.to_le_bytes());
        out.extend(40u32.to_le_bytes());
        out.extend(width.to_le_bytes());
        let height = rows.len() as i32;
        out.extend((if top_down { -height } else { height }).to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(depth.to_le_bytes());
        out.extend([0; 24]);
        out.extend(data);
        out
    }

    #[test]
    fn reads_32_bits_with_alpha_from_the_bottom_up() {
        // The first row of the file is the bottom of the picture.
        let rows = vec![
            vec![0, 0, 255, 255, 0, 255, 0, 128],
            vec![255, 0, 0, 255, 1, 2, 3, 0],
        ];
        let image = decode(&bmp(2, 32, false, &rows)).unwrap();
        assert_eq!((image.width, image.height), (2, 2));
        // The top row is the file's second: blue, then a pixel of alpha 0.
        assert_eq!(
            image.pixels,
            [0xff00_00ff, 0x0003_0201, 0xffff_0000, 0x8000_ff00]
        );
    }

    #[test]
    fn reads_rows_from_the_top_down_when_the_height_is_negative() {
        let rows = vec![vec![1, 2, 3, 255], vec![4, 5, 6, 255]];
        let image = decode(&bmp(1, 32, true, &rows)).unwrap();
        assert_eq!(image.pixels, [0xff03_0201, 0xff06_0504]);
    }

    #[test]
    fn reads_24_bits_with_the_rows_padded_to_words() {
        let rows = vec![vec![10, 20, 30]];
        let image = decode(&bmp(1, 24, false, &rows)).unwrap();
        assert_eq!(image.pixels, [0xff1e_140a]);
    }

    #[test]
    fn refuses_what_it_does_not_read() {
        assert!(decode(b"not a picture").is_err());
        assert!(decode(&[]).is_err());
        let rows = vec![vec![0, 0, 0, 0]];
        assert!(decode(&bmp(1, 8, false, &rows)).is_err());
        let mut short = bmp(2, 32, false, &[vec![0; 8]]);
        short.truncate(60);
        assert!(decode(&short).is_err());
        let huge = bmp(8193, 32, false, &[vec![0; 4]]);
        assert!(decode(&huge).is_err());
        let mut compressed = bmp(1, 32, false, &rows);
        compressed[30] = 1;
        assert!(decode(&compressed).is_err());
    }
}
