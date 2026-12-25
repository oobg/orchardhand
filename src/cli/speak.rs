//! `ohand events --speak`: says aloud what happens, with the voice of this computer.
//!
//! It runs in the process that shows the events, so no command ever waits for it.
//! It only says sentences from this file and from [`agents`]: never the name of an app,
//! typed text or a message from somewhere else.

pub mod agents;

use std::{collections::VecDeque, path::PathBuf, process::Stdio, time::Duration};

use serde_json::Value;
use tokio::{
    process::{Child, Command},
    sync::mpsc,
    time::{Instant, sleep, sleep_until},
};

use super::reason::Code;
use crate::{
    hooks,
    phone::{Error, Result},
    serve::state::Store,
};
use agents::{Act, Acts, Ended};

/// Commands that end within this time are told together.
const GATHER: Duration = Duration::from_secs(1);
/// An agent that tries again and again is refused every time.
const SAME: Duration = Duration::from_secs(5);
/// No sentence here takes longer, so the voice hangs then.
const LONGEST: Duration = Duration::from_secs(20);

/// Something to say. The later ones are more important.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum News {
    Started,
    Done,
    Partial,
    Failed,
    Unclear,
    Agent(Act, Ended),
    Refused(&'static str),
    Control(&'static str),
}

impl News {
    /// `None` for what nobody has to hear, such as the parts of a command.
    pub fn of(event: &Value) -> Option<Self> {
        let code = event["reason"].as_str().unwrap_or_default();
        Some(match event["type"].as_str()? {
            "command.started" => Self::Started,
            "command.done" => Self::Done,
            "command.partial" => Self::Partial,
            "command.failed" => Self::Failed,
            "command.unclear" => Self::Unclear,
            "command.refused" => Self::Refused(match code {
                c if c == Code::Protected.as_str() => "Refused. You protect this app.",
                c if c == Code::TakenOver.as_str() => "Refused. You have control.",
                c if c == Code::Locked.as_str() => "Refused. The iPhone is locked.",
                c if c == Code::IosAsks.as_str() => "Refused. Answer the question on the iPhone.",
                _ => "Refused.",
            }),
            "control.taken" => Self::Control("You have control."),
            "control.returned" => Self::Control("You gave control back."),
            "control.lost" => Self::Control("The connection is lost."),
            _ => return None,
        })
    }
}

pub trait Voice {
    /// Begins to say this. It is `important` when nobody may miss it.
    fn say(&mut self, words: &str, important: bool);
    /// Until it has said everything. `false` when it could not.
    fn finished(&mut self) -> impl Future<Output = bool> + Send;
    /// Whether it can stop its own words without stopping those of other programs.
    fn can_stop(&self) -> bool;
    fn stop(&mut self);
    /// Tells once that nothing can be heard.
    fn warn(&self);
}

/// What ended or began since the last time that something was said about it.
#[derive(Default)]
struct Gathered {
    began: bool,
    done: usize,
    partial: usize,
    failed: usize,
    unclear: usize,
    agents: Acts,
    /// When to tell it.
    due: Option<Instant>,
}

impl Gathered {
    fn add(&mut self, news: News) {
        match news {
            News::Started => self.began = true,
            News::Done => self.done += 1,
            News::Partial => self.partial += 1,
            News::Failed => self.failed += 1,
            News::Unclear => self.unclear += 1,
            News::Agent(act, ended) => self.agents.add(act, ended),
            News::Refused(_) | News::Control(_) => return,
        }
        self.due.get_or_insert_with(|| Instant::now() + GATHER);
    }

    fn ended(&self) -> usize {
        self.done + self.went_wrong()
    }

    fn went_wrong(&self) -> usize {
        self.partial + self.failed + self.unclear
    }

    fn is_important(&self) -> bool {
        self.went_wrong() > 0 || self.agents.went_wrong()
    }

    /// It ended the command that began.
    fn was_refused(&mut self) {
        self.began = false;
        if self.ended() == 0 && self.agents.is_empty() {
            self.due = None;
        }
    }

    fn words(&self) -> String {
        if self.ended() == 0 && self.agents.is_empty() {
            return if self.began { "Working." } else { "" }.into();
        }
        let count = |count: usize, word: &str| match count {
            0 => None,
            1 => Some(format!("{word}.")),
            _ => Some(format!("{count} {}.", word.to_lowercase())),
        };
        let all = [
            count(self.done, "Done"),
            count(self.partial, "Partly done"),
            count(self.failed, "Failed"),
            count(self.unclear, "Unclear"),
        ];
        let mut all: Vec<_> = all.into_iter().flatten().collect();
        all.extend(self.agents.words());
        all.join(" ")
    }
}

/// Says the news until there are no more. Never holds up whoever sends them.
pub async fn run(mut news: mpsc::UnboundedReceiver<News>, mut voice: impl Voice) {
    let mut gathered = Gathered::default();
    let mut urgent = VecDeque::new();
    let mut now: Option<(News, Instant)> = None;
    let mut last_refusal: Option<(&'static str, Instant)> = None;
    let mut is_open = true;
    let mut has_warned = false;
    let mut warn = |voice: &_| {
        if !std::mem::replace(&mut has_warned, true) {
            Voice::warn(voice);
        }
    };
    loop {
        if now.is_none() {
            if let Some(next) = urgent.pop_front() {
                if let News::Refused(words) | News::Control(words) = next {
                    voice.say(words, true);
                }
                now = Some((next, Instant::now()));
            } else if gathered
                .due
                .is_some_and(|due| due <= Instant::now() || !is_open)
            {
                let gathered = std::mem::take(&mut gathered);
                voice.say(&gathered.words(), gathered.is_important());
                now = Some((News::Done, Instant::now()));
            } else if !is_open {
                return;
            }
        }
        let later = Instant::now() + LONGEST;
        let ends = now.map_or(later, |(_, began)| began + LONGEST);
        let due = gathered.due.filter(|_| now.is_none()).unwrap_or(later);
        tokio::select! {
            biased;
            came = news.recv(), if is_open => match came {
                None => is_open = false,
                // Nothing from before counts any more.
                Some(control @ News::Control(_)) => {
                    urgent = [control].into();
                    gathered = Gathered::default();
                    last_refusal = None;
                    if voice.can_stop() {
                        voice.stop();
                        now = None;
                    }
                }
                Some(refusal @ News::Refused(words)) => {
                    gathered.was_refused();
                    let is_known = |(last, at): (&str, Instant)| last == words && at.elapsed() < SAME;
                    if last_refusal.is_some_and(is_known) {
                        continue;
                    }
                    last_refusal = Some((words, Instant::now()));
                    // Who has control is said to the end.
                    urgent.retain(|news| matches!(news, News::Control(_)));
                    urgent.push_back(refusal);
                    if voice.can_stop() && !matches!(now, Some((News::Control(_), _))) {
                        voice.stop();
                        now = None;
                    }
                }
                Some(other) => gathered.add(other),
            },
            could = voice.finished(), if now.is_some() => {
                if !could {
                    warn(&voice);
                }
                now = None;
            }
            () = sleep_until(ends), if now.is_some() => {
                warn(&voice);
                voice.stop();
                now = None;
            }
            () = sleep_until(due), if now.is_none() => {}
        }
    }
}

// --- The voice of this computer ---

#[derive(Clone, Copy)]
pub enum Kind {
    /// macOS.
    Say,
    /// Speech Dispatcher, which screen readers on Linux use too.
    Dispatcher,
    Espeak,
    Windows,
}

pub struct Program {
    pub(super) file: PathBuf,
    pub(super) kind: Kind,
    speaking: Option<Child>,
}

impl Program {
    pub fn find() -> Result<Self> {
        let programs: &[(&str, Kind)] = if cfg!(target_os = "macos") {
            &[("say", Kind::Say)]
        } else if cfg!(windows) {
            &[("powershell", Kind::Windows)]
        } else {
            &[
                ("spd-say", Kind::Dispatcher),
                ("espeak-ng", Kind::Espeak),
                ("espeak", Kind::Espeak),
            ]
        };
        let found = programs.iter().find_map(|(name, kind)| {
            Some(Self {
                file: hooks::find(name)?,
                kind: *kind,
                speaking: None,
            })
        });
        found.ok_or_else(|| {
            let names: Vec<_> = programs.iter().map(|(name, _)| *name).collect();
            Error::Invalid(format!(
                "this computer has no voice for --speak. It needs one of these programs: {}",
                names.join(", ")
            ))
        })
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.file);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // Control-C in the terminal is for ohand, which then ends this itself.
        #[cfg(unix)]
        command.process_group(0);
        // The same, and without a window that flashes up.
        #[cfg(windows)]
        command.creation_flags(0x0800_0200);
        command
    }
}

impl Voice for Program {
    fn say(&mut self, words: &str, important: bool) {
        let mut command = self.command();
        match self.kind {
            Kind::Say | Kind::Espeak => command.arg(words),
            // `message` is said to the end, even when a screen reader begins to speak.
            // `notification` is left out while something else speaks.
            Kind::Dispatcher => {
                let priority = if important { "message" } else { "notification" };
                command.args(["--wait", "--priority", priority, words])
            }
            // The words are from this file and have no quotes.
            Kind::Windows => command.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!(
                    "Add-Type -AssemblyName System.Speech; \
                     (New-Object System.Speech.Synthesis.SpeechSynthesizer).Speak('{words}')"
                ),
            ]),
        };
        self.speaking = command.spawn().ok();
    }

    async fn finished(&mut self) -> bool {
        let could = match &mut self.speaking {
            Some(speaking) => speaking.wait().await.is_ok_and(|status| status.success()),
            None => false,
        };
        self.speaking = None;
        could
    }

    fn can_stop(&self) -> bool {
        // One service speaks for all programs there, and `spd-say` can only stop all.
        !matches!(self.kind, Kind::Dispatcher)
    }

    fn stop(&mut self) {
        // Dropping it ends this one program and no other.
        self.speaking = None;
    }

    fn warn(&self) {
        eprintln!(
            "warning: the voice of this computer does not work, so silence does not mean that \
             nothing happens. Try `{}` by itself.",
            self.file.file_stem().unwrap_or_default().display()
        );
    }
}

/// Speaks next to whatever shows the events.
pub struct Speaker {
    news: mpsc::UnboundedSender<News>,
    speaking: tokio::task::JoinHandle<()>,
}

impl Speaker {
    pub fn start() -> Result<Self> {
        let voice = Program::find()?;
        let (news, coming) = mpsc::unbounded_channel();
        Ok(Self {
            news,
            speaking: tokio::spawn(run(coming, voice)),
        })
    }

    pub fn hear(&self, event: &Value) {
        if let Some(news) = News::of(event) {
            let _ = self.news.send(news);
        }
    }

    /// What agents do through the server. Only ends when nobody can know that any more,
    /// and says so.
    pub async fn hear_agents(&self, store: &Store) {
        let hear = |news| {
            let _ = self.news.send(news);
        };
        if let Err(e) = agents::follow(store, hear).await {
            eprintln!("warning: the activity log cannot be read, so agents are not heard: {e}");
            hear(News::Control("What agents do cannot be told any more."));
        }
    }

    /// Says what is left, but not for long.
    pub async fn finish(self, last: News) {
        let _ = self.news.send(last);
        drop(self.news);
        let mut speaking = self.speaking;
        tokio::select! {
            _ = &mut speaking => {}
            () = sleep(LONGEST) => speaking.abort(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;

    /// Takes two seconds for everything, and writes down what it began to say and
    /// whether it got to the end.
    #[derive(Clone, Default)]
    struct Pretend {
        said: Arc<Mutex<Vec<(String, bool)>>>,
        until: Option<Instant>,
        hangs: bool,
        fails: bool,
        shares: bool,
        warned: Arc<Mutex<usize>>,
    }

    impl Voice for Pretend {
        fn say(&mut self, words: &str, _important: bool) {
            assert!(self.until.is_none(), "it still speaks");
            self.said.lock().unwrap().push((words.into(), false));
            self.until = Some(Instant::now() + Duration::from_secs(2));
        }

        async fn finished(&mut self) -> bool {
            match self.until {
                Some(until) if !self.hangs => sleep_until(until).await,
                _ => std::future::pending().await,
            }
            self.said.lock().unwrap().last_mut().unwrap().1 = true;
            self.until = None;
            !self.fails
        }

        fn can_stop(&self) -> bool {
            !self.shares
        }

        fn stop(&mut self) {
            self.until = None;
        }

        fn warn(&self) {
            *self.warned.lock().unwrap() += 1;
        }
    }

    const PROTECTED: News = News::Refused("Refused. You protect this app.");
    const TAKEN: News = News::Control("You have control.");

    /// The news at these milliseconds, and what was said.
    async fn hear(voice: Pretend, all: &[(u64, News)]) -> Vec<(String, bool)> {
        let (news, coming) = mpsc::unbounded_channel();
        let said = voice.said.clone();
        let speaking = tokio::spawn(run(coming, voice));
        let began = Instant::now();
        for (at, one) in all {
            sleep_until(began + Duration::from_millis(*at)).await;
            news.send(*one).unwrap();
        }
        drop(news);
        speaking.await.unwrap();
        let said = said.lock().unwrap();
        said.clone()
    }

    fn whole(words: &[&str]) -> Vec<(String, bool)> {
        words.iter().map(|w| ((*w).to_owned(), true)).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn quick_commands_are_told_together() {
        let voice = Pretend::default;
        let one = [(0, News::Started), (300, News::Done)];
        assert_eq!(hear(voice(), &one).await, whole(&["Done."]));
        let long = [(0, News::Started), (9000, News::Done)];
        assert_eq!(hear(voice(), &long).await, whole(&["Working.", "Done."]));

        // Fifty taps in ten seconds, and one that failed.
        let mut many: Vec<_> = (0..50).map(|i| (i * 200, News::Done)).collect();
        many.push((9_900, News::Failed));
        let said = hear(voice(), &many).await;
        assert!(said.len() <= 6, "{said:?}");
        assert!(said.iter().all(|(_, is_whole)| *is_whole), "{said:?}");
        assert!(said.last().unwrap().0.ends_with("Failed."), "{said:?}");
        let count = |(words, _): &(String, bool)| -> usize {
            words.split(' ').next().unwrap().parse().unwrap()
        };
        assert_eq!(said.iter().map(count).sum::<usize>(), 50);
    }

    #[tokio::test(start_paused = true)]
    async fn refusals_and_control_cut_in_at_once() {
        let voice = Pretend::default;
        let cut = |words: &str| (words.to_owned(), false);
        // "Done." begins after a second and is cut half a second later.
        for (news, words) in [
            (PROTECTED, "Refused. You protect this app."),
            (TAKEN, "You have control."),
        ] {
            let said = hear(voice(), &[(0, News::Done), (1500, news)]).await;
            assert_eq!(said, [vec![cut("Done.")], whole(&[words])].concat());
        }
        // What is about to be said is out of date once the owner has control.
        let said = hear(voice(), &[(0, News::Done), (500, TAKEN)]).await;
        assert_eq!(said, whole(&["You have control."]));
        let said = hear(voice(), &[(0, PROTECTED), (500, TAKEN)]).await;
        assert!(!said[0].1);
        assert_eq!(said[1..], whole(&["You have control."]));
        // It began and did not get far, so nothing is working.
        let said = hear(voice(), &[(0, News::Started), (100, PROTECTED)]).await;
        assert_eq!(said, whole(&["Refused. You protect this app."]));
        // Who has control is said to the end.
        let said = hear(voice(), &[(0, TAKEN), (500, PROTECTED)]).await;
        assert_eq!(
            said,
            whole(&["You have control.", "Refused. You protect this app."])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_same_refusal_is_not_repeated_all_the_time() {
        let many: Vec<_> = (0..20).map(|i| (i * 200, PROTECTED)).collect();
        assert_eq!(hear(Pretend::default(), &many).await.len(), 1);
        let twice = [(0, PROTECTED), (6000, PROTECTED)];
        assert_eq!(hear(Pretend::default(), &twice).await.len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_voice_that_hangs_ends() {
        let voice = Pretend {
            hangs: true,
            ..Pretend::default()
        };
        let warned = voice.warned.clone();
        let said = hear(voice, &[(0, News::Done), (5000, News::Done)]).await;
        assert_eq!(said.len(), 2);
        assert_eq!(*warned.lock().unwrap(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_voice_that_fails_is_told_once() {
        for (fails, times) in [(true, 1), (false, 0)] {
            let voice = Pretend {
                fails,
                ..Pretend::default()
            };
            let warned = voice.warned.clone();
            // Cutting it off is not a failure.
            hear(voice, &[(0, News::Done), (1500, TAKEN), (9000, News::Done)]).await;
            assert_eq!(*warned.lock().unwrap(), times);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_voice_that_others_use_too_is_never_cut() {
        let voice = Pretend {
            shares: true,
            ..Pretend::default()
        };
        let all = [
            (0, News::Done),
            (1500, PROTECTED),
            (1600, TAKEN),
            (1700, News::Done),
        ];
        let said = hear(voice, &all).await;
        assert_eq!(said, whole(&["Done.", "You have control.", "Done."]));
    }

    #[tokio::test(start_paused = true)]
    async fn half_done_is_not_unclear() {
        let all = [(0, News::Partial), (100, News::Unclear)];
        let said = hear(Pretend::default(), &all).await;
        assert_eq!(said, whole(&["Partly done. Unclear."]));
        let event = json!({"type": "command.partial"});
        assert_eq!(News::of(&event), Some(News::Partial));
    }

    /// On Linux the service that speaks is shared with the screen reader.
    #[cfg(unix)]
    #[tokio::test]
    async fn never_stops_what_others_say() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = std::env::temp_dir().join(format!("ohand-voice-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let (file, given) = (dir.join("spd-say"), dir.join("given"));
        let script = format!("#!/bin/sh\necho \"$*\" >> '{}'\n", given.display());
        fs::write(&file, script).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        let mut voice = Program {
            file,
            kind: Kind::Dispatcher,
            speaking: None,
        };
        assert!(!voice.can_stop());
        for (words, important) in [("Done.", false), ("You have control.", true)] {
            voice.say(words, important);
            assert!(voice.finished().await);
        }
        voice.stop();
        drop(voice);
        assert_eq!(
            fs::read_to_string(given).unwrap(),
            "--wait --priority notification Done.\n--wait --priority message You have control.\n"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn says_only_its_own_words() {
        let event = json!({"type": "command.refused", "app": "com.example.SECRET",
            "reason": "SECRET", "state": "SECRET"});
        assert_eq!(News::of(&event), Some(News::Refused("Refused.")));
        for kind in ["input.tap", "input.batch", "something.new"] {
            assert_eq!(News::of(&json!({ "type": kind })), None);
        }
        let known = json!({"type": "command.refused", "reason": "protected"});
        assert_eq!(News::of(&known), Some(PROTECTED));
        assert_eq!(News::of(&json!({"type": "control.taken"})), Some(TAKEN));
    }
}
