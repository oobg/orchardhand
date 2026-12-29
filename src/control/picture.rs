//! PNG pixels in the same coordinates as the interface and its grid.

use super::tree::Orientation;
use std::io::Cursor;

pub(crate) struct Picture {
    pub width: usize,
    pub height: usize,
    /// Bytes per pixel, and per line.
    pub pixel: usize,
    pub line: usize,
    pub data: Vec<u8>,
}

pub(crate) fn decode(png: &[u8]) -> Option<Picture> {
    let mut decoder = png::Decoder::new(Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let length = reader.output_buffer_size()?;
    if length > 128 * 1024 * 1024 {
        return None;
    }
    let mut data = vec![0; length];
    let info = reader.next_frame(&mut data).ok()?;
    Some(Picture {
        width: info.width as usize,
        height: info.height as usize,
        pixel: info.color_type.samples(),
        line: info.line_size,
        data,
    })
}

pub(crate) fn encode(picture: &Picture, compression: png::Compression) -> Option<Vec<u8>> {
    let color = match picture.pixel {
        1 => png::ColorType::Grayscale,
        2 => png::ColorType::GrayscaleAlpha,
        3 => png::ColorType::Rgb,
        _ => png::ColorType::Rgba,
    };
    let mut out = Vec::new();
    let (width, height) = (picture.width as u32, picture.height as u32);
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    encoder.set_compression(compression);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&picture.data).ok()?;
    writer.finish().ok()?;
    Some(out)
}

pub(super) fn size(image: &[u8]) -> Option<(u32, u32)> {
    let header = image.get(12..24)?;
    if &header[..4] != b"IHDR" {
        return None;
    }
    let word = |bytes: &[u8]| u32::from_be_bytes(bytes.try_into().unwrap());
    Some((word(&header[4..8]), word(&header[8..])))
}

/// Some sources already send a wide picture. Only turn an upright buffer.
pub(super) fn display(image: &[u8], way: Orientation) -> Option<Vec<u8>> {
    let from = decode(image)?;
    let mut data = vec![0; from.data.len()];
    let line = from.height * from.pixel;
    for (y, row) in from.data.chunks_exact(from.line).enumerate() {
        for (x, pixel) in row.chunks_exact(from.pixel).enumerate() {
            let (across, down) = match way {
                Orientation::LandscapeLeft => (from.height - 1 - y, x),
                Orientation::LandscapeRight => (y, from.width - 1 - x),
                _ => return None,
            };
            let offset = down * line + across * from.pixel;
            data[offset..offset + from.pixel].copy_from_slice(pixel);
        }
    }
    let picture = Picture {
        width: from.height,
        height: from.width,
        line,
        pixel: from.pixel,
        data,
    };
    encode(&picture, png::Compression::Fastest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_and_the_digitizer_are_inverse_rotations() {
        for pixel in 1..=4 {
            let image = Picture {
                width: 2,
                height: 3,
                line: 2 * pixel,
                pixel,
                data: (1..=6).flat_map(|i| vec![i; pixel]).collect(),
            };
            let png = encode(&image, png::Compression::Fastest).unwrap();
            for (way, expected) in [
                (Orientation::LandscapeLeft, [5, 3, 1, 6, 4, 2]),
                (Orientation::LandscapeRight, [2, 4, 6, 1, 3, 5]),
            ] {
                let wide = display(&png, way).unwrap();
                assert_eq!(size(&wide), Some((3, 2)));
                let picture = decode(&wide).unwrap();
                for (i, value) in expected.into_iter().enumerate() {
                    assert_eq!(picture.data[i * pixel], value);
                    let x = (i % 3) as f64 + 0.5;
                    let y = (i / 3) as f64 + 0.5;
                    let p = way.digitizer(crate::phone::Point::new(x / 3.0, y / 2.0).unwrap());
                    assert_eq!(value, 1 + (p.x() * 2.0) as u8 + 2 * (p.y() * 3.0) as u8);
                }
            }
        }
    }
}
