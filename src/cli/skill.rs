//! Drafts of presets, made from the [`steps`](super::steps) of a task that was just done.
//!
//! A draft is no preset: `ohand do` never looks into its folder. Only the owner makes it one,
//! at a terminal, and then [`own::run`] treats it like every other preset.

use std::path::{Path, PathBuf};

use super::{
    alias::check_name,
    own::{self, Own, Person, Step},
    preset,
    setup::words::{Language, Line, Words},
    steps::{Draft, Kept, MOST, blank, quoted},
    terminal::letter,
};
use crate::{
    elements::{Kind, written},
    phone::{Error, Result},
};

/// The drafts are saved like presets, in a folder of their own.
const FOLDER: &str = "drafts";

fn folder(dir: &Path) -> PathBuf {
    dir.join(FOLDER)
}

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(why.into()))
}

/// Whether a new draft may have this name.
pub fn check_new(dir: &Path, name: &str) -> Result<()> {
    check_name(name)?;
    if preset::is_built_in(name) || own::exists(dir, name) || own::exists(&folder(dir), name) {
        return invalid(format!(
            "there is a preset or a draft called {name} already, so choose another name"
        ));
    }
    Ok(())
}

pub fn save(dir: &Path, name: &str, draft: &Draft) -> Result<()> {
    check_new(dir, name)?;
    Own::read(&draft.app, &draft.lines.join("\n"))?.save(&folder(dir), name)
}

/// The drafts, and then the presets that the owner accepted or made.
pub fn list(dir: &Path) -> Vec<(String, String)> {
    let drafts = own::list(&folder(dir)).into_iter();
    let drafts = drafts.map(|(name, about)| (name, format!("draft, not accepted: {about}")));
    drafts.chain(own::list(dir)).collect()
}

pub fn show(dir: &Path, name: &str) -> Result<String> {
    check_name(name)?;
    if !own::exists(&folder(dir), name) {
        return Ok(Own::load(dir, name)?.describe());
    }
    let draft = Own::load(&folder(dir), name)?;
    let mut text = format!("draft, not accepted\n{}", draft.describe());
    if (0..MOST).any(|at| has(draft.lines(), at)) {
        text += "\nNames in {} were left out, because they may be private. The owner sees or \
                 writes them when accepting the draft.";
    }
    Ok(text)
}

fn has(lines: &[String], at: usize) -> bool {
    let blank = quoted(&blank(at));
    lines.iter().any(|line| line.contains(&blank))
}

/// Asks the owner one thing at a time.
struct Asking<'a> {
    person: &'a Person,
    language: Language,
    /// What was said since the last question.
    said: String,
}

impl Asking<'_> {
    fn say(&mut self, line: Line, detail: &str) {
        let words = Words::with(line, detail);
        self.said += &words.told_in(self.language, "ohand");
        self.said.push('\n');
    }

    /// `None` when they left.
    async fn ask(&mut self, line: Line, detail: &str) -> Option<String> {
        self.say(line, detail);
        let said = std::mem::take(&mut self.said);
        let answer = (self.person)(said).await?;
        Some(answer.trim().to_owned())
    }

    async fn agrees(&mut self, line: Line, detail: &str) -> Option<bool> {
        let answer = letter(&self.ask(line, detail).await?);
        Some(matches!(answer.as_str(), "y" | "yes"))
    }
}

/// Makes a draft a preset, if the owner says so. `kept` has the names that were left out,
/// while the process that made the draft still knows them.
pub async fn accept(
    dir: &Path,
    name: &str,
    kept: Option<Kept>,
    person: Option<&Person>,
    language: Language,
) -> Result<bool> {
    let person = own::by_owner(person)?;
    check_name(name)?;
    if !own::exists(&folder(dir), name) {
        return invalid("there is no such draft; `ohand skill list` shows all");
    }
    if preset::is_built_in(name) || own::exists(dir, name) {
        return invalid(format!("there is a preset called {name} already"));
    }
    let mut asking = Asking {
        person,
        language,
        said: String::new(),
    };
    // From here on, only what the owner heard counts, whatever becomes of the file.
    let mut own = Own::load(&folder(dir), name)?;
    let names = kept.filter(|kept| kept.draft.app == own.app() && kept.draft.lines == own.lines());
    let names = names.map(|kept| kept.names).unwrap_or_default();
    asking.say(Line::DraftOpens, own.app());
    for at in 0..own.steps().len() {
        let blank = (0..MOST).find(|blank| has(&own.lines()[at..=at], *blank));
        if let Some(number) = blank {
            let known = names.get(number);
            let answer = match known {
                Some(name) => {
                    let shown = format!("\"{}\"", written(name));
                    asking.ask(Line::DraftNameKnown, &shown).await
                }
                None => {
                    let step = (at + 1).to_string();
                    asking.ask(Line::DraftNameMissing, &step).await
                }
            };
            let Some(answer) = answer else {
                return Ok(false);
            };
            let name = match (answer.is_empty(), known) {
                (true, Some(name)) => name.clone(),
                (true, None) => return Ok(false),
                (false, _) => answer,
            };
            let left_out = quoted(&self::blank(number));
            let lines = own.lines().iter();
            let lines: Vec<_> = lines
                .map(|line| line.replace(&left_out, &quoted(&name)))
                .collect();
            own = Own::read(own.app(), &lines.join("\n"))?;
        }
        let step = &own.steps()[at];
        let shown = format!("\"{}\"", written(step.wants().1));
        match step {
            Step::See { .. } => asking.say(Line::DraftSees, &shown),
            Step::Type { .. } => asking.say(Line::DraftTypes, &shown),
            Step::Tap { .. } if own.asks_at(at) => asking.say(Line::DraftAsks, &shown),
            // That only brings the keyboard.
            Step::Tap { .. } if matches!(step.wants().0, Kind::TextField | Kind::SearchField) => {
                asking.say(Line::DraftPicksField, &shown);
            }
            Step::Tap { .. } => match asking.agrees(Line::DraftTaps, &shown).await {
                None => return Ok(false),
                Some(true) => own.ask_before(&(at + 1).to_string())?,
                Some(false) => {}
            },
        }
    }
    if asking.agrees(Line::DraftSave, name).await != Some(true) {
        return Ok(false);
    }
    own.save(dir, name)?;
    own::delete(&folder(dir), name)?;
    Ok(true)
}

/// A draft does nothing, so nobody is asked about it. For a preset, the owner is.
pub async fn remove(dir: &Path, name: &str, person: Option<&Person>) -> Result<bool> {
    check_name(name)?;
    if own::exists(&folder(dir), name) {
        return own::delete(&folder(dir), name).map(|()| true);
    }
    own::remove(dir, name, person).await
}
