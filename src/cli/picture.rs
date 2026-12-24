//! Compares two pictures of the screen.

use std::io::Cursor;

use serde::{Deserialize, Serialize};

use crate::phone::Point;

/// Pixels on each side of a square that is compared as a whole.
const SQUARE: usize = 30;
/// Differences below this, out of 255, come from animations and compression.
const VISIBLE: u32 = 10;
/// How much of the screen may differ, for example the display of a calculator.
const MOST: f64 = 0.2;
/// The clock and the battery change on their own.
const STATUS_BAR: f64 = 0.06;
/// Around a point, as a part of the width: about the size of a button.
const NEAR: f64 = 0.07;

pub(super) struct Picture {
    pub width: usize,
    pub height: usize,
    /// Bytes per pixel, and per line.
    pub pixel: usize,
    pub line: usize,
    pub data: Vec<u8>,
}

pub(super) fn decode(png: &[u8]) -> Option<Picture> {
    let mut decoder = png::Decoder::new(Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut data = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut data).ok()?;
    Some(Picture {
        width: info.width as usize,
        height: info.height as usize,
        pixel: info.color_type.samples(),
        line: info.line_size,
        data,
    })
}

/// Whether the places in `points` look the same in both, and most of the rest
/// too. Pictures that cannot be read are different.
pub fn is_alike(before: &[u8], now: &[u8], points: &[Point]) -> bool {
    if before == now {
        return true;
    }
    let (Some(before), Some(now)) = (decode(before), decode(now)) else {
        return false;
    };
    let shape = |p: &Picture| (p.width, p.height, p.pixel, p.line);
    if shape(&before) != shape(&now) {
        return false;
    }
    let (width, height) = (before.width as f64, before.height as f64);
    let near = NEAR * width + SQUARE as f64 / 2.0;
    let (mut all, mut changed) = (0_u32, 0_u32);
    for top in (0..before.height).step_by(SQUARE) {
        for left in (0..before.width).step_by(SQUARE) {
            let (x, y) = ((left + SQUARE / 2) as f64, (top + SQUARE / 2) as f64);
            let is_near = points.iter().any(|point| {
                (point.x() * width - x).abs() <= near && (point.y() * height - y).abs() <= near
            });
            if !is_near && y < STATUS_BAR * height {
                continue;
            }
            let differs = difference(&before, &now, left, top) >= VISIBLE;
            if is_near && differs {
                return false;
            }
            all += 1;
            changed += u32::from(differs);
        }
    }
    f64::from(changed) <= MOST * f64::from(all)
}

/// The mean difference within one square, from every third pixel of every third
/// line.
fn difference(a: &Picture, b: &Picture, left: usize, top: usize) -> u32 {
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

// --- Places that a preset presses ---

/// Squares on each side of a [`Look`].
const GRID: usize = 12;
/// How far a look reaches from its point, as a part of the width: inside of a
/// button.
const REACH: f64 = 0.08;
/// The mean and the largest difference that still counts as the same.
const SAME_MEAN: u32 = 6;
const SAME_MOST: u8 = 48;

/// The brightness around a point, coarse enough to survive compression.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Look(Vec<u8>);

impl Look {
    pub fn is_like(&self, other: &Self) -> bool {
        if self.0.len() != GRID * GRID || other.0.len() != self.0.len() {
            return false;
        }
        let differences = self.0.iter().zip(&other.0).map(|(a, b)| a.abs_diff(*b));
        let sum: u32 = differences.clone().map(u32::from).sum();
        sum <= SAME_MEAN * (GRID * GRID) as u32 && differences.max() <= Some(SAME_MOST)
    }
}

/// The size in pixels, and how each point looks.
pub fn looks(png: &[u8], points: &[Point]) -> Option<((u32, u32), Vec<Look>)> {
    let picture = decode(png)?;
    let size = (
        u32::try_from(picture.width).ok()?,
        u32::try_from(picture.height).ok()?,
    );
    Some((size, points.iter().map(|p| look(&picture, *p)).collect()))
}

fn look(picture: &Picture, point: Point) -> Look {
    let (width, height) = (picture.width as f64, picture.height as f64);
    let square = 2.0 * REACH * width / GRID as f64;
    let mut cells = Vec::with_capacity(GRID * GRID);
    for row in 0..GRID {
        for column in 0..GRID {
            let left = (point.x() - REACH) * width + column as f64 * square;
            let top = point.y() * height - REACH * width + row as f64 * square;
            let range = |from: f64, limit: usize| {
                // A negative number becomes 0.
                (from as usize).min(limit)..((from + square) as usize).min(limit)
            };
            let (mut sum, mut count) = (0_u64, 0_u64);
            for y in range(top, picture.height) {
                for x in range(left, picture.width) {
                    let at = y * picture.line + x * picture.pixel;
                    for value in &picture.data[at..at + picture.pixel.min(3)] {
                        sum += u64::from(*value);
                        count += 1;
                    }
                }
            }
            cells.push((sum / count.max(1)) as u8);
        }
    }
    Look(cells)
}

/// The same picture with a bright cross on every point.
pub fn mark(png: &[u8], points: &[Point]) -> Option<Vec<u8>> {
    const ARM: usize = 24;
    const THICK: usize = 3;
    let mut picture = decode(png)?;
    for point in points {
        let x = (point.x() * picture.width as f64) as usize;
        let y = (point.y() * picture.height as f64) as usize;
        for (across, down) in [(ARM, THICK), (THICK, ARM)] {
            for y in y.saturating_sub(down)..(y + down).min(picture.height) {
                for x in x.saturating_sub(across)..(x + across).min(picture.width) {
                    let at = y * picture.line + x * picture.pixel;
                    for (i, value) in picture.data[at..at + picture.pixel].iter_mut().enumerate() {
                        // Magenta, and opaque where there is an alpha channel.
                        *value = if i == 1 { 0 } else { 255 };
                    }
                }
            }
        }
    }
    // Only looked at once, so time matters more than size.
    encode(&picture, png::Compression::Fastest)
}

/// The same picture with half the width and height, or a third and so on, so that
/// neither is longer than `longest`. `None` when it is small enough already or cannot
/// be read.
pub fn shrink(png: &[u8], longest: usize) -> Option<Vec<u8>> {
    let from = decode(png)?;
    let by = from.width.max(from.height).div_ceil(longest);
    if by < 2 {
        return None;
    }
    let (width, height) = (from.width / by, from.height / by);
    // A screen has nothing behind it, so without the alpha channel.
    let pixel = if from.pixel < 3 { 1 } else { 3 };
    let mut data = Vec::with_capacity(width * height * pixel);
    let mut sums = vec![0_u32; width * pixel];
    let count = u32::try_from(by * by).ok()?;
    for row in 0..height {
        sums.fill(0);
        for y in row * by..(row + 1) * by {
            let line = &from.data[y * from.line..][..width * by * from.pixel];
            let blocks = line.chunks_exact(by * from.pixel);
            for (sums, block) in sums.chunks_exact_mut(pixel).zip(blocks) {
                for from in block.chunks_exact(from.pixel) {
                    for (sum, value) in sums.iter_mut().zip(from) {
                        *sum += u32::from(*value);
                    }
                }
            }
        }
        data.extend(sums.iter().map(|sum| (sum / count) as u8));
    }
    let small = Picture {
        width,
        height,
        pixel,
        line: width * pixel,
        data,
    };
    // It is sent far, so size matters more than a few milliseconds.
    encode(&small, png::Compression::Balanced)
}

pub(super) fn encode(picture: &Picture, compression: png::Compression) -> Option<Vec<u8>> {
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

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (usize, usize) = (600, 1300);

    /// A dark screen with bright rectangles: left, top, right and bottom.
    fn screen(bright: &[(f64, f64, f64, f64)]) -> Vec<u8> {
        let (width, height) = SIZE;
        let mut data = vec![20; width * height * 3];
        for (left, top, right, bottom) in bright {
            let part = |of: usize, part: f64| (of as f64 * part) as usize;
            for y in part(height, *top)..part(height, *bottom) {
                let line = y * width * 3;
                data[line + part(width, *left) * 3..line + part(width, *right) * 3].fill(230);
            }
        }
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&data)
            .unwrap();
        png
    }

    #[test]
    fn a_smaller_picture_shows_the_same() {
        let png = screen(&[(0.5, 0.0, 1.0, 0.5)]);
        assert_eq!(shrink(&png, SIZE.1), None, "it fits");
        assert_eq!(shrink(b"x", 1), None, "not a picture");
        for (longest, size) in [(1299, (300, 650)), (650, (300, 650)), (500, (200, 433))] {
            let small = shrink(&png, longest).unwrap();
            let small = decode(&small).unwrap();
            assert_eq!((small.width, small.height), size);
            let at = |x: f64, y: f64| {
                let (x, y) = (x * size.0 as f64, y * size.1 as f64);
                small.data[y as usize * small.line + x as usize * small.pixel]
            };
            assert_eq!(
                [
                    at(0.25, 0.25),
                    at(0.75, 0.25),
                    at(0.25, 0.75),
                    at(0.75, 0.75)
                ],
                [20, 230, 20, 20]
            );
        }
    }

    #[test]
    fn small_changes_elsewhere_do_not_matter() {
        let button = (0.15, 0.73, 0.25, 0.77);
        let point = [Point::new(0.2, 0.75).unwrap()];
        let before = screen(&[button]);
        for (what, now, alike) in [
            ("the same", screen(&[button]), true),
            ("the clock", screen(&[button, (0.0, 0.0, 1.0, 0.04)]), true),
            ("a display", screen(&[button, (0.3, 0.3, 0.9, 0.4)]), true),
            ("the button is gone", screen(&[]), false),
            (
                "something came next to the button",
                screen(&[button, (0.1, 0.7, 0.14, 0.8)]),
                false,
            ),
            (
                "another page",
                screen(&[button, (0.0, 0.1, 1.0, 0.5)]),
                false,
            ),
            ("not a picture", b"x".to_vec(), false),
        ] {
            assert_eq!(is_alike(&before, &now, &point), alike, "{what}");
        }
    }
}
