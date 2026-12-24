//! A QR code made of text.

use qrcodegen::{QrCode, QrCodeEcc};

/// The empty border that the standard asks for.
const BORDER: i32 = 4;
/// Black on white, whatever the colors of the terminal are. The numbers are fixed
/// colors, and not those that a theme can change.
const BLACK_ON_WHITE: &str = "\x1b[38;5;16;48;5;231m";
const AS_BEFORE: &str = "\x1b[0m";

/// One character for two squares, because characters are twice as high as wide.
pub fn lines(text: &str) -> Option<Vec<String>> {
    let code = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
    let end = code.size() + BORDER;
    let line = |y: i32| {
        let squares: String = (-BORDER..end)
            .map(
                |x| match (code.get_module(x, y), code.get_module(x, y + 1)) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                },
            )
            .collect();
        format!("{BLACK_ON_WHITE}{squares}{AS_BEFORE}")
    };
    Some((-BORDER..end).step_by(2).map(line).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a camera reads from the terminal. Squares are drawn from the characters and
    /// colors alone.
    #[test]
    fn a_camera_reads_the_address() {
        let address = "http://100.101.102.103:7718/#482917";
        let lines = lines(address).unwrap();
        assert!(lines.iter().all(|line| line.starts_with(BLACK_ON_WHITE)));
        let squares = |line: &str, upper: bool| -> Vec<bool> {
            let line = line.strip_prefix(BLACK_ON_WHITE).unwrap();
            let line = line.strip_suffix(AS_BEFORE).unwrap().chars();
            line.map(|c| c == '█' || c == if upper { '▀' } else { '▄' })
                .collect()
        };
        let rows: Vec<Vec<bool>> = lines
            .iter()
            .flat_map(|line| [squares(line, true), squares(line, false)])
            .collect();
        let width = rows[0].len();
        assert!(rows.iter().all(|row| row.len() == width) && width < 60);
        const SIZE: usize = 6;
        let (w, h) = (width * SIZE, rows.len() * SIZE);
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| {
            if rows[y / SIZE][x / SIZE] { 0 } else { 255 }
        });
        let found = image.detect_grids();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].decode().unwrap().1, address);
    }
}
