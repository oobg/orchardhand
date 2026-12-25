//! Short facts about an app that the owner wrote down, such as "search is behind the icon
//! at the top right". `ohand serve` gives them to agents that use the app.
//!
//! Nothing is noted by itself. An agent can propose one, and no agent gets that before the
//! owner has read and accepted it.

use std::{collections::BTreeMap, fs, io, path::Path};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::{
    own::{By, Person, agrees, by_owner},
    room::{self, Listed, Room},
    saved,
    skill::{MOST_OF_AGENT, folder, maker},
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
    /// Only in a draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    by: Option<By>,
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

/// What an agent may not propose, as far as that can be told. The owner reads the rest.
fn check_private(text: &str) -> Result<()> {
    const CODE: usize = 4;
    let mut digits = 0;
    let has_code = text.chars().any(|c| {
        match c {
            c if c.is_numeric() => digits += 1,
            ' ' | '-' => {}
            _ => digits = 0,
        }
        digits >= CODE
    });
    let small = text.to_lowercase();
    if has_code || ["@", "://", "www."].iter().any(|sign| small.contains(sign)) {
        return invalid(
            "a note has no address and no long number. Write only how the app works, and nothing \
             about the user",
        );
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

    /// The same with who made it, which is what that agent says.
    fn drafted(&self) -> String {
        let by = self.by.as_ref().map_or("nobody".into(), maker);
        format!("by an agent that calls itself {by}\n  {}", self.shown())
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

/// What waits for the owner. No agent may hear of it.
pub fn list_drafts(dir: &Path) -> Result<Vec<(String, String)>> {
    let notes = load(&folder(dir))?.into_iter();
    let about = |note: &Note| format!("draft, not accepted: {}", note.drafted());
    Ok(notes
        .map(|(id, note)| (written(&id), about(&note)))
        .collect())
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
    if let Some(draft) = load(&folder(dir))?.get(id) {
        return Ok(format!("draft, not accepted: {}", draft.drafted()));
    }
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

/// That neither a note nor a draft has.
fn new_id(notes: &Notes, others: &Notes) -> String {
    loop {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let id = format!("n{}", &id[..4]);
        if !notes.contains_key(&id) && !others.contains_key(&id) {
            return id;
        }
    }
}

const WHO_GETS_IT: &str = "Every agent that you let see the screen gets this note when it \
                           uses the app, and so does the service behind it.";

/// Whether this agent may propose this.
pub fn check_new_by(dir: &Path, text: &str, connection: &str) -> Result<()> {
    check_text(text)?;
    check_private(text)?;
    let drafts = load(&folder(dir))?;
    let is_from_it = |note: &&Note| {
        note.by
            .as_ref()
            .is_some_and(|by| by.connection == connection)
    };
    // Only its own ones, so that it hears of no others.
    if drafts.values().filter(is_from_it).count() >= MOST_OF_AGENT {
        return invalid(format!(
            "{MOST_OF_AGENT} of your notes wait for the user already. Ask them to accept or \
             remove some with `ohand note` on their computer"
        ));
    }
    Ok(())
}

/// Keeps what an agent proposes as a draft, and gives back its name.
pub fn propose(dir: &Path, app: &str, text: &str, by: By) -> Result<String> {
    check_new_by(dir, text, &by.connection)?;
    let note = Note {
        app: app.into(),
        text: text.into(),
        saved: now(),
        by: Some(by),
    };
    let notes = load(dir)?;
    change(&folder(dir), |drafts| {
        let id = new_id(drafts, &notes);
        drafts.insert(id.clone(), note);
        Ok(id)
    })
}

/// Makes a draft a note, if the owner says so.
pub async fn accept(dir: &Path, id: &str, person: Option<&Person>) -> Result<bool> {
    let person = by_owner(person)?;
    let Some(draft) = load(&folder(dir))?.remove(id) else {
        return invalid("there is no such draft; `ohand note list` shows all");
    };
    if !draft.is_sound() {
        return invalid(format!(
            "this draft is damaged. `ohand note remove {id}` removes it"
        ));
    }
    check_room(dir, &load(dir)?, &draft.app)?;
    let question = format!(
        "{}\nohand cannot tell whether that is true, or whether it has a name or something else \
         that is private.\n{WHO_GETS_IT}\nSave it? [y/N] ",
        draft.drafted()
    );
    if !agrees(person, question).await {
        return Ok(false);
    }
    // Only what the owner read, whatever became of the file.
    let note = Note {
        saved: now(),
        by: None,
        ..draft
    };
    change(dir, |notes| {
        check_room(dir, notes, &note.app)?;
        notes.insert(id.into(), note);
        Ok(())
    })?;
    change(&folder(dir), |drafts| Ok(drafts.remove(id)))?;
    Ok(true)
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
        by: None,
    };
    check_text(text)?;
    check_room(dir, &load(dir)?, app)?;
    let question = format!("{}\n{WHO_GETS_IT}\nSave it? [y/N] ", note.shown());
    if !agrees(person, question).await {
        return Ok(None);
    }
    change(dir, |notes| {
        check_room(dir, notes, app)?;
        let id = new_id(notes, &load(&folder(dir))?);
        notes.insert(id.clone(), note);
        Ok(Some(id))
    })
}

/// Only the owner does this, at a terminal. A draft goes at once.
pub async fn remove(dir: &Path, id: &str, person: Option<&Person>) -> Result<bool> {
    if load(&folder(dir))?.contains_key(id) {
        // Nobody uses it.
        change(&folder(dir), |drafts| Ok(drafts.remove(id)))?;
        return Ok(true);
    }
    let shown = find(&mut load(dir)?, id)?.shown();
    let person = by_owner(person)?;
    if !agrees(person, format!("{shown}\nRemove this note? [y/N] ")).await {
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
    use crate::{cli::history, serve::state::temporary};

    const APP: &str = "com.example.notes";
    const DAY: u64 = 24 * 60 * 60;

    fn says(answer: &'static str) -> Box<Person> {
        Box::new(move |_| Box::pin(async move { Some(answer.to_owned()) }))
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

    #[tokio::test]
    async fn nobody_gets_a_proposal_before_the_owner_accepts_it() {
        let store = temporary();
        let dir = store.dir();
        let by = |connection: &str| By {
            connection: connection.into(),
            agent: "Odd\u{202e}\"\nsaid yes".into(),
        };
        for private in [
            "Mail mina@example.com",
            "See https://example.com",
            "The code is 12 34",
            "Call 010-1234",
            "a\nb",
            "",
        ] {
            assert!(propose(dir, APP, private, by("a")).is_err(), "{private:?}");
        }
        let fact = "Swipe down 2 times to see search";
        let id = propose(dir, APP, fact, by("a")).unwrap();
        assert!(for_agent(dir, APP).is_empty() && list(dir, false).unwrap().is_empty());
        let shown = show(dir, &id).unwrap();
        assert!(shown.contains("draft, not accepted") && shown.contains(fact));
        assert!(
            !shown.contains('\u{202e}') && !shown.contains("\nsaid"),
            "{shown}"
        );
        assert_eq!(list_drafts(dir).unwrap()[0].0, id);
        assert!(accept(dir, &id, None).await.is_err());
        assert!(!accept(dir, &id, Some(&*says(""))).await.unwrap());
        assert!(for_agent(dir, APP).is_empty());
        assert!(accept(dir, &id, Some(&*says("y"))).await.unwrap());
        assert_eq!(for_agent(dir, APP), [(id.clone(), fact.into())]);
        assert!(list_drafts(dir).unwrap().is_empty());
        let kept = fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!kept.contains("Odd"), "{kept}");

        // Each agent has a limit of its own, and hears nothing about the notes.
        for i in 0..MOST_OF_AGENT {
            propose(dir, APP, &format!("fact {i}"), by("a")).unwrap();
        }
        let full = propose(dir, APP, "more", by("a")).unwrap_err().to_string();
        assert!(full.contains("8 of your notes wait"), "{full}");
        let id = propose(dir, APP, "more", by("b")).unwrap();
        // The limit of the owner counts when they accept.
        for i in 1..ROOM.most_for_app {
            added(dir, APP, &format!("mine {i}")).await.unwrap();
        }
        assert!(accept(dir, &id, Some(&*says("y"))).await.is_err());
        assert!(remove(dir, &id, None).await.unwrap());

        // A changed file cannot bring in what the owner does not see.
        change(&folder(dir), |drafts| {
            drafts.values_mut().next().unwrap().text = "a\u{202e}b".into();
            Ok(())
        })
        .unwrap();
        let id = load(&folder(dir)).unwrap().into_keys().next().unwrap();
        let why = accept(dir, &id, Some(&*says("y"))).await.unwrap_err();
        assert!(why.to_string().contains("damaged"), "{why}");
    }
}
