//! Short facts about an app that the owner wrote down, such as "search is behind the icon
//! at the top right". `ohand serve` gives them to agents that use the app.
//!
//! Nothing is noted by itself, and nothing here comes from the screen.

use std::{collections::BTreeMap, fs, io, path::Path};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::{
    own::{Person, agrees, by_owner, remove_note, save_note},
    room::{self, Listed, Room},
    saved,
    uses::{self, Went},
};
use crate::{
    check::is_hidden,
    elements::written,
    phone::{Error, Result},
    serve::state::is_bundle_id,
};

const FILE: &str = "app-notes.json";
/// In characters.
const LONGEST: usize = 200;
const ROOM: Room = Room {
    what: "note",
    most_for_app: 5,
    most: 50,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    app: String,
    text: String,
    /// In seconds since 1970.
    saved: u64,
}

/// By a short name that `ohand` chose. It says nothing, also not how many there are.
type Notes = BTreeMap<String, Note>;

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(why.into()))
}

fn now() -> u64 {
    let now = OffsetDateTime::now_utc().unix_timestamp();
    now.try_into().unwrap_or_default()
}

/// Whether it is one short line that shows all that is in it.
fn check_text(text: &str) -> Result<()> {
    if text.trim().is_empty() || text.trim() != text {
        return invalid("a note has some text, without spaces around it");
    }
    if text.chars().any(is_hidden) {
        return invalid(
            "a note is one line, without characters that nobody can see. Some emoji have such \
             characters too",
        );
    }
    let long = text.chars().count();
    if long > LONGEST {
        return invalid(format!(
            "a note is one short fact, with at most {LONGEST} characters. This has {long}"
        ));
    }
    Ok(())
}

fn load(dir: &Path) -> Result<Notes> {
    match fs::read(dir.join(FILE)) {
        // What serde says would quote the file.
        Ok(data) => serde_json::from_slice(&data).map_err(|_| {
            Error::Invalid(format!(
                "{FILE} is damaged, so agents get no notes. Delete it to start over"
            ))
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Notes::new()),
        Err(e) => invalid(format!("cannot read {FILE}: {e}")),
    }
}

fn change<T>(dir: &Path, change: impl FnOnce(&mut Notes) -> Result<T>) -> Result<T> {
    let _lock = saved::lock(dir, FILE)?;
    let mut notes = load(dir)?;
    let changed = change(&mut notes)?;
    saved::replace(&dir.join(FILE), &notes)?;
    Ok(changed)
}

/// Its uses are beside the ones of the presets. No preset has a dot in its name.
fn used_as(id: &str) -> String {
    format!("note.{id}")
}

impl Note {
    fn unused(&self, dir: &Path, id: &str) -> Option<u64> {
        let text = std::slice::from_ref(&self.text);
        uses::unused(dir, &used_as(id), text, Some(self.saved))
    }

    fn is_away(&self, dir: &Path, id: &str) -> bool {
        room::is_away(self.unused(dir, id))
    }

    /// Someone may have changed the file.
    fn is_sound(&self) -> bool {
        is_bundle_id(&self.app) && check_text(&self.text).is_ok()
    }

    /// Everything in it can be seen.
    fn shown(&self) -> String {
        let damaged = match self.is_sound() {
            true => "",
            false => "  ! agents do not get it, because it is damaged",
        };
        format!(
            "{}  \"{}\"{damaged}",
            written(&self.app),
            written(&self.text)
        )
    }
}

/// The name and what it says. `away`: only the ones that were put away.
pub fn list(dir: &Path, away: bool) -> Result<Vec<(String, String)>> {
    let notes = load(dir)?.into_iter();
    let wanted = notes.filter(|(id, note)| note.is_away(dir, id) == away);
    Ok(wanted
        .map(|(id, note)| (written(&id), note.shown()))
        .collect())
}

/// Says that there is more than the list shows.
pub fn hint(dir: &Path) -> Result<Option<String>> {
    Ok(room::hint("note", list(dir, true)?.len()))
}

fn find<'a>(notes: &'a mut Notes, id: &str) -> Result<&'a mut Note> {
    let note = notes.get_mut(id);
    note.ok_or_else(|| Error::Invalid("there is no such note; `ohand note list` shows all".into()))
}

pub fn show(dir: &Path, id: &str) -> Result<String> {
    let mut notes = load(dir)?;
    let note = find(&mut notes, id)?;
    let away = match note.is_away(dir, id) {
        true => format!(
            "\nIt was put away, so agents do not get it. `ohand note restore {id}` brings it back."
        ),
        false => String::new(),
    };
    Ok(note.shown() + &away)
}

fn check_room(dir: &Path, notes: &Notes, app: &str) -> Result<()> {
    let others = notes.iter().map(|(id, note)| Listed {
        name: id.clone(),
        app: Some(note.app.clone()),
        unused: note.unused(dir, id),
    });
    let others = others.filter(|other| !room::is_away(other.unused));
    ROOM.check(dir, app, others.collect())
}

fn new_id(notes: &Notes) -> String {
    loop {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let id = format!("n{}", &id[..4]);
        if !notes.contains_key(&id) {
            return id;
        }
    }
}

/// Only the owner does this, at a terminal. Gives back its name.
pub async fn add(
    dir: &Path,
    app: &str,
    text: &str,
    person: Option<&Person>,
) -> Result<Option<String>> {
    let person = by_owner(person)?;
    if !is_bundle_id(app) {
        return invalid("give the app as a bundle ID from `ohand apps`, or with a short name");
    }
    let note = Note {
        app: app.into(),
        text: text.into(),
        saved: now(),
    };
    check_text(text)?;
    check_room(dir, &load(dir)?, app)?;
    let question = save_note(&note.shown(), person.language());
    if !agrees(person, question).await {
        return Ok(None);
    }
    change(dir, |notes| {
        check_room(dir, notes, app)?;
        let id = new_id(notes);
        notes.insert(id.clone(), note);
        Ok(Some(id))
    })
}

/// Only the owner does this, at a terminal.
pub async fn remove(dir: &Path, id: &str, person: Option<&Person>) -> Result<bool> {
    let shown = find(&mut load(dir)?, id)?.shown();
    let person = by_owner(person)?;
    if !agrees(person, remove_note(&shown, person.language())).await {
        return Ok(false);
    }
    change(dir, |notes| Ok(notes.remove(id)))?;
    uses::forget(dir, &used_as(id));
    Ok(true)
}

/// Puts it back into the list.
pub fn restore(dir: &Path, id: &str) -> Result<()> {
    change(dir, |notes| {
        let note = find(notes, id)?.clone();
        if !note.is_away(dir, id) {
            return invalid(format!("{id} was not put away"));
        }
        check_room(dir, notes, &note.app)?;
        find(notes, id)?.saved = now();
        Ok(())
    })
}

/// What an agent gets that uses this app: the names and the texts. Not more than the owner
/// could save, whatever is in the file.
pub fn for_agent(dir: &Path, app: &str) -> Vec<(String, String)> {
    let notes = load(dir).unwrap_or_default().into_iter();
    let wanted = notes.filter(|(id, note)| {
        note.app.eq_ignore_ascii_case(app) && note.is_sound() && !note.is_away(dir, id)
    });
    let wanted = wanted.map(|(id, note)| (id, note.text));
    wanted.take(ROOM.most_for_app).collect()
}

/// They were of use, because an agent used their app.
pub fn note_use(dir: &Path, notes: &[(String, String)]) {
    for (id, text) in notes {
        if let Err(why) = uses::note(dir, &used_as(id), std::slice::from_ref(text), Went::Worked) {
            complain!("warning: cannot remember that a note was used: {why}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cli::{history, setup::words::Language},
        serve::state::temporary,
    };

    const APP: &str = "com.example.notes";
    const DAY: u64 = 24 * 60 * 60;

    fn says(answer: &'static str) -> Box<Person> {
        Box::new(Person::new(Language::English, move |_| {
            Box::pin(async move { Some(answer.to_owned()) })
        }))
    }

    async fn added(dir: &Path, app: &str, text: &str) -> Result<Option<String>> {
        add(dir, app, text, Some(&*says("y"))).await
    }

    fn older(dir: &Path, id: &str, days: u64) {
        change(dir, |notes| {
            find(notes, id)?.saved = now() - days * DAY;
            Ok(())
        })
        .unwrap();
    }

    #[tokio::test]
    async fn only_the_owner_adds_and_removes_one() {
        let store = temporary();
        let dir = store.dir();
        assert!(add(dir, APP, "a", None).await.is_err());
        assert_eq!(add(dir, APP, "a", Some(&*says(""))).await.unwrap(), None);
        assert!(list(dir, false).unwrap().is_empty());
        let id = added(dir, APP, "Search is \"on top\"").await.unwrap();
        let id = id.unwrap();
        let line = "com.example.notes  \"Search is \\\"on top\\\"\"";
        assert_eq!(list(dir, false).unwrap(), [(id.clone(), line.into())]);
        assert_eq!(show(dir, &id).unwrap(), line);
        assert!(remove(dir, &id, None).await.is_err());
        assert!(!remove(dir, &id, Some(&*says("n"))).await.unwrap());
        assert!(remove(dir, &id, Some(&*says("y"))).await.unwrap());
        assert!(show(dir, &id).is_err());
    }

    #[test]
    fn the_owner_sees_the_note_before_deciding_in_both_languages() {
        for (language, says) in [(Language::English, "[y/N]"), (Language::Korean, "Return만")] {
            for ask in [save_note, remove_note] {
                let question = ask("com.example.notes  \"a\"", language);
                assert!(
                    question.contains("com.example.notes  \"a\"\n"),
                    "{question}"
                );
                assert!(question.contains(says), "{question}");
            }
        }
    }

    #[tokio::test]
    async fn a_note_is_one_short_line_that_shows_everything() {
        let store = temporary();
        let dir = store.dir();
        let long = "가".repeat(LONGEST);
        assert!(added(dir, APP, &long).await.is_ok());
        for bad in [
            "",
            " a",
            "a\nb",
            "a\u{202e}b",
            "a\u{200b}",
            "\u{1b}[2J",
            &(long + "가"),
        ] {
            assert!(added(dir, APP, bad).await.is_err(), "{bad:?}");
        }
        assert!(added(dir, "Notes", "a").await.is_err());

        // A changed file shows what is hidden in it, and agents do not get that.
        let planted = "a\u{202e}b\n- c";
        change(dir, |notes| {
            let note = notes.values_mut().next().unwrap();
            note.text = planted.into();
            Ok(())
        })
        .unwrap();
        let listed = list(dir, false).unwrap().remove(0).1;
        assert!(
            listed.contains("\\u202e") && listed.contains("\\n"),
            "{listed}"
        );
        assert!(listed.contains("damaged") && !listed.contains('\n'));
        assert!(for_agent(dir, APP).is_empty());
    }

    #[tokio::test]
    async fn there_are_few_and_old_ones_are_put_away() {
        let store = temporary();
        let dir = store.dir();
        let mut ids = Vec::new();
        for i in 0..ROOM.most_for_app {
            let id = added(dir, APP, &format!("fact {i}")).await.unwrap();
            ids.push(id.unwrap());
        }
        let full = added(dir, APP, "more").await.unwrap_err().to_string();
        assert!(full.contains("5 notes for com.example.notes"), "{full}");
        assert!(full.contains("`ohand note remove NAME`"), "{full}");
        assert!(added(dir, "com.example.other", "a").await.is_ok());

        older(dir, &ids[0], 91);
        assert_eq!(list(dir, true).unwrap()[0].0, ids[0]);
        assert_eq!(for_agent(dir, APP).len(), 4);
        assert!(
            hint(dir)
                .unwrap()
                .unwrap()
                .contains("ohand note list --away")
        );
        assert!(show(dir, &ids[0]).unwrap().contains("ohand note restore"));
        assert!(restore(dir, &ids[1]).is_err());
        restore(dir, &ids[0]).unwrap();
        assert_eq!(for_agent(dir, APP).len(), 5);

        // One that agents get stays, also after the history was cleared.
        older(dir, &ids[1], 91);
        let text = ("fact 1".to_owned(), ids[1].clone());
        note_use(dir, &[(text.1, text.0)]);
        assert!(list(dir, true).unwrap().is_empty());
        history::clear(dir).unwrap();
        assert!(list(dir, true).unwrap().is_empty());
    }
}
