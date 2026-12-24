//! Presets that the owner made. Their steps name buttons and never places.
//!
//! Before each step the screen is read and has to fit. Then the tap names that reading,
//! so [`Control::tap_read`] refuses it when the screen says something else by then.
//! Nothing here sends anything by another way than the other commands.
//!
//! [`Control::tap_read`]: crate::control::Control::tap_read

use std::{
    fmt, fs,
    future::Future,
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    pin::Pin,
    time::Duration,
};

use clap::{Parser, ValueEnum};
use serde::{Deserialize, Serialize};
use tokio::time::{Instant, sleep};

use super::{
    alias::{check_name, plain},
    answer::{Answer, Ending, Keyboard, Press, Request, Wait, Why},
    ask, preset,
    reason::Code,
    saved::{self, Address},
    script,
};
use crate::{
    check::is_hidden,
    control::tree::names_a_secret,
    elements::{self, Kind, Named, written},
    phone::{Error, Result},
    serve::state::is_bundle_id,
};

const VERSION: u32 = 1;
const FOLDER: &str = "presets";
const MOST_STEPS: usize = 30;
/// How long the next page may take to appear.
const PATIENCE: Duration = Duration::from_secs(8);
const PAUSE: Duration = Duration::from_millis(300);
/// How many names an answer lists when the wanted one is not there.
const MOST_FOUND: usize = 20;

/// Beginnings of words, because of forms such as "Deleting". One too many only costs a
/// question.
const RISKY: [&str; 36] = [
    "accept",
    "approv",
    "bid",
    "block",
    "buy",
    "call",
    "checkout",
    "delet",
    "dial",
    "discard",
    "donat",
    "eras",
    "leave",
    "order",
    "paid",
    "pay",
    "post",
    "publish",
    "purchas",
    "remov",
    "reply",
    "report",
    "resend",
    "reserv",
    "reset",
    "send",
    "share",
    "sign",
    "submit",
    "subscrib",
    "transfer",
    "trash",
    "uninstall",
    "unsubscrib",
    "wipe",
    "withdraw",
];
/// Anywhere in the name, without spaces.
const RISKY_KOREAN: [&str; 35] = [
    "보내",
    "전송",
    "발송",
    "송금",
    "이체",
    "결제",
    "지불",
    "출금",
    "구매",
    "구입",
    "주문",
    "예약",
    "삭제",
    "지우",
    "제거",
    "비우",
    "버리",
    "초기화",
    "게시",
    "등록",
    "올리기",
    "발행",
    "공유",
    "제출",
    "신청",
    "해지",
    "탈퇴",
    "신고",
    "차단",
    "승인",
    "동의",
    "전화",
    "통화",
    "답장",
    "나가기",
];
/// These say nothing about what they do.
const VAGUE: [&str; 16] = [
    "ok",
    "okay",
    "yes",
    "confirm",
    "continue",
    "done",
    "next",
    "proceed",
    "확인",
    "예",
    "네",
    "계속",
    "완료",
    "다음",
    "진행",
    "좋아요",
];

/// Asks the person at the terminal.
pub type Agree = dyn Fn(String) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u32,
    app: String,
    steps: Vec<String>,
}

pub struct Own {
    app: String,
    lines: Vec<String>,
    steps: Vec<Step>,
}

#[derive(Parser)]
#[command(
    no_binary_name = true,
    disable_version_flag = true,
    disable_help_flag = true
)]
enum Step {
    /// Has to be on the screen before the next tap or text, or at the end
    See {
        #[command(flatten)]
        thing: Thing,
    },
    /// Tap the only thing with this type and name
    Tap {
        #[command(flatten)]
        thing: Thing,
        /// Ask a person each time
        #[arg(long)]
        ask: bool,
    },
    /// Type a value that `ohand do` gets
    Type {
        blank: String,
        /// The field, which a step before has tapped
        #[arg(long)]
        name: String,
        #[arg(long = "type", default_value = "text_field")]
        kind: Kind,
        #[arg(long)]
        keyboard: Keyboard,
    },
}

#[derive(clap::Args)]
struct Thing {
    #[arg(long = "type")]
    kind: Kind,
    #[arg(long)]
    name: String,
}

impl fmt::Display for Thing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} \"{}\"", word(self.kind), written(&self.name))
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::See { thing } => write!(f, "see {thing}"),
            Self::Tap { thing, .. } => write!(f, "tap {thing}"),
            Self::Type { blank, name, .. } => {
                write!(f, "type {blank} into \"{}\"", written(name))
            }
        }
    }
}

impl Step {
    fn asks(&self) -> bool {
        matches!(self, Self::Tap { thing, ask } if *ask || is_risky(&thing.name))
    }

    fn wants(&self) -> (Kind, &str) {
        match self {
            Self::See { thing } | Self::Tap { thing, .. } => (thing.kind, &thing.name),
            Self::Type { kind, name, .. } => (*kind, name),
        }
    }

    fn check(&self) -> Result<()> {
        let (kind, name) = self.wants();
        if name.trim().is_empty() {
            return invalid("give the name that is on the screen");
        }
        if matches!(kind, Kind::PasswordField | Kind::Unknown) || names_a_secret(name) != Some(false) {
            return invalid("things that may be secret cannot be part of a preset");
        }
        match self {
            Self::Type { blank, .. } if blank_name(blank).is_none() => invalid(
                "text is not saved. Write a blank like {message}, and give the text to `ohand do`",
            ),
            Self::Type { kind, .. } if !matches!(kind, Kind::TextField | Kind::SearchField) => {
                invalid("text goes into a text_field or a search_field")
            }
            Self::Type { blank, .. } => check_name(blank_name(blank).unwrap_or_default()),
            _ => Ok(()),
        }
    }
}

fn word(kind: Kind) -> String {
    let value = kind.to_possible_value();
    value.map_or_else(String::new, |v| v.get_name().into())
}

fn blank_name(text: &str) -> Option<&str> {
    text.strip_prefix('{')?.strip_suffix('}')
}

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(why.into()))
}

/// Whether pressing it may do something that nobody can take back, as far as its name
/// says so in English or Korean.
fn is_risky(name: &str) -> bool {
    let name: String = plain(name).chars().filter(|c| !is_hidden(*c)).collect();
    let mut words = name.split(|c: char| !c.is_alphanumeric());
    let joined: String = name.split_whitespace().collect();
    words.any(|word| RISKY.iter().any(|risky| word.starts_with(risky)))
        || RISKY_KOREAN.iter().any(|risky| joined.contains(risky))
}

fn is_vague(name: &str) -> bool {
    let name: String = plain(name)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    VAGUE.contains(&&*name)
}

impl Own {
    fn new(app: String, lines: Vec<String>) -> Result<Self> {
        if !is_bundle_id(&app) {
            return invalid("give the app as a bundle ID from `ohand apps`");
        }
        let mut steps = Vec::new();
        for (line, number) in lines.iter().zip(1..) {
            let at = |why: String| Error::Invalid(format!("step {number}: {why}"));
            let step = Step::try_parse_from(script::words(line)?)
                .map_err(|e| at(e.render().to_string().trim_end().into()))?;
            step.check().map_err(|e| at(e.to_string()))?;
            let is_alone = !matches!(steps.last(), Some(Step::See { .. }));
            if matches!(&step, Step::Tap { thing, .. } if is_vague(&thing.name)) && is_alone {
                return Err(at(
                    "this name says nothing about what it does. Put a `see` step before it with \
                     the question that it answers"
                        .into(),
                ));
            }
            steps.push(step);
        }
        if !steps.iter().any(|step| matches!(step, Step::Tap { .. })) {
            return invalid("a preset has to tap something");
        }
        if steps.len() > MOST_STEPS {
            return invalid(format!("at most {MOST_STEPS} steps are possible"));
        }
        Ok(Self { app, lines, steps })
    }

    /// From a file with one step per line.
    pub fn read(app: &str, text: &str) -> Result<Self> {
        let mut lines = Vec::new();
        for line in text.lines() {
            if !script::words(line)?.is_empty() {
                lines.push(line.trim().to_owned());
            }
        }
        Self::new(app.into(), lines)
    }

    pub fn load(dir: &Path, name: &str) -> Result<Self> {
        check_name(name)?;
        let data = fs::read(file(dir, name)).map_err(|_| {
            Error::Invalid("there is no such preset; `ohand preset list` shows all".into())
        })?;
        let damaged = |why: String| {
            Error::Invalid(format!(
                "the preset {name} is damaged: {why}. Save it again"
            ))
        };
        let saved: Saved = serde_json::from_slice(&data).map_err(|e| damaged(e.to_string()))?;
        if saved.version != VERSION {
            return invalid("this preset is for another version of ohand");
        }
        // Somebody may have changed the file.
        Self::new(saved.app, saved.steps).map_err(|e| damaged(e.to_string()))
    }

    pub fn save(&self, dir: &Path, name: &str) -> Result<()> {
        let saved = Saved {
            version: VERSION,
            app: self.app.clone(),
            steps: self.lines.clone(),
        };
        saved::replace(&file(dir, name), &saved)
    }

    /// The blanks in the order of the values.
    fn blanks(&self) -> Vec<&str> {
        let mut blanks = Vec::new();
        for step in &self.steps {
            if let Step::Type { blank, .. } = step
                && let Some(name) = blank_name(blank)
                && !blanks.contains(&name)
            {
                blanks.push(name);
            }
        }
        blanks
    }

    fn asks(&self) -> bool {
        self.steps.iter().any(Step::asks)
    }

    pub fn about(&self) -> String {
        let asks = if self.asks() {
            ", asks a person each time"
        } else {
            ""
        };
        format!("yours, {} steps in {}{asks}", self.steps.len(), self.app)
    }

    pub fn describe(&self) -> String {
        let mut text = format!("app: {}\n", self.app);
        for blank in self.blanks() {
            text += &format!("value: {blank}\n");
        }
        text += "steps:\n";
        for (step, number) in self.steps.iter().zip(1..) {
            let asks = match step.asks() {
                true => "   ! may not be undone, so a person is asked each time",
                false => "",
            };
            text += &format!("  {number}. {step}{asks}\n");
        }
        text.trim_end().into()
    }
}

// --- The list ---

fn file(dir: &Path, name: &str) -> PathBuf {
    dir.join(FOLDER).join(format!("{name}.json"))
}

/// Name and what it is for.
pub fn list(dir: &Path) -> Vec<(String, String)> {
    let files = fs::read_dir(dir.join(FOLDER))
        .into_iter()
        .flatten()
        .flatten();
    let mut names: Vec<String> = files
        .filter_map(|file| Some(file.file_name().to_str()?.strip_suffix(".json")?.to_owned()))
        .filter(|name| check_name(name).is_ok() && !preset::is_built_in(name))
        .collect();
    names.sort();
    let about = |name: &String| Own::load(dir, name).map_or("damaged".into(), |own| own.about());
    names
        .iter()
        .map(|name| (name.clone(), about(name)))
        .collect()
}

/// For the owner, so it takes a person at a terminal.
pub async fn save(dir: &Path, name: &str, own: &Own, person: Option<&Agree>) -> Result<bool> {
    check_name(name)?;
    if preset::is_built_in(name) {
        return invalid(format!("{name} is built in, so choose another name"));
    }
    let old = file(dir, name).exists();
    let question = format!(
        "{}\n{} {name}? [y/N] ",
        own.describe(),
        if old {
            "Replace the preset"
        } else {
            "Save it as"
        }
    );
    if !by_owner(person)?(question).await {
        return Ok(false);
    }
    own.save(dir, name).map(|()| true)
}

pub async fn remove(dir: &Path, name: &str, person: Option<&Agree>) -> Result<bool> {
    check_name(name)?;
    if !file(dir, name).exists() {
        return invalid("you have no preset with this name");
    }
    if !by_owner(person)?(format!("Remove the preset {name}? [y/N] ")).await {
        return Ok(false);
    }
    fs::remove_file(file(dir, name))
        .map_err(|e| Error::Invalid(format!("cannot remove it: {e}")))?;
    Ok(true)
}

fn by_owner(person: Option<&Agree>) -> Result<&Agree> {
    person.ok_or_else(|| {
        Error::Invalid(
            "only the owner changes presets, at a terminal, because this asks a question".into(),
        )
    })
}

/// Whoever sits at the terminal, if this runs in one.
pub fn person() -> Option<Box<Agree>> {
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return None;
    }
    Some(Box::new(|question| {
        Box::pin(async move {
            eprint!("{question}");
            let _ = std::io::stderr().flush();
            let (told, answer) = tokio::sync::oneshot::channel();
            // Waiting for a line cannot be stopped, so it gets a thread of its own.
            std::thread::spawn(move || {
                let mut line = String::new();
                let read = std::io::stdin().read_line(&mut line);
                let _ = told.send(read.is_ok().then_some(line));
            });
            let line = tokio::select! {
                line = answer => line.ok().flatten().unwrap_or_default(),
                _ = tokio::signal::ctrl_c() => {
                    eprintln!();
                    String::new()
                }
            };
            matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
        })
    }))
}

// --- Running one ---

/// What is needed of a reading, which `ohand screen --json` gives too.
#[derive(Deserialize)]
struct Page {
    screen_id: String,
    complete: bool,
    app: App,
    elements: Vec<Element>,
}

#[derive(Deserialize)]
struct App {
    bundle_id: Option<String>,
}

#[derive(Deserialize)]
struct Element {
    #[serde(rename = "type")]
    kind: Kind,
    name: Option<String>,
    enabled: Option<bool>,
    focused: Option<bool>,
}

impl Page {
    fn all(&self, (kind, name): (Kind, &str)) -> Vec<&Element> {
        let fits = |e: &&Element| e.kind == kind && e.name.as_deref() == Some(name);
        self.elements.iter().filter(fits).collect()
    }

    /// Why this step cannot be done here, if it cannot.
    fn differs(&self, app: &str, step: &Step) -> Option<String> {
        if self.app.bundle_id.as_deref() != Some(app) {
            return Some("another app is in front".into());
        }
        if !self.complete {
            return Some("a part of the screen did not arrive".into());
        }
        let found = self.all(step.wants());
        let (kind, name) = step.wants();
        let what = format!("{} \"{}\"", word(kind), written(name));
        match (step, found.as_slice()) {
            (_, []) => Some(format!("there is no {what}")),
            (Step::See { .. }, _) => None,
            (_, [one]) if one.enabled == Some(false) => Some(format!("{what} is turned off")),
            (Step::Type { .. }, [one]) if one.focused != Some(true) => {
                Some(format!("the keyboard does not type into {what}"))
            }
            (_, [_]) => None,
            (_, several) => Some(format!("{} have the name of {what}", several.len())),
        }
    }

    /// What is there of the same type, so that somebody sees what changed.
    fn similar(&self, step: &Step) -> String {
        let (kind, _) = step.wants();
        let names = self.elements.iter().filter(|e| e.kind == kind);
        let names: Vec<_> = names.filter_map(|e| e.name.as_deref()).collect();
        let mut text = format!("{}\n", elements::NOTE);
        for name in names.iter().take(MOST_FOUND) {
            text += &format!("{} \"{}\"\n", word(kind), written(name));
        }
        if names.is_empty() {
            text += &format!("no {} with a name\n", word(kind));
        } else if names.len() > MOST_FOUND {
            text += &format!("and {} more\n", names.len() - MOST_FOUND);
        }
        text
    }
}

struct Running<'a> {
    dir: &'a Path,
    address: &'a Address,
    own: &'a Own,
    /// How many steps are done.
    done: usize,
    /// Whether something was pressed or typed.
    has_sent: bool,
    timing: Vec<super::answer::Step>,
}

/// Why it did not go on.
enum Ended {
    /// Boxed, because it is large.
    Answered(Box<Answer>),
    Failed(Error),
}

impl From<Error> for Ended {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

type Going<T> = std::result::Result<T, Ended>;

impl Running<'_> {
    async fn ask(&mut self, request: &Request) -> Result<Answer> {
        let mut answer = ask(self.dir, self.address, request).await?;
        self.timing.append(&mut answer.timing);
        Ok(answer)
    }

    /// Says where it stopped. Only what was sent before counts for how it ended.
    fn stop(&mut self, at: usize, mut answer: Answer) -> Ended {
        if answer.outcome != Ending::Unknown {
            answer.outcome = match self.has_sent {
                true => Ending::Partial,
                false => Ending::NotSent,
            };
        }
        let why = answer.reason.take();
        let why = why.unwrap_or_else(|| Why::new(Code::Refused, "it did not work"));
        answer.reason = Some(Why {
            message: match self.own.steps.get(at) {
                Some(step) => format!("step {} ({step}): {}", at + 1, why.message),
                None => why.message,
            },
            ..why
        });
        self.finish(answer)
    }

    fn finish(&mut self, mut answer: Answer) -> Ended {
        answer.done = Some(self.done);
        answer.timing = std::mem::take(&mut self.timing);
        answer.text = None;
        Ended::Answered(Box::new(answer))
    }

    fn refuse(&mut self, at: usize, code: Code, why: &str) -> Ended {
        self.stop(at, Answer::new(Ending::NotSent, Some(Why::new(code, why))))
    }

    /// Reads the screen until all of these steps fit, for a while.
    async fn fits(
        &mut self,
        steps: std::ops::RangeInclusive<usize>,
        until: Instant,
    ) -> Going<Page> {
        let own = self.own;
        loop {
            let read = Request::Read {
                json: true,
                ids: false,
            };
            let answer = self.ask(&read).await?;
            let code = answer.reason.as_ref().map(|why| why.code.clone());
            let is_late = Instant::now() >= until;
            if answer.outcome != Ending::Ok {
                // It only looked while one page gave way to the next.
                if code.as_deref() == Some(Code::AppChanged.as_str()) && !is_late {
                    sleep(PAUSE).await;
                    continue;
                }
                return Err(self.stop(*steps.end(), answer));
            }
            let page: Page = serde_json::from_str(&answer.text.unwrap_or_default())
                .map_err(|e| Error::Invalid(format!("the screen cannot be read: {e}")))?;
            let differs = steps.clone().find_map(|at| {
                let step = &own.steps[at];
                page.differs(&own.app, step).map(|why| (at, why))
            });
            let Some((at, why)) = differs else {
                return Ok(page);
            };
            if is_late {
                let mut answer =
                    Answer::new(Ending::NotSent, Some(Why::new(Code::ScreenDiffers, why)));
                // What another app shows has nothing to do with this.
                if page.app.bundle_id.as_deref() == Some(&own.app) {
                    answer.screen = Some(page.similar(&own.steps[at]));
                }
                return Err(self.stop(at, answer));
            }
            sleep(PAUSE).await;
        }
    }

    /// `first` is where the `see` steps before this one begin.
    async fn tap(
        &mut self,
        first: usize,
        at: usize,
        person: Option<&Agree>,
        show: bool,
    ) -> Going<Answer> {
        let Step::Tap { thing, .. } = &self.own.steps[at] else {
            return Err(Error::Invalid("this is no tap".into()).into());
        };
        let asks = self.own.steps[at].asks();
        let until = Instant::now() + PATIENCE;
        loop {
            let page = self.fits(first..=at, until).await?;
            if asks {
                let question = format!(
                    "Step {} taps {thing} in {}. This may not be undone. Look at the iPhone. Tap it? [y/N] ",
                    at + 1,
                    self.own.app
                );
                let agreed = match person {
                    Some(person) => person(question).await,
                    None => false,
                };
                if !agreed {
                    return Err(self.refuse(at, Code::Stopped, "nobody agreed to it"));
                }
            }
            let tap = Request::TapNamed {
                named: Named {
                    name: thing.name.clone(),
                    kind: Some(thing.kind),
                    number: None,
                    screen: Some(page.screen_id),
                },
                press: Press::Once,
                wait: Wait::Seen,
                show,
            };
            let answer = self.ask(&tap).await?;
            if answer.outcome == Ending::Sent {
                return Ok(answer);
            }
            let moved = [Code::ScreenChanged, Code::AppChanged].map(Code::as_str);
            let has_moved = answer.outcome == Ending::NotSent
                && matches!(&answer.reason, Some(why) if moved.contains(&&*why.code));
            // The person agreed to what was there before.
            if !has_moved || asks || Instant::now() >= until {
                return Err(self.stop(at, answer));
            }
            sleep(PAUSE).await;
        }
    }

    async fn write(&mut self, first: usize, at: usize, text: &str, show: bool) -> Going<Answer> {
        let Step::Type { keyboard, .. } = &self.own.steps[at] else {
            return Err(Error::Invalid("this is no text".into()).into());
        };
        self.fits(first..=at, Instant::now() + PATIENCE).await?;
        // Typing relies on a picture. The screen has to fit after it too.
        let picture = self.ask(&Request::Screen).await?;
        if picture.outcome != Ending::Ok {
            let why = picture.reason;
            return Err(self.stop(at, Answer::new(Ending::NotSent, why)));
        }
        self.fits(first..=at, Instant::now()).await?;
        let typing = Request::Type {
            text: text.into(),
            keyboard: Some(*keyboard),
            capture: picture.capture,
            show,
        };
        let answer = self.ask(&typing).await?;
        match answer.outcome {
            Ending::Sent => Ok(answer),
            _ => Err(self.stop(at, answer)),
        }
    }
}

/// Opens the app and does one step after the other. Errors leave the values out.
pub async fn run(
    dir: &Path,
    address: &Address,
    own: &Own,
    values: &[String],
    show: bool,
    person: Option<&Agree>,
) -> Result<Answer> {
    let blanks = own.blanks();
    if values.len() != blanks.len() || values.iter().any(String::is_empty) {
        return invalid(match blanks.is_empty() {
            true => "this preset takes no values".into(),
            false => format!("this preset needs: {}", blanks.join(", ")),
        });
    }
    let mut running = Running {
        dir,
        address,
        own,
        done: 0,
        has_sent: false,
        timing: Vec::new(),
    };
    let ended = match running.go(values, show, person).await {
        // An error does not say that some steps were done already.
        Err(Ended::Failed(error)) if running.has_sent => {
            running.refuse(own.steps.len(), Code::Refused, &error.to_string())
        }
        Err(ended) => ended,
        Ok(answer) => running.finish(answer),
    };
    match ended {
        Ended::Answered(answer) => Ok(*answer),
        Ended::Failed(error) => Err(error),
    }
}

impl Running<'_> {
    async fn go(&mut self, values: &[String], show: bool, person: Option<&Agree>) -> Going<Answer> {
        let own = self.own;
        // Before anything is done, and not halfway.
        if person.is_none()
            && let Some(at) = own.steps.iter().position(Step::asks)
        {
            let why = "it may not be undone, so a person has to agree at a terminal each time";
            return Err(self.refuse(at, Code::NeedsPerson, why));
        }
        let open = Request::Open {
            app: own.app.clone(),
            show: false,
        };
        let mut result = self.ask(&open).await?;
        if result.outcome != Ending::Sent || result.reason.is_some() {
            return Err(self.stop(own.steps.len(), result));
        }
        let blanks = own.blanks();
        let is_see = |step: &Step| matches!(step, Step::See { .. });
        let last = own.steps.iter().rposition(|step| !is_see(step));
        // Where the `see` steps before the next one begin.
        let mut first = 0;
        for (at, step) in own.steps.iter().enumerate() {
            let show = show && Some(at) == last;
            result = match step {
                Step::See { .. } => continue,
                Step::Tap { .. } => self.tap(first, at, person, show).await?,
                Step::Type { blank, .. } => {
                    let index = blanks.iter().position(|b| Some(*b) == blank_name(blank));
                    let text = index.and_then(|i| values.get(i)).map_or("", String::as_str);
                    self.write(first, at, text, show).await?
                }
            };
            self.has_sent = true;
            self.done = at + 1;
            first = at + 1;
        }
        if first < own.steps.len() {
            let end = own.steps.len() - 1;
            self.fits(first..=end, Instant::now() + PATIENCE).await?;
            self.done = own.steps.len();
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "com.example.notes";

    #[test]
    fn names_that_may_not_be_undone_are_known() {
        for name in [
            "Send",
            "SEND MONEY",
            "Pay $10",
            "Place order",
            "Delete",
            "Deleting…",
            "Post",
            "Ｓｅｎｄ",
            "S\u{200b}end",
            "보내기",
            "10,000원 결제하기",
            "모두 삭제",
            "지우기",
            "구매 하기",
            "Buy Now",
            "Sign out",
            "Payment",
        ] {
            assert!(is_risky(name), "{name}");
        }
        for name in [
            "Save",
            "Cancel",
            "Compose",
            "취소",
            "저장",
            "새로운 메시지",
            "Display",
        ] {
            assert!(!is_risky(name), "{name}");
        }
    }

    #[test]
    fn a_step_names_a_thing_and_holds_no_text_and_no_place() {
        let read = |text: &str| Own::read(APP, text).map(|own| own.describe());
        let good = "# A note\nsee --type heading --name Notes\ntap --type button --name New\n\n\
                    type {text} --name Body --keyboard english\ntap --type button --name Send";
        let text = read(good).unwrap();
        assert!(text.contains("value: text"), "{text}");
        assert!(
            text.contains("4. tap button \"Send\"   ! may not be undone"),
            "{text}"
        );
        assert!(text.contains("2. tap button \"New\"\n"), "{text}");
        for bad in [
            "",
            "see --type button --name New",
            "tap 0.5 0.5",
            "tap --name New",
            "tap --type button",
            "tap --type button --name ' '",
            "tap --type button --name New --number 2",
            "tap --type password_field --name Code",
            "tap --type unknown --name New",
            "tap --type text_field --name Password",
            "tap --type button --name New\ntype hello --name Body --keyboard english",
            "tap --type button --name New\ntype {text} --name Body",
            "tap --type button --name New\ntype {text} --name Password --keyboard english",
            "tap --type button --name New\ntype {text} --type button --name New --keyboard english",
            "open com.example.notes",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
        assert!(Own::read("Notes", good).is_err());
    }

    #[test]
    fn a_name_that_says_nothing_needs_its_question() {
        for name in ["OK", "확인", "Yes"] {
            let tap = format!("tap --type button --name {name}");
            let why = Own::read(APP, &tap).err().unwrap().to_string();
            assert!(why.contains("`see`"), "{why}");
            let asked = format!("see --type text --name 'Save it?'\n{tap}");
            assert!(Own::read(APP, &asked).is_ok(), "{name}");
        }
    }
}
