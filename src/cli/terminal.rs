//! The owner at the terminal: what they hear, in the language of this computer, and
//! what they type.

use std::io::IsTerminal;

use tokio::sync::{Mutex, mpsc};

use super::setup::words::{self, Language, Words};

pub struct Terminal {
    language: Language,
    /// How to call this program here.
    ohand: String,
    is_there: bool,
    /// Every line that someone types. Reading cannot be stopped, so it has one thread
    /// for all of the command, and no Return is lost between two questions.
    lines: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
}

impl Terminal {
    pub fn new() -> Self {
        Self {
            language: Language::of_this_computer(),
            ohand: words::this_program(),
            is_there: std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
            lines: Mutex::default(),
        }
    }

    pub fn say(&self, words: &Words) {
        self.show(&words.told_in(self.language, &self.ohand));
    }

    /// Says the same way, for as long as the process runs.
    pub fn voice(&self) -> impl Fn(&Words) + Send + 'static {
        let (language, ohand) = (self.language, self.ohand.clone());
        move |words| print(&words.told_in(language, &ohand))
    }

    /// What is to be copied or seen, as it is. Nothing of `ohand` may fail because
    /// the terminal is gone.
    pub fn show(&self, text: &str) {
        print(text);
    }

    /// Whether someone can answer here.
    pub fn is_there(&self) -> bool {
        self.is_there
    }

    /// The next line that someone types. `None` when there will be none.
    pub async fn line(&self) -> Option<String> {
        let mut lines = self.lines.lock().await;
        lines.get_or_insert_with(read_lines).recv().await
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
        for line in std::io::stdin().lines().map_while(std::io::Result::ok) {
            if typed.send(line).is_err() {
                break;
            }
        }
    });
    lines
}

/// What was typed, also when the keyboard was still on Korean.
pub fn letter(line: &str) -> String {
    let line = line.trim().to_lowercase();
    let latin = match line.as_str() {
        "ㅁ" => "a",
        "ㅊ" => "c",
        "ㅂ" => "q",
        "ㄴ" => "s",
        "ㅛ" => "y",
        other => other,
    };
    latin.to_owned()
}
