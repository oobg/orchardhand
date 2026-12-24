//! Compares two pictures of the screen.

use std::io::Cursor;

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

struct Picture {
    width: usize,
    height: usize,
    /// Bytes per pixel, and per line.
    pixel: usize,
    line: usize,
    data: Vec<u8>,
}

fn decode(png: &[u8]) -> Option<Picture> {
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
