//! The wallpaper image (MIKSPEC-0075.R44): a PNG of the colour type 2 or 6
//! with 8 bits for each channel, not interlaced, which is decoded, drawn
//! over the colour of the surface of the theme where it has alpha, and scaled
//! to cover an output, keeping its proportions and cropping what lies beyond
//! equally on both sides.

/// The most pixels along a side and in all that an image may have.
const MAX_SIDE: u32 = 16384;
const MAX_PIXELS: u64 = 64_000_000;

/// Why an image counts as invalid.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// It is not a PNG, or its data is damaged.
    Png(String),
    /// It is of a colour type, a depth or a layout that is not supported.
    Format(String),
    /// It has more pixels than allowed.
    Size(u32, u32),
}

/// A decoded image: `width * height` pixels of red, green, blue and alpha.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decodes the PNG in `bytes`.
pub fn decode(bytes: &[u8]) -> Result<Image, Error> {
    let png_error = |e: png::DecodingError| Error::Png(e.to_string());
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().map_err(png_error)?;

    let info = reader.info();
    let (width, height) = (info.width, info.height);
    // The size is checked before the pixels are made room for.
    if width == 0
        || height == 0
        || width > MAX_SIDE
        || height > MAX_SIDE
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        return Err(Error::Size(width, height));
    }

    let supported = matches!(
        (info.color_type, info.bit_depth),
        (
            png::ColorType::Rgb | png::ColorType::Rgba,
            png::BitDepth::Eight
        )
    );
    if !supported || info.interlaced {
        return Err(Error::Format(format!(
            "{:?} of {:?} bits{}",
            info.color_type,
            info.bit_depth,
            if info.interlaced { ", interlaced" } else { "" }
        )));
    }

    let mut data = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut data).map_err(png_error)?;
    let samples = frame.color_type.samples();

    let rgba = data[..frame.buffer_size()]
        .chunks_exact(samples)
        .flat_map(|p| [p[0], p[1], p[2], if samples == 4 { p[3] } else { 255 }])
        .collect();
    Ok(Image {
        width,
        height,
        rgba,
    })
}

/// The pixel at `(x, y)` over `background`, as red, green and blue.
fn over(image: &Image, x: u32, y: u32, background: [u8; 3]) -> [f32; 3] {
    let at = ((y * image.width + x) * 4) as usize;
    let p = &image.rgba[at..at + 4];
    let alpha = f32::from(p[3]) / 255.0;
    [0, 1, 2].map(|k| f32::from(p[k]) * alpha + f32::from(background[k]) * (1.0 - alpha))
}

/// The weights of the source pixels along one axis for each of `out` pixels
/// of the output, when `visible` source pixels from `first` on, which may
/// be fractional, cover it: the pixels that a pixel of the output covers when
/// it covers more than one, and the two nearest to its centre otherwise.
fn weights(first: f32, visible: f32, source: u32, out: u32) -> Vec<Vec<(u32, f32)>> {
    let step = visible / out as f32;
    let last = source as i64 - 1;

    (0..out)
        .map(|i| {
            let (from, to) = (first + step * i as f32, first + step * (i + 1) as f32);
            let mut list = Vec::new();

            if step > 1.0 {
                for s in (from.floor() as i64).max(0)..=((to.ceil() as i64) - 1).min(last) {
                    let covered = to.min(s as f32 + 1.0) - from.max(s as f32);
                    if covered > 0.0 {
                        list.push((s as u32, covered));
                    }
                }
            } else {
                // Between the centres of the two nearest pixels.
                let centre = (from + to) / 2.0 - 0.5;
                let low = centre.floor().clamp(0.0, last as f32);
                let high = (low + 1.0).min(last as f32);
                let share = (centre - low).clamp(0.0, 1.0);
                list.push((low as u32, 1.0 - share));
                list.push((high as u32, share));
            }
            let total: f32 = list.iter().map(|(_, w)| w).sum();
            list.iter_mut().for_each(|(_, w)| *w /= total);
            list
        })
        .collect()
}

/// The image scaled to cover `width` by `height` pixels, as XRGB8888, drawn
/// over `background` where it has alpha.
pub fn cover(image: &Image, (width, height): (u32, u32), background: [u8; 3]) -> Vec<u32> {
    if width == 0 || height == 0 {
        return Vec::new();
    }

    let scale = (width as f32 / image.width as f32).max(height as f32 / image.height as f32);
    let (visible_w, visible_h) = (width as f32 / scale, height as f32 / scale);
    let first_x = (image.width as f32 - visible_w) / 2.0;
    let first_y = (image.height as f32 - visible_h) / 2.0;

    let columns = weights(first_x, visible_w, image.width, width);
    let rows = weights(first_y, visible_h, image.height, height);
    let mut out = Vec::with_capacity((width * height) as usize);

    for row in &rows {
        for column in &columns {
            let mut sum = [0.0f32; 3];
            for &(y, wy) in row {
                for &(x, wx) in column {
                    let p = over(image, x, y, background);
                    (0..3).for_each(|k| sum[k] += p[k] * wx * wy);
                }
            }
            let [r, g, b] = sum.map(|c| c.round().clamp(0.0, 255.0) as u32);
            out.push((r << 16) | (g << 8) | b);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG of `width` by `height` pixels of the colour type `kind` and
    /// `depth`, whose pixels `pixel` gives as bytes.
    fn png(
        width: u32,
        height: u32,
        kind: png::ColorType,
        depth: png::BitDepth,
        pixel: &dyn Fn(u32, u32) -> Vec<u8>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(kind);
        encoder.set_depth(depth);

        let mut writer = encoder.write_header().unwrap();
        let data: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| pixel(x, y)))
            .collect();
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();
        out
    }

    fn rgba(width: u32, height: u32, pixel: &dyn Fn(u32, u32) -> [u8; 4]) -> Image {
        let bytes = png(
            width,
            height,
            png::ColorType::Rgba,
            png::BitDepth::Eight,
            &|x, y| pixel(x, y).to_vec(),
        );
        decode(&bytes).unwrap()
    }

    #[test]
    fn decodes_rgb_and_rgba_of_eight_bits() {
        let rgb = png(2, 1, png::ColorType::Rgb, png::BitDepth::Eight, &|x, _| {
            vec![10 * x as u8, 20, 30]
        });
        let image = decode(&rgb).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.rgba, [0, 20, 30, 255, 10, 20, 30, 255]);

        let with_alpha = rgba(1, 1, &|_, _| [1, 2, 3, 4]);
        assert_eq!(with_alpha.rgba, [1, 2, 3, 4]);
    }

    #[test]
    fn refuses_other_formats_and_damaged_files() {
        let grey = png(
            2,
            2,
            png::ColorType::Grayscale,
            png::BitDepth::Eight,
            &|_, _| vec![5],
        );
        assert!(matches!(decode(&grey), Err(Error::Format(_))));
        let deep = png(
            1,
            1,
            png::ColorType::Rgb,
            png::BitDepth::Sixteen,
            &|_, _| vec![0; 6],
        );
        assert!(matches!(decode(&deep), Err(Error::Format(_))));
        assert!(matches!(decode(b"not a picture"), Err(Error::Png(_))));
        assert!(matches!(decode(&[]), Err(Error::Png(_))));
    }

    /// The CRC-32 that PNG puts after each chunk.
    fn crc(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    /// The start of a PNG of `width` by `height` pixels of 8-bit RGB, which
    /// ends at an empty data chunk: enough to tell its size.
    fn header_only(width: u32, height: u32) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        let mut chunk = |kind: &[u8; 4], data: &[u8]| {
            out.extend((data.len() as u32).to_be_bytes());
            let body: Vec<u8> = kind.iter().chain(data).copied().collect();
            out.extend(&body);
            out.extend(crc(&body).to_be_bytes());
        };
        let mut ihdr = Vec::new();
        ihdr.extend(width.to_be_bytes());
        ihdr.extend(height.to_be_bytes());
        ihdr.extend([8, 2, 0, 0, 0]);

        chunk(b"IHDR", &ihdr);
        chunk(b"IDAT", &[]);
        out
    }

    #[test]
    fn refuses_an_image_with_too_many_pixels() {
        let wide = header_only(MAX_SIDE + 1, 1);
        assert_eq!(decode(&wide).err(), Some(Error::Size(MAX_SIDE + 1, 1)));
        // 16384 by 3907 is more than 64 million pixels in all.
        let rows = header_only(MAX_SIDE, 3907);
        assert_eq!(decode(&rows).err(), Some(Error::Size(MAX_SIDE, 3907)));
        // Just within the limits it is the data that is missing.
        assert!(matches!(
            decode(&header_only(MAX_SIDE, 3906)),
            Err(Error::Png(_))
        ));
    }

    #[test]
    fn draws_alpha_over_the_background() {
        let image = rgba(1, 1, &|_, _| [255, 0, 0, 128]);
        let white = cover(&image, (1, 1), [255, 255, 255]);
        // Red at half over white: 255, 127 or 128, 127 or 128.
        assert_eq!(white[0] >> 16, 255);
        assert!((127..=128).contains(&((white[0] >> 8) & 0xff)));
        let black = cover(&image, (1, 1), [0, 0, 0]);
        assert!((127..=128).contains(&(black[0] >> 16)));
        assert_eq!(black[0] & 0xffff, 0);
    }

    #[test]
    fn covers_the_output_and_crops_equally_on_both_sides() {
        // Four columns, red, green, blue, white: a square output shows the
        // middle two, which are a half and a half after the crop of a
        // quarter of each side.
        let colours = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 255, 255],
        ];
        let image = rgba(4, 2, &|x, _| colours[x as usize]);
        let out = cover(&image, (2, 2), [0, 0, 0]);
        assert_eq!(out, [0x0000_ff00, 0x0000_00ff, 0x0000_ff00, 0x0000_00ff]);
    }

    #[test]
    fn keeps_the_colour_of_a_flat_image_at_any_size() {
        let image = rgba(7, 5, &|_, _| [40, 90, 160, 255]);
        for size in [(3, 2), (7, 5), (20, 11), (1, 1)] {
            let out = cover(&image, size, [255, 255, 255]);
            assert_eq!(out.len(), (size.0 * size.1) as usize);
            assert!(out.iter().all(|&p| p == 0x0028_5aa0), "{size:?}");
        }
        assert!(cover(&image, (0, 5), [0, 0, 0]).is_empty());
    }

    #[test]
    fn averages_the_pixels_that_an_output_pixel_covers() {
        // A black and a white pixel become one grey one.
        let image = rgba(2, 1, &|x, _| {
            if x == 0 {
                [0, 0, 0, 255]
            } else {
                [255, 255, 255, 255]
            }
        });
        let out = cover(&image, (1, 1), [0, 0, 0]);
        assert!((127..=128).contains(&(out[0] & 0xff)), "{:x}", out[0]);
    }
}
