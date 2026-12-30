//! Compares two pictures of the screen.

pub(super) use crate::control::picture::{Picture, decode, encode};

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

/// An exception for a single tap on a monitored canvas with no AX controls.
/// Require a fixed, visible target and a majority of stable tiles. Every
/// changed tile must still be moving in the next sample. A newly settled
/// page, even with a button at the old position, does not qualify.
pub(super) fn animated_background(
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
            if !near
                && difference(&a, &b, left, top) >= VISIBLE
                && difference(&b, &c, left, top) >= VISIBLE
            {
                moving += 1;
                continue;
            }
            // Inspect every byte of stable tiles, including small text.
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
