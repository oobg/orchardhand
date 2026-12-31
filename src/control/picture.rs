//! PNG pixels in the same coordinates as the interface and its grid.

use super::{Reason, tree::Orientation};
use crate::phone::Point;
use std::io::Cursor;

#[derive(PartialEq, Eq)]
pub(crate) struct Picture {
    pub width: usize,
    pub height: usize,
    /// Bytes per pixel, and per line.
    pub pixel: usize,
    pub line: usize,
    pub data: Vec<u8>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn decode(png: &[u8]) -> Option<Picture> {
    #[cfg(test)]
    DECODES.set(DECODES.get() + 1);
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

/// Keep the bytes and their (possibly failed) decode together. Owned buffers
/// can travel between blocking jobs, local comparisons can still borrow.
pub(crate) struct Image<T> {
    png: T,
    pixels: std::sync::OnceLock<Option<Picture>>,
}

impl<T: AsRef<[u8]>> Image<T> {
    pub(crate) fn new(png: T) -> Self {
        Self {
            png,
            pixels: Default::default(),
        }
    }

    fn pixels(&self) -> Option<&Picture> {
        self.pixels
            .get_or_init(|| decode(self.png.as_ref()))
            .as_ref()
    }

    pub(crate) fn same(&self, other: &Image<impl AsRef<[u8]>>) -> bool {
        self.png.as_ref() == other.png.as_ref()
            || matches!((self.pixels(),other.pixels()),(Some(a),Some(b)) if a==b)
    }

    /// Only a watched canvas with no AX controls can use this exception.
    /// Check every pixel, including fixed lettering over a moving background.
    /// No pixel may change once and settle, even far from the target.
    pub(crate) fn animated(
        &self,
        middle: &Image<impl AsRef<[u8]>>,
        latest: &Image<impl AsRef<[u8]>>,
        point: Point,
    ) -> bool {
        middle.png.as_ref() != latest.png.as_ref()
            && self.fixed_target(middle, latest, point, false).is_ok()
    }

    fn fixed_target(
        &self,
        middle: &Image<impl AsRef<[u8]>>,
        latest: &Image<impl AsRef<[u8]>>,
        point: Point,
        allow_still: bool,
    ) -> Result<(), Reason> {
        let (Some(a), Some(b)) = (self.pixels(), middle.pixels()) else {
            return Err(Reason::Moved);
        };
        let shape = |p: &Picture| (p.width, p.height, p.pixel, p.line);
        if shape(a) != shape(b) {
            return Err(Reason::Moved);
        }
        let x = point.x() * a.width as f64;
        let y = point.y() * a.height as f64;
        let radius = NEAR * a.width as f64 + SQUARE as f64 / 2.;
        let near = |at: usize, center: f64| ((at + SQUARE / 2) as f64 - center).abs() <= radius;
        let columns = a.width.div_ceil(SQUARE);
        let total = columns * a.height.div_ceil(SQUARE);
        let mut moving = 0;
        let (mut low, mut high) = (255, 0);
        // Reject a changed target before allocating a third decoded frame.
        for top in (0..a.height).step_by(SQUARE).filter(|&top| near(top, y)) {
            for left in (0..a.width).step_by(SQUARE).filter(|&left| near(left, x)) {
                for row in top..(top + SQUARE).min(a.height) {
                    let start = row * a.line + left * a.pixel;
                    let end = row * a.line + (left + SQUARE).min(a.width) * a.pixel;
                    let original = &a.data[start..end];
                    if original != &b.data[start..end] {
                        return Err(Reason::Moved);
                    }
                    if (row as f64 - y).abs() <= NEAR * a.width as f64 / 2. {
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
        if high.saturating_sub(low) < 32 {
            return Err(Reason::Moved);
        }
        let Some(c) = latest.pixels() else {
            return Err(Reason::Moved);
        };
        if shape(a) != shape(c) {
            return Err(Reason::Moved);
        }
        for top in (0..a.height).step_by(SQUARE) {
            let bottom = (top + SQUARE).min(a.height);
            let target_rows = near(top, y);
            // Most distant scanlines are identical. Compare the contiguous
            // band once instead of revisiting it in narrow tile columns.
            if !target_rows {
                let band = top * a.line..bottom * a.line;
                let original = &a.data[band.clone()];
                if original == &b.data[band.clone()] && original == &c.data[band] {
                    continue;
                }
            }
            for left in (0..a.width).step_by(SQUARE) {
                let near = target_rows && near(left, x);
                let mut changed = false;
                for row in top..bottom {
                    let start = row * a.line + left * a.pixel;
                    let end = row * a.line + (left + SQUARE).min(a.width) * a.pixel;
                    let original = &a.data[start..end];
                    // The target already matched the middle frame above.
                    if (!near && original != &b.data[start..end]) || original != &c.data[start..end]
                    {
                        if near {
                            return Err(Reason::Moved);
                        }
                        for i in (start..end).step_by(a.pixel) {
                            let range = i..i + a.pixel;
                            let (first, second, third) = (
                                &a.data[range.clone()],
                                &b.data[range.clone()],
                                &c.data[range],
                            );
                            if first == second && second == third {
                                continue;
                            }
                            // A change confined to the middle frame is a veto,
                            // including an opaque stroke that briefly vanished.
                            if first == third {
                                return Err(Reason::PictureReverted);
                            }
                            if !keeps_moving(first, second, third) {
                                return Err(Reason::Moved);
                            }
                            check_edges(a, b, c, i)?;
                            changed = true;
                        }
                    }
                }
                moving += usize::from(changed);
                if moving * 2 >= total {
                    return Err(Reason::Moved);
                }
            }
        }
        (allow_still || moving > 0)
            .then_some(())
            .ok_or(Reason::Moved)
    }
}

#[cfg(test)]
pub(crate) fn same_pixels(before: &[u8], now: &[u8]) -> bool {
    Image::new(before).same(&Image::new(now))
}

pub(crate) fn fixed_canvas(
    before: &[u8],
    middle: &[u8],
    latest: &[u8],
    point: Point,
) -> Result<(), Reason> {
    Image::new(before).fixed_target(&Image::new(middle), &Image::new(latest), point, true)
}

#[cfg(test)]
pub(crate) fn animated_background(
    before: &[u8],
    middle: &[u8],
    latest: &[u8],
    point: Point,
) -> bool {
    Image::new(before).animated(&Image::new(middle), &Image::new(latest), point)
}

// A translucent stroke can disappear and return with three different
// colors as the background moves. Check whether neighboring pixels merge
// or split, even when that change lasts for only the middle frame.
fn check_edges(a: &Picture, b: &Picture, c: &Picture, i: usize) -> Result<(), Reason> {
    let n = a.pixel;
    let same = |p: &Picture, j: usize| p.data[i..i + n] == p.data[j..j + n];
    let check = |j: usize| {
        let middle = same(b, j);
        if same(a, j) != middle
            && keeps_moving(&a.data[j..j + n], &b.data[j..j + n], &c.data[j..j + n])
        {
            return Err(if same(c, j) == middle {
                Reason::Moved
            } else {
                Reason::PictureReverted
            });
        }
        Ok(())
    };
    // Visit each pair once, including edges across tile boundaries.
    if i % a.line + n < a.line {
        check(i + n)?;
    }
    if i + a.line < a.height * a.line {
        check(i + a.line)?;
    }
    Ok(())
}

fn keeps_moving(first: &[u8], second: &[u8], third: &[u8]) -> bool {
    let colors = if first.len() <= 2 { 1 } else { 3 };
    first != second
        && second != third
        && first[colors..] == second[colors..]
        && second[colors..] == third[colors..]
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

pub(crate) fn size(image: &[u8]) -> Option<(u32, u32)> {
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
pub(crate) fn bench_t2(name: &str, mut run: impl FnMut()) {
    let batch = if name.starts_with("gop") { 16 } else { 1 };
    for _ in 0..10 {
        run();
    }
    let mut times = [0.; 100];
    for us in &mut times {
        let start = std::time::Instant::now();
        for _ in 0..batch {
            std::hint::black_box(&mut run)();
        }
        *us = start.elapsed().as_secs_f64() * 1e6 / f64::from(batch);
    }
    times.sort_by(f64::total_cmp);
    println!("T2 {name} p50={:.3} p95={:.3} us", times[49], times[94]);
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

    #[test]
    fn reused_png_comparison_still_vetoes_one_settled_pixel_or_alpha_change() {
        let mut image = Picture {
            width: 120,
            height: 240,
            pixel: 4,
            line: 480,
            data: vec![42; 120 * 240 * 4],
        };
        image.data[120 * 480 + 60 * 4] = 255;
        let png = |image: &Picture| encode(image, png::Compression::Fast).unwrap();
        let first = png(&image);
        let before = Image::new(&first);
        let point = Point::new(0.5, 0.5).unwrap();
        for channel in 0..4 {
            image.data[channel] = 43;
            let second = png(&image);
            let middle = Image::new(&second);
            assert!(!before.same(&middle));
            image.data[channel] = 44;
            let third = png(&image);
            assert_eq!(
                before.animated(&middle, &Image::new(&third), point),
                channel != 3
            );
            image.data[4] = 88;
            let edit = png(&image);
            assert!(!before.animated(&middle, &Image::new(&edit), point));
            image.data[4] = 42;
            image.data[channel] = 42;
        }
    }

    #[test]
    fn a_disappearing_stroke_or_blended_price_change_vetoes_canvas_contact() {
        let price = |background: u8, digit: u8, opacity: u16| {
            let mut image = Picture {
                width: 120,
                height: 240,
                pixel: 1,
                line: 120,
                data: vec![24; 120 * 240],
            };
            // Fixed high-contrast target and a moving tile in the opposite corner.
            image.data[120 * 120 + 60] = 245;
            for row in image.data.as_chunks_mut::<120>().0.iter_mut().skip(210) {
                row[90..].fill(background);
            }
            let digit = match digit {
                1 => [2, 6, 2, 2, 7],
                8 => [7, 5, 7, 5, 7],
                9 => [7, 5, 7, 1, 7],
                _ => unreachable!(),
            };
            for (i, glyph) in [[2, 7, 6, 3, 7], digit, [7, 5, 5, 5, 7]].iter().enumerate() {
                for (y, bits) in glyph.iter().enumerate() {
                    for x in 0..3 {
                        if bits & (4 >> x) != 0 {
                            image.data[(234 + y) * 120 + 108 + 4 * i + x] =
                                ((opacity * 248 + (4 - opacity) * u16::from(background)) / 4) as u8;
                        }
                    }
                }
            }
            encode(&image, png::Compression::Fast).unwrap()
        };
        let target = Point::new(0.5, 0.5).unwrap();
        for opacity in [4, 3] {
            let before = price(24, 8, opacity);
            let unchanged = price(24, 9, opacity);
            let differences = decode(&before)
                .unwrap()
                .data
                .into_iter()
                .zip(decode(&unchanged).unwrap().data)
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(differences, 1);
            let middle = price(100, 9, opacity);
            let latest = price(210, 9, opacity);
            assert!(animated_background(&unchanged, &middle, &latest, target));
            assert_eq!(
                fixed_canvas(&before, &middle, &latest, target),
                Err(Reason::Moved)
            );
            let restored = price(210, 8, opacity);
            assert_eq!(
                fixed_canvas(&before, &middle, &restored, target),
                Err(Reason::PictureReverted)
            );
            assert!(!animated_background(&before, &middle, &restored, target));
            assert!(!animated_background(
                &price(24, 1, opacity),
                &middle,
                &latest,
                target
            ));
            assert!(
                !animated_background(&before, &middle, &latest, target),
                "$80 to $90 at {opacity}/4"
            );
            assert!(!animated_background(
                &unchanged,
                &price(100, 8, opacity),
                &price(210, 8, opacity),
                target
            ));
        }
    }
}
