//! Drafts of presets, made from the [`steps`](super::steps) of a task that was just done.
//!
//! A draft is no preset: `ohand do` never looks into its folder. Only the owner makes it one,
//! at a terminal, and then [`own::run`] treats it like every other preset.

use std::{
    fs,
    path::{Path, PathBuf},
};

use tokio::process::Command;

use super::{
    alias::check_name,
    own::{self, By, Own, Person, Step},
    preset, revealed, saved,
    setup::words::{Line, Words},
    steps::{Draft, Kept, MOST, blank, quoted},
    terminal::letter,
    why,
};
use crate::{
    check::is_hidden,
    elements::{Kind, written},
    phone::{Error, Result},
};

/// The drafts are saved like presets, in a folder of their own.
const FOLDER: &str = "drafts";
/// Of each agent, until the owner accepts or removes them.
pub(super) const MOST_OF_AGENT: usize = 8;

pub(super) fn folder(dir: &Path) -> PathBuf {
    dir.join(FOLDER)
}

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(why.into()))
}

/// Whether a new draft may have this name.
pub fn check_new(dir: &Path, name: &str) -> Result<()> {
    check_name(name)?;
    if preset::is_built_in(name) || own::exists(dir, name) || own::exists(&folder(dir), name) {
        return taken(name);
    }
    Ok(())
}

fn taken<T>(name: &str) -> Result<T> {
    invalid(format!(
        "there is a preset or a draft called {name} already, so choose another name"
    ))
}

pub fn save(dir: &Path, name: &str, draft: &Draft) -> Result<()> {
    check_new(dir, name)?;
    Own::read(&draft.app, &draft.lines.join("\n"))?.save(&folder(dir), name)
}

/// The same for what an agent did. Returns what it may see of it.
pub fn save_by(dir: &Path, name: &str, draft: &Draft, by: By) -> Result<String> {
    check_new_by(dir, name, &by.connection)?;
    let own = Own::read(&draft.app, &draft.lines.join("\n"))?;
    let text = described(&own);
    own.made_by(Some(by)).save(&folder(dir), name)?;
    Ok(text)
}

/// Whether this agent may make one more draft.
pub fn check_new_by(dir: &Path, name: &str, connection: &str) -> Result<()> {
    // It must not learn the names that the owner did not show it.
    let is_known = |own: Own| revealed::is_revealed(dir, name, &own);
    if own::exists(dir, name) && !Own::load(dir, name).is_ok_and(is_known) {
        check_name(name)?;
        if own::exists(&folder(dir), name) {
            return taken(name);
        }
    } else {
        check_new(dir, name)?;
    }
    let drafts = folder(dir);
    let is_from_it = |(name, _): &(String, String)| {
        let own = Own::load(&drafts, name).ok();
        own.is_some_and(|own| own.by().is_some_and(|by| by.connection == connection))
    };
    if own::list(&drafts).iter().filter(|d| is_from_it(d)).count() >= MOST_OF_AGENT {
        return invalid(format!(
            "{MOST_OF_AGENT} of your drafts wait for the user already. Ask them to accept or remove \
             some with `ohand skill` on their computer"
        ));
    }
    Ok(())
}

/// Never without a word on who says so, and nothing in it can change a terminal.
pub(super) fn maker(by: &By) -> String {
    const MOST: usize = 60;
    let seen = by.agent.chars().filter(|c| !is_hidden(*c));
    let name: String = seen.take(MOST).collect();
    format!("\"{}\"", written(&name))
}

/// The drafts, and then the presets that the owner accepted or made.
pub fn list(dir: &Path) -> Vec<(String, String)> {
    let folder = folder(dir);
    let drafts = own::list(&folder).into_iter();
    let drafts = drafts.map(|(name, about)| {
        let own = Own::load(&folder, &name).ok();
        let by_agent = own.as_ref().and_then(|own| Some((own, own.by()?)));
        let about = match by_agent {
            Some((own, by)) => format!(
                "made and named by an agent that calls itself {}, {}",
                maker(by),
                own.steps_in_app()
            ),
            None => about,
        };
        (name, format!("draft, not accepted: {about}"))
    });
    drafts.chain(own::list_with_uses(dir)).collect()
}

pub fn show(dir: &Path, name: &str) -> Result<String> {
    check_name(name)?;
    if !own::exists(&folder(dir), name) {
        return own::show(dir, name);
    }
    let draft = Own::load(&folder(dir), name)?;
    let by = draft.by().map_or(String::new(), |by| {
        let maker = maker(by);
        format!("made by an agent that calls itself {maker} and chose the name of the draft\n")
    });
    Ok(format!("draft, not accepted\n{by}{}", described(&draft)))
}

fn described(draft: &Own) -> String {
    let mut text = draft.describe();
    if (0..MOST).any(|at| has(draft.lines(), at)) {
        text += "\nNames in {} were left out, because they may be private. The owner sees or \
                 writes them when accepting the draft.";
    }
    text
}

fn has(lines: &[String], at: usize) -> bool {
    let blank = quoted(&blank(at));
    lines.iter().any(|line| line.contains(&blank))
}

/// Asks the owner one thing at a time.
struct Asking<'a> {
    person: &'a Person,
    /// What was said since the last question.
    said: String,
}

impl Asking<'_> {
    fn say(&mut self, line: Line, detail: &str) {
        let words = Words::with(line, detail);
        self.said += &words.told_in(self.person.language(), "ohand");
        self.said.push('\n');
    }

    /// `None` when they left.
    async fn ask(&mut self, line: Line, detail: &str) -> Option<String> {
        self.say(line, detail);
        let said = std::mem::take(&mut self.said);
        let answer = self.person.ask(said).await?;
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
) -> Result<bool> {
    let person = own::by_owner(person)?;
    check_name(name)?;
    if !own::exists(&folder(dir), name) {
        return invalid("there is no such draft; `ohand skill list` shows all");
    }
    if preset::is_built_in(name) || own::exists(dir, name) {
        return invalid(format!(
            "there is a preset called {name} already. `ohand preset remove {name}` removes it, and \
             `ohand skill remove {name}` the draft"
        ));
    }
    // From here on, only what the owner heard counts, whatever becomes of the file.
    let mut own = Own::load(&folder(dir), name)?;
    own.check_keys()?;
    own::check_room(dir, name, &own)?;
    let mut asking = Asking {
        person,
        said: String::new(),
    };
    let names = kept.filter(|kept| kept.draft.app == own.app() && kept.draft.lines == own.lines());
    let names = names.map(|kept| kept.names).unwrap_or_default();
    if let Some(by) = own.by() {
        asking.say(Line::DraftByAgent, &maker(by));
    }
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
                Some(true) => own
                    .ask_before(&(at + 1).to_string())
                    .map_err(|why| Error::Invalid(why.told_in(person.language())))?,
                Some(false) => {}
            },
        }
    }
    if asking.agrees(Line::DraftSave, name).await != Some(true) {
        return Ok(false);
    }
    own.made_by(None).save(dir, name)?;
    own::delete(&folder(dir), name)?;
    Ok(true)
}

/// The program that the owner writes with, as other commands find it too.
pub fn editor() -> String {
    let named = ["VISUAL", "EDITOR"].into_iter();
    let mut named = named.filter_map(|name| std::env::var(name).ok());
    let usual = if cfg!(windows) { "notepad" } else { "vi" };
    named
        .find(|editor| !editor.trim().is_empty())
        .unwrap_or_else(|| usual.into())
}

/// Lets the owner change the steps of a preset in their `editor`, and then asks the same as
/// for a new one. `false` when nothing was changed.
pub async fn edit(dir: &Path, name: &str, editor: &str, person: Option<&Person>) -> Result<bool> {
    let person = own::by_owner(person)?;
    check_name(name)?;
    if !own::exists(dir, name) && own::exists(&folder(dir), name) {
        return invalid(format!(
            "{name} is a draft. Accept it first with `ohand skill accept {name}`"
        ));
    }
    let own = Own::load(dir, name)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let file = dir.join(format!("edit-{name}-{}.txt", &id[..8]));
    let text = format!(
        "# The steps of {name}, one on each line. Save this file and close the editor.\n\
         # Nothing changes before you agree in the terminal.\n{}\n",
        own.lines().join("\n")
    );
    saved::write_new(&file, text.as_bytes())
        .map_err(|e| Error::Invalid(format!("cannot write a file to edit: {e}")))?;
    if let Err(why) = write_in(editor, &file).await {
        let _ = fs::remove_file(&file);
        return Err(why);
    }
    // What cannot be read is not lost either.
    let text = fs::read_to_string(&file).map_err(|e| {
        why::EDITED_UNREADABLE.error(&[&file.display().to_string(), &e.to_string()])
    })?;
    let new = match Own::read(own.app(), &text) {
        Ok(new) => new,
        // What they wrote is not lost.
        Err(why) => {
            return invalid(format!(
                "nothing was changed. {why}. What you wrote is in {file}. Correct it there, and \
                 run: ohand preset save {name} \"{file}\" --app {app}",
                file = file.display(),
                app = own.app()
            ));
        }
    };
    let _ = fs::remove_file(&file);
    if new.lines() == own.lines() {
        return Ok(false);
    }
    own::save(dir, name, new, Some(person)).await
}

/// Until the editor is closed.
async fn write_in(editor: &str, file: &Path) -> Result<()> {
    let failed = |why: String| {
        Error::Invalid(format!(
            "nothing was changed, because {editor} {why}. EDITOR names another program"
        ))
    };
    // A path with spaces, or a program with options such as "code --wait".
    let mut words = editor.split_whitespace();
    let mut command = match Path::new(editor).is_file() {
        true => Command::new(editor),
        false => {
            let mut command = Command::new(words.next().unwrap_or_default());
            command.args(words);
            command
        }
    };
    let ended = command.arg(file).status().await;
    let ended = ended.map_err(|e| failed(format!("does not start: {e}")))?;
    if !ended.success() {
        return Err(failed("ended with an error".into()));
    }
    if !file.exists() {
        return Err(failed("left no text".into()));
    }
    Ok(())
}

/// A draft does nothing, so nobody is asked about it. For a preset, the owner is.
pub async fn remove(dir: &Path, name: &str, person: Option<&Person>) -> Result<bool> {
    check_name(name)?;
    if own::exists(&folder(dir), name) {
        return own::delete(&folder(dir), name).map(|()| true);
    }
    own::remove(dir, name, person).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cli::setup::words::Language, serve::state::temporary};

    /// The lines of a preset are one text on the way, so a name must not begin a new one.
    #[tokio::test]
    async fn a_name_from_the_screen_cannot_add_a_step() {
        let store = temporary();
        let dir = store.dir();
        let line = format!("tap --type button {}", quoted(&blank(0)));
        let draft = Draft {
            app: "com.example.notes".into(),
            lines: vec![line],
        };
        let person = Person::new(Language::English, |question| {
            let says = if question.contains("Save") { "y" } else { "" };
            Box::pin(async move { Some(says.to_owned()) })
        });
        for planted in [
            "Go\ntap --type button --name=\"Other",
            "Go\"\ntap --type button --name=\"Other",
            "Go\\\"\r\ntap --type button --name=\"Other",
            "Go\\",
            "Go\" # \"",
            "{name1}",
        ] {
            save(dir, "note", &draft).unwrap();
            let kept = Kept {
                draft: draft.clone(),
                names: vec![planted.to_owned()],
            };
            let accepted = accept(dir, "note", Some(kept), Some(&person)).await;
            // A line break ends the line inside the quotes, so the whole draft is refused.
            if planted.contains('\n') {
                assert!(
                    accepted.is_err() && !own::exists(dir, "note"),
                    "{planted:?}"
                );
                own::delete(&folder(dir), "note").unwrap();
                continue;
            }
            assert!(accepted.unwrap(), "{planted:?}");
            let own = Own::load(dir, "note").unwrap();
            assert_eq!(own.steps().len(), 1, "{planted:?}");
            assert_eq!(own.steps()[0].wants(), (Kind::Button, planted));
            own::delete(dir, "note").unwrap();
        }
    }
}
