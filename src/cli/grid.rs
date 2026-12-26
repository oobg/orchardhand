//! A grid over a picture of the screen, so that a cell can be named instead of
//! measuring a point.
//!
//! A cell only becomes a point here. The input itself is the same as any other and
//! names the picture with the grid, so it is refused once that is not the last one.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{
    answer::{Answer, Ending, Size, Why},
    picture::{self, Picture},
    reason::Code,
    saved,
    zones::Area,
};

/// The last grid that was drawn, in the folder of ohand.
const FILE: &str = "grid.json";
/// A letter names each column.
pub const MOST: u16 = 26;
/// In pixels. The name of a cell needs that much.
const SMALLEST: usize = 20;
/// The pixels of a letter, without the gap to the next one.
const LETTER: (usize, usize) = (5, 7);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    /// The picture that shows it.
    pub capture: String,
    pub size: Size,
    /// What was in front then.
    #[serde(default)]
    pub app: Option<String>,
}

impl Grid {
    /// `None` when none was drawn, or when the file cannot be read.
    pub fn load(dir: &Path) -> Option<Self> {
        let text = std::fs::read(dir.join(FILE)).ok()?;
        serde_json::from_slice(&text).ok()
    }

    /// The grid that `capture` and `columns` mean, if they are given.
    pub fn wanted(dir: &Path, columns: Option<u16>, capture: Option<&str>) -> Result<Self, Why> {
        let no_grid = |text: String| Why::new(Code::NoGrid, text);
        let grid = Self::load(dir).ok_or_else(|| no_grid("no grid was drawn yet".into()))?;
        if columns.is_some_and(|columns| columns != grid.size.columns) {
            return Err(no_grid(format!(
                "the last grid has {} columns, so the same name means another place there",
                grid.size.columns
            )));
        }
        if capture.is_some_and(|name| name != grid.capture) {
            return Err(no_grid("that is not the picture with the last grid".into()));
        }
        Ok(grid)
    }

    /// The middle of a cell like `H12`, or of a ninth of it like `H12.3`, as
    /// fractions of the screen.
    pub fn point(&self, cell: &str) -> Result<(f64, f64), Why> {
        let invalid = |text| Why::new(Code::Invalid, text);
        let (column, row, ninth) = read(cell).ok_or_else(|| {
            invalid(format!(
                "`{}` is no cell; write a letter and a number like H12, or H12.3 for a ninth of it",
                cell.escape_debug()
            ))
        })?;
        let Size { columns, rows } = self.size;
        if column >= columns || row >= rows {
            return Err(invalid(format!(
                "{cell} is outside of the grid, which ends at {}",
                name(columns - 1, rows - 1)
            )));
        }
        // 1 to 9 like on a telephone. 5 is the middle.
        let ninth = ninth.unwrap_or(5) - 1;
        let part = |cell: u16, ninth: u16, of: u16| {
            (f64::from(cell) + (f64::from(ninth) + 0.5) / 3.0) / f64::from(of)
        };
        Ok((part(column, ninth % 3, columns), part(row, ninth / 3, rows)))
    }
}

impl Grid {
    /// From one cell to another, both included, like `B6:O30`.
    pub fn area(&self, cells: &str) -> Result<Area, Why> {
        let invalid = |text: String| Why::new(Code::Invalid, text);
        let cell = |cell: &str| match read(cell) {
            Some((column, row, None)) => self.point(cell).map(|_| (column, row)),
            _ => Err(invalid(format!(
                "`{}` is no zone; write its first and last cell like B6:O30",
                cells.escape_debug()
            ))),
        };
        let (one, other) = cells.split_once(':').unwrap_or((cells, ""));
        let (one, other) = (cell(one)?, cell(other)?);
        let part = |cell: u16, of: u16| f64::from(cell) / f64::from(of);
        let Size { columns, rows } = self.size;
        Ok(Area {
            left: part(one.0.min(other.0), columns),
            top: part(one.1.min(other.1), rows),
            right: part(one.0.max(other.0) + 1, columns),
            bottom: part(one.1.max(other.1) + 1, rows),
            is_off_limits: false,
        })
    }
}

/// Column and row from 0, and the ninth from 1.
fn read(cell: &str) -> Option<(u16, u16, Option<u16>)> {
    let number = |text: &str| {
        let is_plain = text.bytes().all(|b| b.is_ascii_digit()) && !text.starts_with('0');
        text.parse::<u16>().ok().filter(|_| is_plain)
    };
    let letter = cell.chars().next().filter(char::is_ascii_alphabetic)?;
    let column = u16::from(letter.to_ascii_uppercase() as u8 - b'A');
    let (row, ninth) = match cell[1..].split_once('.') {
        Some((row, ninth)) => (row, Some(number(ninth).filter(|n| *n <= 9)?)),
        None => (&cell[1..], None),
    };
    Some((column, number(row)? - 1, ninth))
}

fn name(column: u16, row: u16) -> String {
    let letter = char::from(b'A' + column.min(MOST - 1) as u8);
    format!("{letter}{}", row + 1)
}

/// Draws a grid on the picture of an answer and remembers it for the next input. A
/// picture without its grid is not handed out.
pub fn put_on(dir: &Path, answer: &mut Answer, columns: u16) {
    let (Some(png), Some(capture)) = (&answer.png, &answer.capture) else {
        return;
    };
    let drawn = draw(png, columns).and_then(|(png, size)| {
        let grid = Grid {
            capture: capture.clone(),
            size,
            app: answer.app.clone(),
        };
        let saved = saved::replace_record(&dir.join(FILE), &grid);
        saved.map_err(|e| e.to_string()).map(|()| (png, size))
    });
    match drawn {
        Ok((png, size)) => {
            answer.png = Some(png);
            answer.grid = Some(size);
        }
        Err(why) => {
            answer.png = None;
            answer.capture = None;
            let message = format!("the grid could not be drawn: {why}");
            if answer.outcome == Ending::Ok {
                answer.outcome = Ending::Failed;
                answer.reason = Some(Why::new(Code::Refused, message));
            } else if answer.reason.is_none() {
                // An input that went out stays sent, so that nobody repeats it.
                answer.reason = Some(Why::new(Code::NoPicture, message));
            }
        }
    }
}

/// With as many rows as keep the cells about square.
fn draw(png: &[u8], columns: u16) -> Result<(Vec<u8>, Size), String> {
    let mut picture = picture::decode(png).ok_or("the picture cannot be read")?;
    let (width, height) = (picture.width, picture.height);
    // Nobody knows yet where a point of such a picture is on the iPhone.
    if width > height {
        return Err(
            "the picture is wider than high, and ohand works with the iPhone upright".into(),
        );
    }
    let side = width as f64 / f64::from(columns);
    let rows = (height as f64 / side).round() as u16;
    if side < SMALLEST as f64 || rows == 0 || height / usize::from(rows) < SMALLEST {
        return Err(format!("the picture is too small for {columns} columns"));
    }
    // Where a column or row begins.
    let edge = |n: u16, of: u16, length: usize| usize::from(n) * length / usize::from(of);
    for column in 1..columns {
        let x = edge(column, columns, width);
        // Dark beside bright shows on every screen.
        fill(&mut picture, (x - 1, 0), (1, height), 0, 50);
        fill(&mut picture, (x, 0), (1, height), 255, 50);
    }
    for row in 1..rows {
        let y = edge(row, rows, height);
        fill(&mut picture, (0, y - 1), (width, 1), 0, 50);
        fill(&mut picture, (0, y), (width, 1), 255, 50);
    }
    // As large as three letters fit. The middle of the cell stays free.
    let scale = (side as usize / 21).clamp(1, 5);
    for row in 0..rows {
        for column in 0..columns {
            let at = (
                edge(column, columns, width) + 1,
                edge(row, rows, height) + 1,
            );
            write(&mut picture, at, &name(column, row), scale);
        }
    }
    let png = picture::encode(&picture, png::Compression::Fastest);
    Ok((
        png.ok_or("the picture cannot be written")?,
        Size { columns, rows },
    ))
}

/// White on a dark box.
fn write(picture: &mut Picture, (left, top): (usize, usize), text: &str, scale: usize) {
    let step = LETTER.0 + 1;
    let size = ((text.len() * step + 1) * scale, (LETTER.1 + 2) * scale);
    fill(picture, (left, top), size, 0, 70);
    for (i, letter) in text.bytes().enumerate() {
        for (y, line) in shape(letter).iter().enumerate() {
            for x in (0..LETTER.0).filter(|x| line >> (LETTER.0 - 1 - x) & 1 == 1) {
                let at = (left + (i * step + x + 1) * scale, top + (y + 1) * scale);
                fill(picture, at, (scale, scale), 255, 100);
            }
        }
    }
}

/// Mixes `percent` of a gray into a rectangle.
fn fill(
    picture: &mut Picture,
    (left, top): (usize, usize),
    (width, height): (usize, usize),
    gray: u32,
    percent: u32,
) {
    // The last channel of two or four says how opaque it is.
    let colors = (picture.pixel - 1) | 1;
    for y in top..(top + height).min(picture.height) {
        for x in left..(left + width).min(picture.width) {
            let at = y * picture.line + x * picture.pixel;
            for value in &mut picture.data[at..at + colors] {
                *value = ((u32::from(*value) * (100 - percent) + gray * percent) / 100) as u8;
            }
        }
    }
}

/// One byte per line, and one bit per pixel.
fn shape(letter: u8) -> [u8; LETTER.1] {
    const LETTERS: [[u8; LETTER.1]; 26] = [
        [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A],
        [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        [0x11, 0x11, 0x11, 0x0A, 0x04, 0x04, 0x04],
        [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
    ];
    const DIGITS: [[u8; LETTER.1]; 10] = [
        [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
    ];
    match letter {
        b'A'..=b'Z' => LETTERS[usize::from(letter - b'A')],
        b'0'..=b'9' => DIGITS[usize::from(letter - b'0')],
        _ => [0; LETTER.1],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(columns: u16, rows: u16) -> Grid {
        Grid {
            capture: "a-1".into(),
            size: Size { columns, rows },
            app: None,
        }
    }

    fn plain(width: usize, height: usize, pixel: usize, value: u8) -> Vec<u8> {
        let picture = Picture {
            width,
            height,
            pixel,
            line: width * pixel,
            data: vec![value; width * height * pixel],
        };
        picture::encode(&picture, png::Compression::Fastest).unwrap()
    }

    #[test]
    fn a_name_is_the_middle_of_its_cell() {
        let grid = grid(16, 35);
        let near = |cell: &str, x: f64, y: f64| {
            let point = grid.point(cell).unwrap();
            assert!(
                (point.0 - x).abs() < 1e-9 && (point.1 - y).abs() < 1e-9,
                "{cell}: {point:?}"
            );
        };
        near("A1", 0.5 / 16.0, 0.5 / 35.0);
        near("h12", 7.5 / 16.0, 11.5 / 35.0);
        near("P35", 15.5 / 16.0, 34.5 / 35.0);
        near("H12.5", 7.5 / 16.0, 11.5 / 35.0);
        // The third is at the top right, the seventh at the bottom left.
        near("H12.3", (7.0 + 2.5 / 3.0) / 16.0, (11.0 + 0.5 / 3.0) / 35.0);
        near("H12.7", (7.0 + 0.5 / 3.0) / 16.0, (11.0 + 2.5 / 3.0) / 35.0);
    }

    #[test]
    fn a_zone_has_all_cells_between_its_corners() {
        let grid = grid(16, 32);
        let whole = grid.area("A1:P32").unwrap();
        assert_eq!((whole.left, whole.top), (0.0, 0.0));
        assert_eq!((whole.right, whole.bottom), (1.0, 1.0));
        let part = grid.area("c9:E16").unwrap();
        assert_eq!((part.left, part.top), (2.0 / 16.0, 0.25));
        assert_eq!((part.right, part.bottom), (5.0 / 16.0, 0.5));
        for same in ["E16:C9", "E9:C16", "C16:E9"] {
            assert_eq!(grid.area(same).unwrap(), part, "{same}");
        }
        assert!(grid.area("B2:B2").is_ok());
        for bad in [
            "", "B6", "B6:", ":B6", "B6:Q1", "B6:A33", "B6.1:C9", "B6:C9:D1",
        ] {
            assert_eq!(grid.area(bad).unwrap_err().code, "invalid", "{bad}");
        }
    }

    #[test]
    fn anything_else_is_no_cell() {
        let grid = grid(16, 35);
        for bad in [
            "", "H", "12", "H0", "H012", "HH1", "H+1", "H-1", "H 1", "H1.", "H1.0", "H1.10",
            "H1.5.5", "é1", "Hé", "Q1", "A36", "A99999",
        ] {
            let why = grid.point(bad).unwrap_err();
            assert_eq!(why.code, "invalid", "{bad}");
        }
        assert!(grid.point("Q1").unwrap_err().message.contains("P35"));
    }

    #[test]
    fn the_point_of_every_cell_is_between_its_drawn_lines() {
        for (width, height, columns) in [(1179, 2556, 16), (1206, 2622, 7), (750, 1334, 26)] {
            let png = plain(width, height, 3, 128);
            let (png, size) = draw(&png, columns).unwrap();
            let drawn = picture::decode(&png).unwrap();
            // Bright lines on the last row and column of pixels, away from the names.
            let bright = |x: usize, y: usize| drawn.data[y * drawn.line + x * 3] > 150;
            let across: Vec<usize> = (0..width).filter(|x| bright(*x, height - 1)).collect();
            let down: Vec<usize> = (0..height).filter(|y| bright(width - 1, *y)).collect();
            assert_eq!(across.len(), usize::from(columns) - 1);
            assert_eq!(down.len(), usize::from(size.rows) - 1);
            let grid = grid(columns, size.rows);
            for row in 0..size.rows {
                for column in 0..columns {
                    let (x, y) = grid.point(&name(column, row)).unwrap();
                    let before = |lines: &[usize], at: f64| {
                        lines.iter().filter(|l| **l as f64 <= at).count()
                    };
                    assert_eq!(before(&across, x * width as f64), usize::from(column));
                    assert_eq!(before(&down, y * height as f64), usize::from(row));
                }
            }
            let (across, down) = (
                width / usize::from(columns),
                height / usize::from(size.rows),
            );
            assert!(across.abs_diff(down) <= across / 10, "{across} x {down}");
        }
    }

    #[test]
    fn names_show_on_bright_and_dark_screens_and_leave_the_middle_free() {
        for columns in 2..=MOST {
            let (png, size) = draw(&plain(1179, 2556, 1, 128), columns).unwrap();
            let drawn = picture::decode(&png).unwrap();
            let grid = grid(columns, size.rows);
            let (x, y) = grid.point("A1").unwrap();
            let at = (y * 2556.0) as usize * drawn.line + (x * 1179.0) as usize;
            assert_eq!(drawn.data[at], 128, "{columns}");
        }
        for (pixel, value) in [(1, 0), (2, 255), (3, 0), (3, 255), (4, 128)] {
            let (png, size) = draw(&plain(1179, 2556, pixel, value), 16).unwrap();
            assert_eq!((size.columns, size.rows), (16, 35));
            let drawn = picture::decode(&png).unwrap();
            let at = |x: usize, y: usize| drawn.data[y * drawn.line + x * pixel];
            let named: Vec<u8> = (0..27 * 60).map(|i| at(2 + i % 60, 2 + i / 60)).collect();
            assert!(named.contains(&255), "{pixel} {value}");
            assert!(named.iter().any(|v| *v < 100), "{pixel} {value}");
            assert_eq!(at(36, 40), value);
            if pixel % 2 == 0 {
                let mut opaque = drawn.data.iter().skip(pixel - 1).step_by(pixel);
                assert!(opaque.all(|v| *v == value), "{pixel}");
            }
        }
    }

    #[test]
    fn a_picture_that_is_too_small_turned_or_broken_gets_no_grid() {
        assert!(draw(&plain(1300, 600, 3, 0), 16).is_err());
        assert!(draw(b"x", 16).is_err());
        assert!(draw(&plain(300, 650, 3, 0), 16).is_err());
        assert!(draw(&plain(300, 301, 3, 0), 26).is_err());
    }
}
