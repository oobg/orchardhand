//! The owner at the terminal: what they hear, in the language of this computer, and
//! what they type.

use std::{
    io::{BufRead, IsTerminal},
    iter,
    sync::{
        Mutex as Now,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::{
    sync::{Mutex, mpsc},
    time::{Instant, sleep},
};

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
    said_at: Now<Instant>,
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
            said_at: Now::new(Instant::now()),
            #[cfg(test)]
            hears: None,
        }
    }

    /// One where these lines are typed and `hears` gets what is shown.
    #[cfg(test)]
    pub fn pretend(
        is_there: bool,
        language: Language,
        lines: mpsc::UnboundedReceiver<String>,
        hears: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        Self {
            language,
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
        self.show_line(&self.text(words), Some(words.line));
    }

    pub fn text(&self, words: &Words) -> String {
        words.told_in(self.language, &self.ohand)
    }

    /// Says the same way, for as long as the process runs.
    pub fn voice(&self) -> impl Fn(&Words) + Send + 'static {
        let (language, ohand) = (self.language, self.ohand.clone());
        move |words| print(&words.told_in(language, &ohand), Some(words.line))
    }

    /// What is to be copied or seen, as it is. Nothing of `ohand` may fail because
    /// the terminal is gone.
    pub fn show(&self, text: &str) {
        self.show_line(text, None);
    }

    fn show_line(&self, text: &str, line: Option<Line>) {
        if let Ok(mut said_at) = self.said_at.lock() {
            *said_at = Instant::now();
        }
        #[cfg(test)]
        if let Some(hears) = &self.hears {
            return hears(text);
        }
        print(text, line);
    }

    /// Says `line` whenever nothing was said for this long, until the work is done. Whoever
    /// only listens could not tell otherwise whether it still goes on.
    pub async fn reminding<T>(
        &self,
        every: Duration,
        line: Line,
        work: impl Future<Output = T>,
    ) -> T {
        let remind = async {
            loop {
                let quiet = self.said_at.lock().map_or(every, |at| at.elapsed());
                if quiet >= every {
                    self.say(&line.into());
                }
                sleep(every.saturating_sub(quiet).max(Duration::from_millis(10))).await;
            }
        };
        tokio::select! {
            biased;
            done = work => done,
            never = remind => never,
        }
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

fn print(text: &str, line: Option<Line>) {
    use std::io::Write as _;
    if line == Some(Line::ThroughRelay) {
        let _ = writeln!(std::io::stderr(), "{text}");
    } else {
        let _ = writeln!(std::io::stdout(), "{text}");
    }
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

/// What was typed, in small letters, also when the keyboard was still on Korean.
pub fn letter(line: &str) -> String {
    const KOREAN: &str = "ㅁㅠㅊㅇㄷㄹㅎㅗㅑㅓㅏㅣㅡㅜㅐㅔㅂㄱㄴㅅㅕㅍㅈㅌㅛㅋ";
    let latin = |c| match KOREAN.chars().zip('a'..='z').find(|(key, _)| *key == c) {
        Some((_, letter)) => letter,
        None => c,
    };
    line.trim().to_lowercase().chars().map(latin).collect()
}

/// Whether this agrees. Everything else is a no.
pub fn is_yes(line: &str) -> bool {
    ["y", "yes", "예", "네"].contains(&letter(line).as_str())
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

    #[test]
    fn hears_every_letter_on_a_korean_keyboard() {
        for (typed, meant) in [
            ("ㅛ", "y"),
            ("ㅣ", "l"),
            (" ㄴ ", "s"),
            ("ㅜ", "n"),
            ("ㅈ", "w"),
            ("ㅁ", "a"),
            ("ㅊ", "c"),
            ("ㅗ", "h"),
            ("ㅂ", "q"),
            ("ㅛㄷㄴ", "yes"),
            ("Y", "y"),
            ("12", "12"),
            ("네", "네"),
        ] {
            assert_eq!(letter(typed), meant);
        }
        for yes in ["y", "YES", "ㅛ", "ㅛㄷㄴ", " 네 ", "예"] {
            assert!(is_yes(yes), "{yes}");
        }
        for no in ["", "n", "ㅜ", "아니요", "yy", "네?", "ye"] {
            assert!(!is_yes(no), "{no}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn says_now_and_then_that_it_goes_on() {
        let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = heard.clone();
        let began = Instant::now();
        let (_types, lines) = mpsc::unbounded_channel();
        let terminal = Terminal::pretend(true, Language::Korean, lines, move |text| {
            log.lock()
                .unwrap()
                .push((began.elapsed().as_secs(), text.to_owned()));
        });
        let work = async {
            sleep(Duration::from_secs(20)).await;
            terminal.show("next");
            sleep(Duration::from_secs(65)).await;
            7
        };
        let every = Duration::from_secs(30);
        let done = terminal.reminding(every, Line::UpdateGoesOn, work).await;
        assert_eq!(done, 7);
        let heard = heard.lock().unwrap();
        let times: Vec<_> = heard.iter().map(|(at, _)| *at).collect();
        // Not right after something else was said.
        assert_eq!(times, [20, 50, 80]);
        assert!(heard[1].1.contains("아직"), "{heard:?}");
    }
}
