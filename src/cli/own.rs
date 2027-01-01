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
    Asker,
    alias::check_name,
    answer::{Answer, Ending, Keyboard, Press, Request, Wait, Why},
    preset, question,
    reason::Code,
    revealed,
    saved::{self, Address},
    script,
    session::shown,
    setup::words::Language,
    terminal::{is_yes, typed_lines},
    times::tasks::{self, Began, Kind as Task},
    uses::{self, Doubt, Version, Went},
    why,
};

use crate::{
    control::tree::{Orientation, names_a_secret},
    elements::{self, Kind, Named, OF_A_CODE, Part, may_be_of_a_code, written},
    phone::{Error, Result},
    risk::{Asks, asks, ends_something, ends_what_is_asked, first_risky, is_risky, is_vague},
    serve::state::is_bundle_id,
};

mod asked;
mod away;
mod fix;
mod look;
pub mod walk;

pub(super) use asked::{
    NotAsked, accept_note, remove_note, save_note, show_to_agents, touch_again,
};
pub(super) use away::check_room;
pub use away::{hint, in_use, is_away, list_away, list_with_uses, restore};
pub use look::look;

const VERSION: u32 = 1;
const FOLDER: &str = "presets";
const MOST_STEPS: usize = 30;
/// How long the next page may take to appear.
const PATIENCE: Duration = Duration::from_secs(8);
const PAUSE: Duration = Duration::from_millis(300);
/// For the version of an app, which nothing depends on. The run is over by then.
const VERSION_PATIENCE: Duration = Duration::from_secs(2);
/// How many names an answer lists when the wanted one is not there.
const MOST_FOUND: usize = 20;
/// Of a text on the screen, in a question.
const MOST_QUOTED: usize = 200;
const NEEDS: &str = "it may not be undone, so a person has to agree at a terminal each time";

/// `None` when they left instead of answering.
type Answering = Pin<Box<dyn Future<Output = Option<String>> + Send>>;

/// Whoever sits at the terminal, and how to ask them.
pub struct Person {
    ask: Box<dyn Fn(String) -> Answering + Send + Sync>,
    language: Language,
}

impl Person {
    pub fn new(
        language: Language,
        ask: impl Fn(String) -> Answering + Send + Sync + 'static,
    ) -> Self {
        Self {
            ask: Box::new(ask),
            language,
        }
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub(crate) async fn ask(&self, question: String) -> Option<String> {
        (self.ask)(question).await
    }
}

pub async fn agrees(person: &Person, question: String) -> bool {
    let line = person.ask(question).await.unwrap_or_default();
    is_yes(&line)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u32,
    app: String,
    steps: Vec<String>,
    /// Only in a draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by: Option<By>,
}

/// The agent that made a draft.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct By {
    pub connection: String,
    /// As the agent calls itself, so it can say anything.
    pub agent: String,
}

pub struct Own {
    app: String,
    lines: Vec<String>,
    by: Option<By>,
    steps: Vec<Step>,
    /// Where it was loaded from. `None` for steps that are not saved.
    name: Option<String>,
    /// See [`PATIENCE`].
    patience: Duration,
}

#[derive(Parser)]
#[command(
    no_binary_name = true,
    disable_version_flag = true,
    disable_help_flag = true
)]
pub(super) enum Step {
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
pub(super) struct Thing {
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
    /// Whether it asks a person, whatever is on the screen.
    fn always_asks(&self) -> bool {
        matches!(self, Self::Tap { thing, ask } if *ask || asks(&thing.name) == Asks::Always)
    }

    /// Whether it asks a person when something risky is on the screen.
    fn asks_near_risk(&self) -> bool {
        matches!(self, Self::Tap { thing, .. } if asks(&thing.name) == Asks::NearRisk)
    }

    /// Whether it asks a person when the screen asks about ending something.
    fn asks_near_end(&self) -> bool {
        matches!(self, Self::Tap { thing, .. } if ends_something(&thing.name))
    }

    pub(super) fn wants(&self) -> (Kind, &str) {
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
        if matches!(kind, Kind::PasswordField | Kind::Unknown)
            || names_a_secret(name) != Some(false)
        {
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

/// No button, field or picture.
fn is_plain(kind: Kind) -> bool {
    matches!(kind, Kind::Heading | Kind::Text | Kind::Unknown)
}

pub(super) fn word(kind: Kind) -> String {
    let value = kind.to_possible_value();
    value.map_or_else(String::new, |v| v.get_name().into())
}

fn blank_name(text: &str) -> Option<&str> {
    text.strip_prefix('{')?.strip_suffix('}')
}

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(why.into()))
}

/// A message about something from a file, which can hold anything. On one line and
/// without what changes a terminal.
fn printable(message: &str) -> String {
    const MOST: usize = 400;
    let line = shown(message);
    let words: Vec<_> = line.split_whitespace().collect();
    words.join(" ").chars().take(MOST).collect()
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
                .map_err(|e| at(printable(&e.render().to_string())))?;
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
        Ok(Self {
            app,
            lines,
            by: None,
            steps,
            name: None,
            patience: PATIENCE,
        })
    }

    /// From a file with one step per line.
    pub fn read(app: &str, text: &str) -> Result<Self> {
        let mut lines = Vec::new();
        for line in text.lines() {
            if !script::words(line)?.is_empty() {
                lines.push(line.trim().to_owned());
            }
        }
        let own = Self::new(app.into(), lines)?;
        own.check_keys()?;
        Ok(own)
    }

    /// Whether this step taps a key that may belong to a code.
    fn is_of_a_code(&self, at: usize) -> bool {
        let step = &self.steps[at];
        matches!(step, Step::Tap { .. }) && may_be_of_a_code(Some(&self.app), step.wants().1)
    }

    fn key_of_a_code(&self) -> Option<usize> {
        (0..self.steps.len()).find(|at| self.is_of_a_code(*at))
    }

    /// Before it is saved. One that was saved already can still be shown, changed and removed.
    pub(super) fn check_keys(&self) -> Result<()> {
        match self.key_of_a_code() {
            Some(at) => invalid(format!("step {}: {OF_A_CODE}", at + 1)),
            None => Ok(()),
        }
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
        // What serde says would quote the file.
        let saved: Saved = serde_json::from_slice(&data)
            .map_err(|e| damaged(format!("something in line {} is not from ohand", e.line())))?;
        if saved.version != VERSION {
            return invalid("this preset is for another version of ohand");
        }
        // Somebody may have changed the file.
        let own = Self::new(saved.app, saved.steps).map_err(|e| damaged(e.to_string()))?;
        Ok(Self {
            name: Some(name.into()),
            ..own.made_by(saved.by)
        })
    }

    #[cfg(test)]
    pub(crate) fn waits_for(self, patience: Duration) -> Self {
        Self { patience, ..self }
    }

    /// Whether the preset with this name still is this one.
    pub(super) fn is_saved(&self, dir: &Path, name: &str) -> bool {
        Self::load(dir, name).is_ok_and(|now| now.app == self.app && now.lines == self.lines)
    }

    pub(super) fn made_by(self, by: Option<By>) -> Self {
        Self { by, ..self }
    }

    pub(super) fn by(&self) -> Option<&By> {
        self.by.as_ref()
    }

    pub fn save(&self, dir: &Path, name: &str) -> Result<()> {
        self.replace(dir, name, None)
    }

    fn replace(&self, dir: &Path, name: &str, expected: Option<&Self>) -> Result<()> {
        self.check_keys()?;
        let _lock = uses::lock(dir)?;
        if expected.is_some_and(|old| !old.is_saved(dir, name)) {
            return invalid("it was changed or removed in the meantime");
        }
        let same = self.is_saved(dir, name);
        let saved = Saved {
            version: VERSION,
            app: self.app.clone(),
            steps: self.lines.clone(),
            by: self.by.clone(),
        };
        saved::replace(&file(dir, name), &saved)?;
        if !same {
            forget_records(dir, name)?;
        }
        Ok(())
    }

    fn note_time(&self, dir: &Path, name: &str, began: &Began, took: Duration) -> Result<()> {
        let _lock = uses::lock(dir)?;
        if !self.is_saved(dir, name) {
            return Ok(());
        }
        let steps = uses::hash(&self.lines);
        tasks::note(dir, (Task::Preset, name), Some(&steps), began, took)
    }

    /// What it types into and taps, without what the owner may have changed: the names of the
    /// blanks, the questions, and what has to be on the screen.
    fn does(&self) -> impl Iterator<Item = (bool, (Kind, &str))> {
        let steps = self.steps.iter();
        steps
            .filter(|step| !matches!(step, Step::See { .. }))
            .map(|step| (matches!(step, Step::Type { .. }), step.wants()))
    }

    pub(super) fn app(&self) -> &str {
        &self.app
    }

    pub(super) fn lines(&self) -> &[String] {
        &self.lines
    }

    pub(super) fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// The blanks in the order of the values.
    pub(crate) fn blanks(&self) -> Vec<&str> {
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

    /// Whether this step always asks a person, because of its name or of what the
    /// `see` steps right before it say.
    pub(super) fn asks_at(&self, at: usize) -> bool {
        let Some(step) = self.steps.get(at) else {
            return false;
        };
        let before = self.steps[..at].iter().rev();
        let sees = before.map_while(|step| match step {
            Step::See { thing } => Some(thing),
            _ => None,
        });
        let sees: Vec<_> = sees.collect();
        let texts: Vec<_> = sees.iter().map(|thing| &*thing.name).collect();
        let plain = sees.iter().filter(|thing| is_plain(thing.kind));
        let plain: Vec<_> = plain.map(|thing| &*thing.name).collect();
        step.always_asks()
            || step.asks_near_risk() && texts.iter().any(|name| is_risky(name))
            || ends_what_is_asked(step.wants().1, &texts, &plain).is_some()
    }

    fn asks(&self) -> bool {
        (0..self.steps.len()).any(|at| self.asks_at(at))
    }

    /// The taps that do not always ask, with their numbers.
    fn quiet(&self) -> Vec<(usize, &Step)> {
        let taps = self.steps.iter().enumerate();
        taps.filter(|(at, step)| matches!(step, Step::Tap { .. }) && !self.asks_at(*at))
            .map(|(at, step)| (at + 1, step))
            .collect()
    }

    /// Makes these steps ask, from a line with their numbers.
    pub(super) fn ask_before(&mut self, numbers: &str) -> std::result::Result<(), NotAsked> {
        let quiet: Vec<usize> = self.quiet().iter().map(|(number, _)| *number).collect();
        let mut lines = self.lines.clone();
        let words = numbers.split(|c: char| c.is_whitespace() || c == ',');
        for word in words.filter(|word| !word.is_empty()) {
            let number = word.parse().ok().filter(|n| quiet.contains(n));
            let Some(number) = number else {
                return Err(NotAsked::NoSuchStep(printable(word)));
            };
            let line = &mut lines[number - 1];
            // Not at the end, where a comment may be.
            match line.strip_prefix("tap") {
                Some(rest) if !line.contains("--ask") => *line = format!("tap --ask{rest}"),
                _ => return Err(NotAsked::ByHand(number)),
            }
        }
        let new = Self::new(self.app.clone(), lines);
        let new = new.map_err(|why| NotAsked::Broken(why.to_string()))?;
        *self = new.made_by(self.by.take());
        Ok(())
    }

    pub(super) fn steps_in_app(&self) -> String {
        format!("{} steps in {}", self.steps.len(), self.app)
    }

    pub fn about(&self) -> String {
        let asks = if self.asks() {
            ", asks a person each time"
        } else {
            ""
        };
        format!("yours, {}{asks}", self.steps_in_app())
    }

    pub fn describe(&self) -> String {
        let mut text = format!("app: {}\n", self.app);
        for blank in self.blanks() {
            text += &format!("value: {blank}\n");
        }
        text += "steps:\n";
        for (at, step) in self.steps.iter().enumerate() {
            let asks = self.when_it_asks(at, step);
            text += &format!("  {}. {step}{asks}\n", at + 1);
        }
        text.trim_end().into()
    }

    /// Without looking at the screen.
    fn when_it_asks(&self, at: usize, step: &Step) -> &'static str {
        match self.asks_at(at) {
            _ if self.is_of_a_code(at) => "   ! a person has to tap this key",
            true => "   ! asks a person each time",
            false if step.asks_near_risk() => "   ? asks if the screen has a word like delete",
            false if step.asks_near_end() => "   ? asks if the screen asks about ending something",
            false => "",
        }
    }
}

// --- The list ---

fn file(dir: &Path, name: &str) -> PathBuf {
    dir.join(FOLDER).join(format!("{name}.json"))
}

/// Name and what it is for, with the ones that were put away.
pub fn list(dir: &Path) -> Vec<(String, String)> {
    names(dir)
        .into_iter()
        .map(|name| {
            let about = Own::load(dir, &name).map_or("damaged".into(), |own| own.about());
            (name, about)
        })
        .collect()
}

/// For matching a name without reading every preset's steps.
pub(crate) fn names(dir: &Path) -> Vec<String> {
    let files = fs::read_dir(dir.join(FOLDER))
        .into_iter()
        .flatten()
        .flatten();
    let mut names: Vec<String> = files
        .filter_map(|file| Some(file.file_name().to_str()?.strip_suffix(".json")?.to_owned()))
        .filter(|name| check_name(name).is_ok() && !preset::is_built_in(name))
        .collect();
    names.sort();
    names
}

/// Whether there is a preset with these steps. The owner may have made some of them ask.
pub(crate) fn has(dir: &Path, app: &str, lines: &[String]) -> bool {
    has_one(dir, app, lines, |_, _| true)
}

/// The same for what agents may know.
pub(crate) fn has_revealed(dir: &Path, app: &str, lines: &[String]) -> bool {
    has_one(dir, app, lines, |name, own| {
        revealed::is_revealed(dir, name, own)
    })
}

fn has_one(dir: &Path, app: &str, lines: &[String], counts: impl Fn(&str, &Own) -> bool) -> bool {
    let Ok(wanted) = Own::read(app, &lines.join("\n")) else {
        return false;
    };
    list(dir).iter().any(|(name, _)| {
        Own::load(dir, name)
            .is_ok_and(|own| own.app == app && own.does().eq(wanted.does()) && counts(name, &own))
    })
}

/// In seconds since 1970.
fn saved_at(dir: &Path, name: &str) -> Option<u64> {
    uses::changed_at(&file(dir, name))
}

fn seen(dir: &Path, name: &str, own: &Own) -> uses::Seen {
    uses::seen(dir, name, &own.lines, saved_at(dir, name))
}

/// Whether it went on not fitting its app, so that only a person at a terminal may run it.
pub(crate) fn is_doubted(dir: &Path, name: &str, own: &Own) -> bool {
    uses::doubt(dir, name, &own.lines).is_some()
}

/// Whether agents may hear of it, if the owner chose that.
pub(super) fn is_offered(dir: &Path, name: &str, own: &Own) -> bool {
    !is_away(dir, name, own) && !is_doubted(dir, name, own)
}

/// What tells its steps from others. `None` without such a preset.
pub fn steps_of(dir: &Path, name: &str) -> Option<String> {
    let own = Own::load(dir, name).ok()?;
    Some(uses::hash(&own.lines))
}

/// Adds how it went.
fn about_with_uses(dir: &Path, (name, mut about): (String, String)) -> (String, String) {
    if let Ok(own) = Own::load(dir, &name) {
        let seen = seen(dir, &name, &own);
        if !seen.counts.is_empty() {
            about += &format!(", {}", seen.counts);
        }
        if revealed::is_revealed(dir, &name, &own) {
            about += ", agents see its name";
        }
        for mark in seen.marks {
            about += &format!("  ! {mark}");
        }
    }
    (name, about)
}

/// Its steps and how it went.
pub fn show(dir: &Path, name: &str) -> Result<String> {
    let own = Own::load(dir, name)?;
    let seen = seen(dir, name, &own);
    let mut text = own.describe();
    if !seen.counts.is_empty() {
        text += &format!("\n{}", seen.counts);
    }
    if revealed::is_revealed(dir, name, &own) {
        text += &format!(
            "\nAgents see its name and its app. `ohand preset hide {name}` takes that back."
        );
    }
    for mark in &seen.marks {
        text += &format!("\n! {mark}");
    }
    if is_away(dir, name, &own) {
        text += &format!(
            "\nIt was put away, so it is not in the list and agents do not see it. \
             `ohand preset restore {name}` brings it back, and so does running it."
        );
    }
    if let Some(step) = seen.step {
        text += &format!(
            "\nThe preset was not changed. Go to the page of step {step} on the iPhone, and see with \
             `ohand screen` what is there now. When exactly one thing there has a similar name, \
             `ohand do {name}` at a terminal asks whether to use it. Otherwise save the steps again, or do \
             the task once more and make a draft of it with `ohand skill draft`."
        );
    }
    Ok(text)
}

/// For the owner, so it takes a person at a terminal.
pub async fn save(dir: &Path, name: &str, mut own: Own, person: Option<&Person>) -> Result<bool> {
    check_name(name)?;
    if preset::is_built_in(name) {
        return invalid(format!("{name} is built in, so choose another name"));
    }
    let person = away::owner_with_room(dir, name, &own, person)?;
    let language = person.language;
    let mut before = asked::steps(&own, language);
    loop {
        let quiet = own.quiet();
        if quiet.is_empty() {
            break;
        }
        let question = format!("{before}\n{}", asked::quiet(&quiet, language));
        let Some(numbers) = person.ask(question).await else {
            return Ok(false);
        };
        match own.ask_before(&numbers) {
            Ok(()) if numbers.trim().is_empty() => {
                before = String::new();
                break;
            }
            // Shows what is left.
            Ok(()) => before = asked::steps(&own, language),
            Err(why) => before = why.told_in(language),
        }
    }
    if !before.is_empty() {
        before += "\n";
    }
    before += &asked::save(name, file(dir, name).exists(), language);
    if !agrees(person, before).await {
        return Ok(false);
    }
    own.save(dir, name).map(|()| true)
}

pub async fn remove(dir: &Path, name: &str, person: Option<&Person>) -> Result<bool> {
    check_name(name)?;
    if !file(dir, name).exists() {
        return invalid("you have no preset with this name");
    }
    let person = by_owner(person)?;
    if !agrees(person, asked::remove(name, person.language)).await {
        return Ok(false);
    }
    delete(dir, name).map(|()| true)
}

pub(super) fn exists(dir: &Path, name: &str) -> bool {
    file(dir, name).exists()
}

/// The caller holds the preset lock. An identical preset saved later starts fresh.
fn forget_records(dir: &Path, name: &str) -> Result<()> {
    uses::forget(dir, name);
    tasks::forget_preset(dir, name)
}

/// Without a question.
pub(super) fn delete(dir: &Path, name: &str) -> Result<()> {
    let _lock = uses::lock(dir)?;
    fs::remove_file(file(dir, name))
        .map_err(|e| Error::Invalid(format!("cannot remove it: {e}")))?;
    forget_records(dir, name)?;
    // A new one with this name starts hidden.
    revealed::hide(dir, name)
}

pub(super) fn by_owner(person: Option<&Person>) -> Result<&Person> {
    person.ok_or_else(|| {
        Error::Invalid(
            "only the owner changes presets, at a terminal, because this asks a question".into(),
        )
    })
}

/// If this runs in a terminal.
pub fn person() -> Option<Person> {
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return None;
    }
    Some(Person::new(Language::of_this_computer(), |question| {
        Box::pin(async move {
            eprint!("{question}");
            let _ = std::io::stderr().flush();
            let (told, answer) = tokio::sync::oneshot::channel();
            // Waiting for a line cannot be stopped, so it gets a thread of its own.
            std::thread::spawn(move || {
                let _ = told.send(typed_lines(std::io::stdin().lock()).next());
            });
            let answer = async {
                tokio::select! {
                    line = answer => line.ok().flatten(),
                    _ = tokio::signal::ctrl_c() => {
                        eprintln!();
                        None
                    }
                }
            };
            match saved::folder() {
                Ok(dir) => question::waiting(&dir, answer).await,
                Err(_) => answer.await,
            }
        })
    }))
}

// --- Running one ---

/// What is needed of a reading, which `ohand screen --json` gives too.
#[derive(Clone, Deserialize)]
pub(super) struct Page {
    pub(super) screen_id: String,
    #[serde(default)]
    screen: Direction,
    complete: bool,
    app: App,
    elements: Vec<Element>,
}

#[derive(Clone, Default, Deserialize)]
struct Direction {
    orientation: Option<Orientation>,
}

#[derive(Clone, Deserialize)]
struct App {
    bundle_id: Option<String>,
}

#[derive(Clone, Deserialize)]
pub(super) struct Element {
    #[serde(rename = "type")]
    pub(super) kind: Kind,
    pub(super) name: Option<String>,
    value: Option<String>,
    pub(super) enabled: Option<bool>,
    focused: Option<bool>,
    on: Option<bool>,
}

impl Element {
    fn texts(&self) -> impl Iterator<Item = &str> {
        let both = [self.name.as_deref(), self.value.as_deref()];
        both.into_iter().flatten()
    }
}

impl Page {
    /// Presets save names only. Every run starts with a new direction and
    /// keeps it through the last step, even when the same labels reappear.
    pub(super) fn direction(
        &self,
        pinned: &mut Option<Orientation>,
    ) -> std::result::Result<(), Why> {
        let way = Orientation::for_input(self.screen.orientation).map_err(|r| Why::from(&r))?;
        if *pinned.get_or_insert(way) != way {
            return Err(Why::from(&crate::control::Reason::Landscape));
        }
        Ok(())
    }

    pub(super) fn request() -> Request {
        Request::Read {
            json: true,
            ids: false,
            // A thing in another section could have the same name.
            part: Part::All,
        }
    }

    /// Takes it out of the answer to [`Self::request`].
    pub(super) fn of(answer: &mut Answer) -> Result<Self> {
        // What serde says could quote the screen.
        serde_json::from_str(&answer.text.take().unwrap_or_default())
            .map_err(|_| Error::Invalid("the screen cannot be read".into()))
    }

    pub(super) fn is_of(&self, app: &str) -> bool {
        self.app.bundle_id.as_deref() == Some(app)
    }

    /// Why nothing on it can be chosen for this app, if so.
    pub(super) fn is_whole(&self, app: &str) -> std::result::Result<(), String> {
        if !self.is_of(app) {
            return Err("another app is in front".into());
        }
        if !self.complete {
            return Err("a part of the screen did not arrive".into());
        }
        Ok(())
    }

    /// Everything of one of these types with exactly one of these names.
    pub(super) fn any(&self, kinds: &[Kind], names: &[String]) -> Vec<&Element> {
        let is_named = |e: &&Element| e.name.as_ref().is_some_and(|name| names.contains(name));
        let all = self.elements.iter().filter(|e| kinds.contains(&e.kind));
        all.filter(is_named).collect()
    }

    fn all(&self, (kind, name): (Kind, &str)) -> Vec<&Element> {
        let fits = |e: &&Element| e.kind == kind && e.name.as_deref() == Some(name);
        self.elements.iter().filter(fits).collect()
    }

    /// Why this step cannot be done here, if it cannot.
    fn differs(&self, app: &str, step: &Step) -> Option<String> {
        if let Err(why) = self.is_whole(app) {
            return Some(why);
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

    /// What on it makes this step one that may not be undone.
    fn risk(&self, step: &Step) -> Option<&str> {
        let texts: Vec<_> = self.elements.iter().flat_map(Element::texts).collect();
        let near = || first_risky(texts.iter().copied());
        if let Some(risk) = step.asks_near_risk().then(near).flatten() {
            return Some(risk);
        }
        let plain = self.elements.iter().filter(|e| is_plain(e.kind));
        let plain: Vec<_> = plain.flat_map(Element::texts).collect();
        ends_what_is_asked(step.wants().1, &texts, &plain)
    }

    /// What is there of the same type, so that somebody sees what changed.
    fn similar(&self, step: &Step) -> String {
        self.names_of(&[step.wants().0])
    }

    pub(super) fn names_of(&self, kinds: &[Kind]) -> String {
        let same = self.elements.iter().filter(|e| kinds.contains(&e.kind));
        let named = same.filter_map(|e| Some((e.kind, e.name.as_deref()?)));
        let named: Vec<_> = named.collect();
        let mut text = format!("{}\n", elements::NOTE);
        for (kind, name) in named.iter().take(MOST_FOUND) {
            text += &format!("{} \"{}\"\n", word(*kind), written(name));
        }
        if named.is_empty() {
            let kinds: Vec<_> = kinds.iter().map(|kind| word(*kind)).collect();
            text += &format!("no {} with a name\n", kinds.join(" or "));
        } else if named.len() > MOST_FOUND {
            text += &format!("and {} more\n", named.len() - MOST_FOUND);
        }
        text
    }
}

struct Running<'a> {
    asker: Asker<'a>,
    own: &'a Own,
    direction: Option<Orientation>,
    /// How many steps are done.
    done: usize,
    /// Whether something was pressed or typed.
    has_sent: bool,
    /// The step that was not on a whole screen of the right app.
    differed: Option<usize>,
    /// What the owner may change so that it fits.
    fix: Option<fix::Fix>,
    values: &'a [String],
    timing: Vec<super::answer::Step>,
    /// The last reading before each step, for [`walk`].
    seen: Option<&'a mut Vec<walk::Seen>>,
    /// How long a person took to answer.
    asked: Duration,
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

/// How all steps ended, when one of them ended like this. `sent`: one before it was
/// sent.
pub(super) fn overall(step: Ending, sent: bool) -> Ending {
    match step {
        Ending::Unknown | Ending::Partial => step,
        _ if sent => Ending::Partial,
        _ => Ending::NotSent,
    }
}

type Going<T> = std::result::Result<T, Ended>;

impl Running<'_> {
    async fn ask(&mut self, request: &Request) -> Result<Answer> {
        let mut answer = self.asker.ask(request).await?;
        self.timing.append(&mut answer.timing);
        Ok(answer)
    }

    /// Says where it stopped. Only what was sent before counts for how it ended.
    fn stop(&mut self, at: usize, mut answer: Answer) -> Ended {
        answer.outcome = overall(answer.outcome, self.has_sent);
        let why = answer.reason.take();
        let why = why.unwrap_or_else(|| Why::new(Code::Refused, "it did not work"));
        answer.reason = Some(Why {
            message: match self.own.steps.get(at) {
                // Its name is the digit.
                Some(_) if why.code == Code::DigitKey.as_str() => {
                    format!("step {}: {}", at + 1, why.message)
                }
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
        answer.labs = self.asker.labs();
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
            let mut answer = self.ask(&Page::request()).await?;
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
            let page = Page::of(&mut answer)?;
            if page.is_of(&own.app)
                && let Err(why) = page.direction(&mut self.direction)
            {
                return Err(self.stop(*steps.end(), Answer::new(Ending::NotSent, Some(why))));
            }
            let differs = steps.clone().find_map(|at| {
                let step = &own.steps[at];
                page.differs(&own.app, step).map(|why| (at, why))
            });
            let fits = differs.is_none();
            if (fits || is_late)
                && let Some(seen) = &mut self.seen
            {
                seen.retain(|seen| seen.at != *steps.end());
                seen.push(walk::Seen {
                    at: *steps.end(),
                    page: page.clone(),
                    fits,
                });
            }
            let Some((at, why)) = differs else {
                return Ok(page);
            };
            if is_late {
                let mut answer =
                    Answer::new(Ending::NotSent, Some(Why::new(Code::ScreenDiffers, why)));
                // What another app shows has nothing to do with this.
                if page.is_of(&own.app) {
                    answer.screen = Some(page.similar(&own.steps[at]));
                    self.differed = page.complete.then_some(at);
                    self.fix = fix::find(own, &page, steps, at, self.values);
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
        person: Option<&Person>,
        show: bool,
    ) -> Going<Answer> {
        let step = &self.own.steps[at];
        let Step::Tap { thing, .. } = step else {
            return Err(Error::Invalid("this is no tap".into()).into());
        };
        let sees = self.own.steps[first..at].iter();
        let sees: Vec<_> = sees.map(|see| written(see.wants().1)).collect();
        let until = Instant::now() + self.own.patience;
        loop {
            let page = self.fits(first..=at, until).await?;
            let risk = page.risk(step);
            let asks = self.own.asks_at(at) || risk.is_some();
            if asks {
                // Known only now, because it is about what the screen shows.
                let Some(person) = person else {
                    return Err(self.refuse(at, Code::NeedsPerson, NEEDS));
                };
                let risk = risk.filter(|risk| !sees.contains(&written(risk)));
                let texts = sees.iter().map(String::as_str).chain(risk);
                let texts: Vec<_> = texts
                    .map(|text| written(&text.chars().take(MOST_QUOTED).collect::<String>()))
                    .collect();
                let question = asked::tap(at + 1, self.own, &texts, person.language);
                let since = Instant::now();
                let agrees = agrees(person, question).await;
                self.asked += since.elapsed();
                if !agrees {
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
        let until = Instant::now() + self.own.patience;
        loop {
            self.fits(first..=at, until).await?;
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
                keep_words: false,
                multiline: false,
                paste: false,
                capture: picture.capture,
                show,
            };
            let answer = self.ask(&typing).await?;
            if answer.outcome == Ending::Sent {
                return Ok(answer);
            }
            // Somebody else used the iPhone since the picture, and no key went out.
            let is_old = answer.outcome == Ending::NotSent
                && matches!(&answer.reason, Some(why) if why.code == Code::NoCapture.as_str());
            if !is_old || Instant::now() >= until {
                return Err(self.stop(at, answer));
            }
            sleep(PAUSE).await;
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
    person: Option<&Person>,
) -> Result<Answer> {
    go_through(dir, address, own, values, show, person, None).await
}

/// Remembers how one went that the owner saved.
async fn go_through(
    dir: &Path,
    address: &Address,
    own: &Own,
    values: &[String],
    show: bool,
    person: Option<&Person>,
    seen: Option<&mut Vec<walk::Seen>>,
) -> Result<Answer> {
    let blanks = own.blanks();
    if values.len() != blanks.len() || values.iter().any(String::is_empty) {
        return invalid(match blanks.is_empty() {
            true => "this preset takes no values".into(),
            false => format!("this preset needs: {}", blanks.join(", ")),
        });
    }
    let mut running = Running {
        asker: Asker::new(dir, address),
        own,
        direction: None,
        done: 0,
        has_sent: false,
        differed: None,
        fix: None,
        values,
        timing: Vec::new(),
        seen,
        asked: Duration::ZERO,
    };
    let (began, since) = (Began::now(dir, address.clone()), Instant::now());
    let ended = match running.go(values, show, person).await {
        // An error does not say that some steps were done already.
        Err(Ended::Failed(error)) if running.has_sent => {
            running.refuse(own.steps.len(), Code::Refused, &error.to_string())
        }
        Err(ended) => ended,
        Ok(answer) => running.finish(answer),
    };
    match ended {
        Ended::Answered(answer) => {
            if let Some(name) = &own.name {
                let took = since.elapsed().saturating_sub(running.asked);
                // A walk reads more, so its time says nothing about the others.
                let is_task = answer.outcome == Ending::Sent && running.seen.is_none();
                if is_task && let Err(why) = own.note_time(dir, name, &began, took) {
                    complain!("warning: a time of {name} is missing in `ohand stats`: {why}");
                }
                running.note(name, &answer, &began).await;
                if let (Some(fix), Some(person)) = (running.fix, person) {
                    match fix.propose(dir, name, own, person).await {
                        Ok(yes) => complain!("{}", asked::changed(name, yes, person.language)),
                        Err(why) => complain!("warning: cannot change {name}: {why}"),
                    }
                }
            }
            Ok(*answer)
        }
        Ended::Failed(error) => Err(error),
    }
}

impl Running<'_> {
    async fn note(&mut self, name: &str, answer: &Answer, began: &Began) {
        let went = match self.differed {
            Some(at) => Went::Differed(at + 1),
            None if answer.outcome == Ending::Sent => Went::Worked,
            // That is not about the preset, such as a protected app or a lost connection.
            None => Went::Tried,
        };
        let (dir, lines) = (self.asker.dir, &self.own.lines);
        // Somebody may have changed or removed it while it ran.
        let is_saved = || began.in_history(dir) && self.own.is_saved(dir, name);
        let version = match is_saved() && uses::needs_version(dir, name, lines, went) {
            true => self.version().await,
            false => None,
        };
        if let Err(why) = uses::note(dir, name, lines, went, version.as_ref(), is_saved) {
            complain!("warning: cannot remember how {name} went: {why}");
        }
    }

    /// `None` when the iPhone did not answer, or the owner has control by now. It goes on
    /// with its list of apps when nobody waits for it any more.
    async fn version(&mut self) -> Option<Version> {
        let asked = tokio::time::timeout(VERSION_PATIENCE, self.asker.ask(&Request::Apps));
        let mut apps = asked.await.ok()?.ok()?.apps?.into_iter();
        let app = apps.find(|app| app.bundle_id == self.own.app);
        Some(Version(app.and_then(|app| app.version)))
    }

    fn doubt(&self) -> Option<Doubt> {
        let name = self.own.name.as_ref()?;
        uses::doubt(self.asker.dir, name, &self.own.lines)
    }

    async fn go(
        &mut self,
        values: &[String],
        show: bool,
        person: Option<&Person>,
    ) -> Going<Answer> {
        let own = self.own;
        // Before anything is done, and not halfway.
        if let Some(at) = own.key_of_a_code() {
            return Err(self.refuse(at, Code::DigitKey, OF_A_CODE));
        }
        if person.is_none()
            && let Some(at) = (0..own.steps.len()).find(|at| own.asks_at(*at))
        {
            return Err(self.refuse(at, Code::NeedsPerson, NEEDS));
        }
        // It can stop halfway again, so a person has to see that.
        if let Some(doubt) = self.doubt() {
            let Some(person) = person else {
                let why = match doubt {
                    Doubt::Often(times) => why::PRESET_NOT_FITTING.text(&[&times.to_string()]),
                    Doubt::Updated => why::PRESET_APP_UPDATED.text(&[]),
                };
                return Err(self.refuse(own.steps.len(), Code::NeedsPerson, &why));
            };
            complain!("{}", asked::doubted(doubt, person.language));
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
            self.fits(first..=end, Instant::now() + self.own.patience)
                .await?;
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
    fn removing_a_preset_waits_for_its_record() {
        let store = crate::serve::state::temporary();
        let dir = store.dir();
        let own = Own::read(APP, "tap --type button --name New").unwrap();
        own.save(dir, "daily").unwrap();
        uses::note(dir, "daily", &own.lines, Went::Worked, None, || {
            assert!(own.is_saved(dir, "daily"));
            // Try to remove it between the check and the write. The lock must refuse it.
            assert!(delete(dir, "daily").is_err());
            true
        })
        .unwrap();
        assert!(seen(dir, "daily", &own).counts.contains("worked once"));
        delete(dir, "daily").unwrap();
        assert!(seen(dir, "daily", &own).counts.is_empty());
    }

    #[test]
    fn changing_only_the_app_starts_a_new_record() {
        let store = crate::serve::state::temporary();
        let dir = store.dir();
        let step = "tap --type button --name New";
        let old = Own::read(APP, step).unwrap();
        let new = Own::read("com.example.other", step).unwrap();
        old.save(dir, "daily").unwrap();
        uses::note(dir, "daily", &old.lines, Went::Worked, None, || {
            assert!(old.is_saved(dir, "daily"));
            assert!(new.save(dir, "daily").is_err());
            true
        })
        .unwrap();
        old.save(dir, "daily").unwrap();
        assert!(seen(dir, "daily", &old).counts.contains("worked once"));
        new.save(dir, "daily").unwrap();
        assert!(seen(dir, "daily", &new).counts.is_empty());
    }

    #[test]
    fn a_late_time_cannot_replace_the_time_of_new_steps() {
        let store = crate::serve::state::temporary();
        let dir = store.dir();
        let pairing = dir.join("pairing.plist");
        saved::write_private(&pairing, b"not a pairing").unwrap();
        let address = Address::new("100.64.0.0".parse().unwrap(), 1, &pairing).unwrap();
        address.save(dir).unwrap();
        let began = Began::now(dir, address);
        let old = Own::read(APP, "tap --type button --name New").unwrap();
        let new = Own::read(APP, "tap --type button --name Later").unwrap();
        old.save(dir, "daily").unwrap();
        assert!(old.is_saved(dir, "daily"));
        new.save(dir, "daily").unwrap();
        let note = |own: &Own| own.note_time(dir, "daily", &began, Duration::from_secs(1));
        note(&new).unwrap();
        // Even the check of the old steps must wait for the preset lock.
        let lock = uses::lock(dir).unwrap();
        assert!(note(&old).is_err());
        drop(lock);
        note(&old).unwrap();
        let times = || tasks::list(dir, |name| steps_of(dir, name));
        assert_eq!(times()[0].count, 1);
        delete(dir, "daily").unwrap();
        note(&new).unwrap();
        new.save(dir, "daily").unwrap();
        assert!(times().is_empty());
    }

    #[test]
    fn a_step_names_a_thing_and_holds_no_text_and_no_place() {
        let read = |text: &str| Own::read(APP, text).map(|own| own.describe());
        let good = "# A note\nsee --type heading --name Notes\ntap --type button --name New\n\n\
                    type {text} --name Body --keyboard english\ntap --type button --name Send";
        let text = read(good).unwrap();
        assert!(text.contains("value: text"), "{text}");
        assert!(
            text.contains("4. tap button \"Send\"   ! asks a person each time"),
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
    fn the_same_steps_are_known_whatever_the_owner_added() {
        let store = crate::serve::state::temporary();
        let dir = store.dir();
        let text = "see --type text --name=\"Family\"\n\
                    type {message} --name=\"Message\" --type text_field --keyboard english\n\
                    tap --ask --type button --name=\"Send\"";
        Own::read(APP, text).unwrap().save(dir, "mine").unwrap();
        let typed = r#"type {text1} --type text_field --name="Message" --keyboard english"#;
        let has = |app, last: &str| has(dir, app, &[typed.into(), last.into()]);
        let send = r#"tap --type button --name="Send""#;
        assert!(has(APP, send));
        assert!(!has("com.example.other", send));
        assert!(!has(APP, r#"tap --type button --name="Save""#));
        assert!(!has(APP, r#"type {text2} --type button --name="Send""#));
    }

    #[test]
    fn a_key_with_one_digit_is_only_saved_for_calculator() {
        let tap = |name: &str| format!("tap --type button --name '{name}'");
        for digit in ["8", " 8 ", "８"] {
            let why = Own::read(APP, &tap(digit)).err().unwrap().to_string();
            assert!(
                why.contains("step 1") && why.contains("Ask the person"),
                "{why}"
            );
            assert!(Own::read("com.apple.calculator", &tap(digit)).is_ok());
        }
        for name in ["3 items", "12", "1 of 4"] {
            assert!(Own::read(APP, &tap(name)).is_ok(), "{name}");
        }
        // It only looks for it.
        let see = format!("see --type text --name 8\n{}", tap("New"));
        assert!(Own::read(APP, &see).is_ok());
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

    #[test]
    fn what_the_steps_before_say_counts_for_a_name_like_next() {
        let asks = |steps: &str| Own::read(APP, steps).unwrap().asks();
        let see = |text: &str| format!("see --type text --name '{text}'\n");
        let next = "tap --type button --name Next";
        assert!(!asks(&(see("Choose a color") + next)));
        assert!(asks(&(see("Delete this chat?") + &see("Family") + next)));
        assert!(asks(&(see("削除しますか") + next)));
        let old = see("Delete this chat?") + "tap --type button --name Cancel\n" + &see("Chats");
        assert!(!asks(&(old + next)));
        assert!(asks(
            &(see("Choose a color") + "tap --type button --name OK")
        ));
        let cancel = "tap --type button --name Cancel";
        assert!(asks(&(see("Cancel your subscription?") + cancel)));
        assert!(!asks(&(see("Delete this chat?") + cancel)));
        assert!(asks(&(see("Cancelling cannot be undone.") + cancel)));
        let no = "tap --type button --name No";
        assert!(asks(&(see("Keep your subscription?") + no)));
        assert!(!asks(&(see("Delete this chat?") + no)));
    }

    #[test]
    fn a_step_can_be_made_to_ask() {
        let steps = "see --type text --name Notes\ntap --type button --name New # 'x\n\
                     tap --type button --name Enviar\n'tap' --type button --name Guardar";
        let read = || Own::read(APP, steps).unwrap();
        let numbers = |own: &Own| own.quiet().iter().map(|(n, _)| *n).collect::<Vec<_>>();
        assert_eq!(numbers(&read()), [2, 4]);
        let mut own = read();
        own.ask_before(" ").unwrap();
        assert_eq!(numbers(&own), [2, 4]);
        own.ask_before("2").unwrap();
        assert_eq!(numbers(&own), [4]);
        assert!(own.steps[1].always_asks());
        // Not a tap, asks already, not there, no number, and not at the beginning.
        for bad in ["1", "3", "5", "0", "-1", "y", "4"] {
            let mut own = read();
            let why = own.ask_before(bad).unwrap_err().told_in(Language::English);
            assert_eq!(numbers(&own), [2, 4], "{why}");
        }
    }

    #[test]
    fn a_changed_file_writes_nothing_into_the_terminal() {
        let store = crate::serve::state::temporary();
        let dir = store.dir();
        fs::create_dir(dir.join(FOLDER)).unwrap();
        let steps = |step: &str| serde_json::json!({"version": 1, "app": APP, "steps": [step]});
        let mut odd = steps("tap --type button --name New");
        odd["\u{1b}]0;x\u{7}\nsaved"] = 1.into();
        for file in [
            odd,
            steps("tap --\u{1b}[31mx\u{202e}"),
            steps("tap --type \u{1b}[2J\nx --name y"),
            serde_json::json!({"version": "\u{1b}[2J"}),
        ] {
            fs::write(dir.join(FOLDER).join("note.json"), file.to_string()).unwrap();
            let why = Own::load(dir, "note").err().unwrap().to_string();
            assert!(why.contains("damaged"), "{why:?}");
            assert_eq!(why, shown(&why), "{why:?}");
        }
    }

    #[test]
    fn a_first_step_that_was_done_in_part_is_not_called_unsent() {
        for sent in [false, true] {
            assert_eq!(overall(Ending::Partial, sent), Ending::Partial);
            assert_eq!(overall(Ending::Unknown, sent), Ending::Unknown);
        }
        assert_eq!(overall(Ending::Sent, false), Ending::NotSent);
        assert_eq!(overall(Ending::NotSent, true), Ending::Partial);
    }
}
