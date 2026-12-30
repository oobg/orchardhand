//! Compares two pictures of the screen.

pub(super) use crate::control::picture::{Image, Picture, decode, encode};
#[cfg(test)]
use crate::control::picture::{animated_background, same_pixels};

use crate::phone::Point;

use crate::control::picture::{NEAR, SQUARE, VISIBLE, difference};

/// How much of the screen may differ, for example the display of a calculator.
const MOST: f64 = 0.2;
/// The clock and the battery change on their own.
const STATUS_BAR: f64 = 0.06;

/// Whether the places in `points` look the same in both, and most of the rest
/// too. This sampled comparison is not sufficient to authorize a single tap.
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
    let cols = before.width.div_ceil(SQUARE);
    let rows = before.height.div_ceil(SQUARE);
    let center = |i: usize| (i * SQUARE + SQUARE / 2) as f64;
    let mut targets = vec![false; cols * rows];
    let mut all = 0;
    for row in 0..rows {
        if center(row) >= STATUS_BAR * height {
            all += cols;
        }
    }
    // Compute the exact inclusive bounds with the original distance test.
    // Only the few rows and columns around a point enter the mask.
    let bounds = |at: f64, count: usize| {
        let mid = (at / SQUARE as f64) as usize;
        let reach = (near / SQUARE as f64).ceil() as usize + 1;
        (mid.saturating_sub(reach)..(mid + reach + 1).min(count))
            .filter(move |&i| (at - center(i)).abs() <= near)
    };
    for point in points {
        for row in bounds(point.y() * height, rows) {
            for col in bounds(point.x() * width, cols) {
                let seen = &mut targets[row * cols + col];
                if *seen {
                    continue;
                }
                *seen = true;
                if difference(&before, &now, col * SQUARE, row * SQUARE) >= VISIBLE {
                    return false;
                }
                if center(row) < STATUS_BAR * height {
                    all += 1;
                }
            }
        }
    }
    let mut changed = 0;
    for row in 0..rows {
        if center(row) < STATUS_BAR * height {
            continue;
        }
        for col in 0..cols {
            if !targets[row * cols + col]
                && difference(&before, &now, col * SQUARE, row * SQUARE) >= VISIBLE
            {
                changed += 1;
                if changed as f64 > MOST * all as f64 {
                    return false;
                }
            }
        }
    }
    true
}

/// The same picture with half the width and height, or a third and so on, so that
/// neither is longer than `longest`. `None` when it is small enough already or cannot
/// be read.
pub fn shrink(png: &[u8], longest: usize) -> Option<Vec<u8>> {
    if crate::control::picture::size(png).is_some_and(|(w, h)| w.max(h) as usize <= longest) {
        return None;
    }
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

#[test]
#[ignore = "release comparison of the two blocking stages"]
fn perf_png_reuse() {
    use crate::control::picture::DECODES;
    use std::{sync::Arc, time::Instant};
    let mut picture = Picture {
        width: 1284,
        height: 2778,
        pixel: 4,
        line: 1284 * 4,
        data: vec![42; 1284 * 2778 * 4],
    };
    for row in picture.data.chunks_exact_mut(picture.line) {
        row[..642 * 4].fill(210);
    }
    let mut frame = |value| {
        picture.data[0] = value;
        encode(&picture, png::Compression::Fast).unwrap()
    };
    let first: Arc<[u8]> = frame(210).into();
    let middle = frame(211);
    let last = frame(212);
    let point = Point::new(0.5, 0.5).unwrap();
    let mut samples = [Vec::new(), Vec::new()];
    for i in 0..43 {
        for index in [i % 2, 1 - i % 2] {
            let a = first.clone();
            let b = middle.clone();
            DECODES.set(0);
            let start = Instant::now();
            if index == 0 {
                assert!(!same_pixels(&a, &b));
                assert!(animated_background(&a, &b, &last, point));
            } else {
                let pair = (Image::new(a), Image::new(b));
                assert!(!pair.0.same(&pair.1));
                assert!(pair.0.animated(&pair.1, &Image::new(&last), point));
            }
            let elapsed = start.elapsed().as_micros();
            assert_eq!(DECODES.get(), [5, 3][index]);
            if i >= 3 {
                samples[index].push(elapsed);
            }
        }
    }
    let [before, after] = samples.map(|mut times| {
        times.sort_unstable();
        [times[19], times[37]]
    });
    for (i, label) in ["p50", "p95"].iter().enumerate() {
        eprintln!(
            "{label} before(5) {} us after(3) {} us {:.2}x",
            before[i],
            after[i],
            before[i] as f64 / after[i] as f64
        );
    }
}

#[test]
#[ignore]
fn perf_t2_suite_picture_diff_3frame() {
    use crate::control::picture::bench_t2;
    use std::hint::black_box;
    let point = Point::new(0.5, 0.5).unwrap();
    for pixel in [3, 4] {
        let mut pic = Picture {
            width: 1284,
            height: 2778,
            pixel,
            line: 1284 * pixel,
            data: vec![42; 1284 * 2778 * pixel],
        };
        for row in pic.data.chunks_exact_mut(pic.line) {
            row[..642 * pixel].fill(210);
        }
        let png = |p: &Picture| encode(p, png::Compression::Fast).unwrap();
        let first = png(&pic);
        let mut meta = first.clone();
        // Insert a valid tEXt chunk before IEND.
        meta.splice(
            meta.len() - 12..meta.len() - 12,
            [
                0, 0, 0, 7, 116, 69, 88, 116, 115, 101, 101, 100, 0, 52, 50, 175, 173, 78, 60,
            ],
        );
        let target = 1389 * pic.line + 642 * pixel;
        pic.data[target] += 1;
        let near = png(&pic);
        pic.data[target] -= 1;
        pic.data[0] += 1;
        let far = png(&pic);
        pic.data[0] += 1;
        let last = png(&pic);
        let measure = |case: &str, run: &mut dyn FnMut() -> bool, want: bool| {
            bench_t2(&format!("png{pixel}-{case}"), || {
                assert_eq!(black_box(run()), want)
            });
        };
        measure("same", &mut || same_pixels(&first, black_box(&first)), true);
        measure("meta", &mut || same_pixels(&first, &meta), true);
        measure("pixel", &mut || same_pixels(&first, &near), false);
        measure(
            "near",
            &mut || animated_background(&first, &near, &last, point),
            false,
        );
        measure(
            "far",
            &mut || animated_background(&first, &far, &last, point),
            true,
        );
        measure(
            "shrink",
            &mut || shrink(black_box(&first), 2778).is_none(),
            true,
        );
        let points = vec![point; 100];
        measure("points", &mut || is_alike(&first, &near, &points), true);
    }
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

    #[test]
    fn shrinking_rejects_oversized_and_malformed_pngs_with_or_without_the_shortcut() {
        let good = screen(&[]);
        let mut signature = good.clone();
        signature[0] = 0;
        let mut leading = good.clone();
        // Valid tEXt chunk in an invalid position before IHDR.
        leading.splice(
            8..8,
            [
                0, 0, 0, 7, 116, 69, 88, 116, 115, 101, 101, 100, 0, 52, 50, 175, 173, 78, 60,
            ],
        );
        let mut damaged = good.clone();
        let idat = damaged.windows(4).position(|s| s == b"IDAT").unwrap();
        damaged[idat + 4] ^= 255;
        // A valid RGBA header, one scanline over the 128 MiB limit. Include
        // an IDAT so read_info succeeds and reaches the decoded-size guard.
        let mut huge = Vec::new();
        let mut encoder = png::Encoder::new(&mut huge, 8192, 4097);
        encoder.set_color(png::ColorType::Rgba);
        drop(encoder.write_header().unwrap());
        huge.truncate(33);
        huge.extend_from_slice(&good[idat - 4..]);
        let reader = png::Decoder::new(std::io::Cursor::new(&huge))
            .read_info()
            .unwrap();
        assert_eq!(
            reader.output_buffer_size(),
            Some(128 * 1024 * 1024 + 8192 * 4)
        );
        for bad in [&huge[..], &signature, &good[..19], &leading, &damaged] {
            assert!(decode(bad).is_none());
            for limit in [300, 8192] {
                assert!(shrink(bad, limit).is_none());
            }
        }
    }
}
