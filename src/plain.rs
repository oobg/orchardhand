//! Output without columns, for `--plain`. A screen reader reads one line after the other, so
//! spaces that line things up say nothing there, and hide where one part ends.

use std::sync::atomic::{AtomicBool, Ordering};

static IS_ON: AtomicBool = AtomicBool::new(false);

/// For this process, before it prints anything.
pub fn turn_on() {
    IS_ON.store(true, Ordering::Relaxed);
}

pub fn is_on() -> bool {
    IS_ON.load(Ordering::Relaxed)
}

/// Between two parts of a line.
pub fn gap() -> &'static str {
    if is_on() { ", " } else { "  " }
}

/// As wide as this, except with `--plain`.
pub fn left(text: &str, width: usize) -> String {
    let width = if is_on() { 0 } else { width };
    format!("{text:<width$}")
}

/// The same with the spaces before it.
pub fn right(number: impl ToString, width: usize) -> String {
    let width = if is_on() { 0 } else { width };
    format!("{:>width$}", number.to_string())
}

/// A page of the help, which may line up what stands behind an example.
pub fn page(text: String) -> String {
    if !is_on() {
        return text;
    }
    let lines = text.lines().map(|line| {
        let words = line.trim_start();
        let start = &line[..line.len() - words.len()];
        let words: Vec<_> = words.split(' ').filter(|word| !word.is_empty()).collect();
        format!("{start}{}\n", words.join(" "))
    });
    lines.collect()
}
