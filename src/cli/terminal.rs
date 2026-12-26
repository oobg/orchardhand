//! The owner at the terminal: what they hear, in the language of this computer, and
//! what they type.

use std::{
    io::{BufRead, IsTerminal},
    iter,
    sync::atomic::{AtomicBool, Ordering},
};

use tokio::sync::{Mutex, mpsc};

use super::setup::words::{self, Language, Line, Words};

#[cfg(test)]
type Hears = Box<dyn Fn(&str) + Send + Sync>;

pub struct Terminal {
    language: Language,
    /// How to call this program here.
    ohand: String,
    is_there: bool,
    /// Every line that someone types. Reading cannot be stopped, so it has one thread
    /// for all of the command, and no Return is lost between two questions.
    lines: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
    /// The owner knows that nothing more can be typed.
    is_told: AtomicBool,
    /// Hears what is shown, in place of a real terminal.
    #[cfg(test)]
    hears: Option<Hears>,
}

impl Terminal {
    pub fn new() -> Self {
        Self {
            language: Language::of_this_computer(),
            ohand: words::this_program(),
            is_there: std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
            lines: Mutex::default(),
            is_told: AtomicBool::new(false),
            #[cfg(test)]
            hears: None,
        }
    }

    /// One where these lines are typed and `hears` gets what is shown, in English.
    #[cfg(test)]
    pub fn pretend(
        is_there: bool,
        lines: mpsc::UnboundedReceiver<String>,
        hears: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        Self {
            language: Language::English,
            is_there,
            lines: Mutex::new(Some(lines)),
            hears: Some(Box::new(hears)),
            ..Self::new()
        }
    }

    /// For commands that an agent or another program may also run. Those get English and
    /// the plain name of the program, wherever they are.
    pub fn of_a_command() -> Self {
        let mut terminal = Self::new();
        if !std::io::stdout().is_terminal() {
            terminal.language = Language::English;
            terminal.ohand = "ohand".into();
        }
        terminal
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn say(&self, words: &Words) {
        self.show(&self.text(words));
    }

    pub fn text(&self, words: &Words) -> String {
        words.told_in(self.language, &self.ohand)
    }

    /// Says the same way, for as long as the process runs.
    pub fn voice(&self) -> impl Fn(&Words) + Send + 'static {
        let (language, ohand) = (self.language, self.ohand.clone());
        move |words| print(&words.told_in(language, &ohand))
    }

    /// What is to be copied or seen, as it is. Nothing of `ohand` may fail because
    /// the terminal is gone.
    pub fn show(&self, text: &str) {
        #[cfg(test)]
        if let Some(hears) = &self.hears {
            return hears(text);
        }
        print(text);
    }

    /// Whether someone can answer here.
    pub fn is_there(&self) -> bool {
        self.is_there
    }

    /// The next line that someone types. `None` when there will be none.
    pub async fn line(&self) -> Option<String> {
        let mut lines = self.lines.lock().await;
        let line = lines.get_or_insert_with(read_lines).recv().await;
        // Otherwise everything they type would be lost without a word.
        if line.is_none() && self.is_there && !self.is_told.swap(true, Ordering::Relaxed) {
            self.say(&Line::HearsNoMore.into());
        }
        line
    }

    /// Forgets what was typed before a question, which was not an answer to it.
    pub async fn forget_lines(&self) {
        let mut lines = self.lines.lock().await;
        let lines = lines.get_or_insert_with(read_lines);
        while lines.try_recv().is_ok() {}
    }
}

impl Default for Terminal {
    fn default() -> Self {
        Self::new()
    }
}

fn print(text: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stdout(), "{text}");
}

fn read_lines() -> mpsc::UnboundedReceiver<String> {
    let (typed, lines) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in typed_lines(std::io::stdin().lock()) {
            // What is left of a letter that was only half erased.
            let line = line.replace(char::REPLACEMENT_CHARACTER, "");
            if typed.send(line).is_err() {
                break;
            }
        }
    });
    lines
}

/// Every line until the end. One that is not all text is still one: some terminals erase
/// only a part of a Korean letter.
pub fn typed_lines(mut from: impl BufRead) -> impl Iterator<Item = String> {
    iter::from_fn(move || {
        let mut line = Vec::new();
        // Nothing at all is the end.
        from.read_until(b'\n', &mut line).ok().filter(|n| *n > 0)?;
        let line = String::from_utf8_lossy(&line);
        let line = line.strip_suffix('\n').unwrap_or(&line);
        Some(line.strip_suffix('\r').unwrap_or(line).to_owned())
    })
}

/// What was typed, also when the keyboard was still on Korean.
pub fn letter(line: &str) -> String {
    let line = line.trim().to_lowercase();
    let latin = match line.as_str() {
        "ㅁ" => "a",
        "ㅊ" => "c",
        "ㅗ" => "h",
        "ㅂ" => "q",
        "ㄴ" => "s",
        "ㅛ" => "y",
        other => other,
    };
    latin.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_on_after_a_line_that_is_not_all_text() {
        let typed = b"a\n\xe3\x85c\r\n\n\xff\nlast";
        let lines: Vec<_> = typed_lines(&typed[..]).collect();
        assert_eq!(lines, ["a", "\u{fffd}c", "", "\u{fffd}", "last"]);
    }
}
