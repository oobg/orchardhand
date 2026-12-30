//! PNG pixels in the same coordinates as the interface and its grid.

use super::tree::Orientation;
use crate::phone::Point;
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

/// Pixels on each side of a square that is compared as a whole.
pub(crate) const SQUARE: usize = 30;
/// Differences below this, out of 255, come from animations and compression.
pub(crate) const VISIBLE: u32 = 10;
/// Around a point, as a part of the width: about the size of a button.
pub(crate) const NEAR: f64 = 0.07;

/// An exception for a single tap on a monitored canvas with no AX controls.
/// Require a fixed, visible target and a majority of stable tiles. Every
/// changed tile must still be moving in the next sample. A newly settled
/// page, even with a button at the old position, does not qualify.
pub(crate) fn animated_background(
    before: &[u8],
    middle: &[u8],
    latest: &[u8],
    point: Point,
) -> bool {
    let (Some(a), Some(b), Some(c)) = (decode(before), decode(middle), decode(latest)) else {
        return false;
    };
    let shape = |p: &Picture| (p.width, p.height, p.pixel, p.line);
    if shape(&a) != shape(&b) || shape(&b) != shape(&c) {
        return false;
    }
    let x = point.x() * a.width as f64;
    let y = point.y() * a.height as f64;
    let radius = NEAR * a.width as f64 + SQUARE as f64 / 2.;
    let mut moving = 0;
    let mut total = 0;
    let (mut low, mut high) = (255, 0);
    for top in (0..a.height).step_by(SQUARE) {
        for left in (0..a.width).step_by(SQUARE) {
            total += 1;
            let near = ((left + SQUARE / 2) as f64 - x).abs() <= radius
                && ((top + SQUARE / 2) as f64 - y).abs() <= radius;
            let changes = !near
                && difference(&a, &b, left, top) >= VISIBLE
                && difference(&b, &c, left, top) >= VISIBLE;
            if changes {
                if !uniform_shift(&a, &b, left, top) || !uniform_shift(&a, &c, left, top) {
                    return false;
                }
                moving += 1;
                continue;
            }
            for row in top..(top + SQUARE).min(a.height) {
                let start = row * a.line + left * a.pixel;
                let end = row * a.line + (left + SQUARE).min(a.width) * a.pixel;
                let original = &a.data[start..end];
                if original != &b.data[start..end] || original != &c.data[start..end] {
                    return false;
                }
                if near && (row as f64 - y).abs() <= NEAR * a.width as f64 / 2. {
                    for (offset, pixel) in original.chunks_exact(a.pixel).enumerate() {
                        if ((left + offset) as f64 - x).abs() <= NEAR * a.width as f64 / 2. {
                            low = low.min(pixel[0]);
                            high = high.max(pixel[0]);
                        }
                    }
                }
            }
        }
    }
    moving > 0 && moving * 2 < total && high.saturating_sub(low) >= 32
}

// An empty AX root can still contain rasterized text. A large mean change
// must never mask a single changed stroke. Check every channel of every
// pixel against the first pixel's shift and never allow alpha to change.
fn uniform_shift(a: &Picture, b: &Picture, left: usize, top: usize) -> bool {
    let delta = |i: usize| i16::from(b.data[i]) - i16::from(a.data[i]);
    let first = top * a.line + left * a.pixel;
    let right = (left + SQUARE).min(a.width);
    for channel in 0..a.pixel {
        let shift = delta(first + channel);
        if a.pixel.is_multiple_of(2) && channel == a.pixel - 1 && shift != 0 {
            return false;
        }
        for row in top..(top + SQUARE).min(a.height) {
            let start = row * a.line + left * a.pixel + channel;
            let end = row * a.line + right * a.pixel;
            if (start..end).step_by(a.pixel).any(|i| delta(i) != shift) {
                return false;
            }
        }
    }
    true
}

/// The mean difference within one square, from every third pixel of every third
/// line.
pub(crate) fn difference(a: &Picture, b: &Picture, left: usize, top: usize) -> u32 {
    let (mut sum, mut count) = (0_u32, 0_u32);
    for y in (top..(top + SQUARE).min(a.height)).step_by(3) {
        for x in (left..(left + SQUARE).min(a.width)).step_by(3) {
            let at = y * a.line + x * a.pixel;
            // Without the alpha channel.
            for i in at..at + a.pixel.min(3) {
                sum += u32::from(a.data[i].abs_diff(b.data[i]));
                count += 1;
            }
        }
    }
    sum / count.max(1)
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
