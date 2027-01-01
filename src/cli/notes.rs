//! Short facts about an app that the owner wrote down, such as "search is behind the icon
//! at the top right". `ohand serve` gives them to agents that use the app.
//!
//! Nothing is noted by itself. An agent can propose one, and no agent gets that before the
//! owner has read and accepted it.

use std::{collections::BTreeMap, fs, io, path::Path};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use unicode_normalization::UnicodeNormalization;

use super::{
    history::Since,
    own::{By, Person, accept_note, agrees, by_owner, remove_note, save_note},
    room::{self, Listed, Room},
    saved,
    skill::{MOST_OF_AGENT, folder, maker},
    uses::{self, Version},
};
use crate::{
    check::is_hidden,
    elements::written,
    phone::{Error, Result},
    serve::state::is_bundle_id,
};

const FILE: &str = "app-notes.json";
/// As the owner sees it, see [`folder`].
const DRAFTS: &str = "drafts/app-notes.json";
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
    /// Whether an agent proposed it. Not which one, because every agent gets the note.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    by_agent: bool,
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
    // Some signs only look different, such as a wide @.
    let text: String = text.nfkc().collect();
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
    let has_sign = ["@", "://", "www."].iter().any(|sign| small.contains(sign));
    if has_code || has_sign || has_dotted_word(&text) {
        return invalid(
            "a note has no address, no dot inside a word and no long number. Write only how the \
             app works, and nothing about the user",
        );
    }
    Ok(())
}

/// Such as `example.com`, but not `27.2` or `e.g.`.
fn has_dotted_word(text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    text.windows(4).any(|part| {
        part[0].is_alphanumeric() && part[1] == '.' && part[2..].iter().all(|c| c.is_alphabetic())
    })
}

/// `damaged`: what to say then.
fn read(dir: &Path, name: &str, damaged: &str) -> Result<Notes> {
    match fs::read(dir.join(FILE)) {
        // What serde says would quote the file.
        Ok(data) => serde_json::from_slice(&data)
            .map_err(|_| Error::Invalid(format!("{name} is damaged{damaged}"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Notes::new()),
        Err(e) => invalid(format!("cannot read {name}: {e}")),
    }
}

fn load(dir: &Path) -> Result<Notes> {
    let damaged = ", so agents get no notes. Delete it to start over";
    read(dir, FILE, damaged)
}

fn load_drafts(dir: &Path) -> Result<Notes> {
    let damaged = ". It has only what agents proposed, and your notes are in another file. Delete \
                   it to start over with the drafts";
    read(&folder(dir), DRAFTS, damaged)
}

fn change<T>(dir: &Path, change: impl FnOnce(&mut Notes) -> Result<T>) -> Result<T> {
    let _lock = saved::lock(dir, FILE)?;
    let mut notes = load(dir)?;
    let changed = change(&mut notes)?;
    saved::replace(&dir.join(FILE), &notes)?;
    Ok(changed)
}

fn change_drafts<T>(dir: &Path, change: impl FnOnce(&mut Notes) -> T) -> Result<T> {
    let folder = folder(dir);
    let _lock = saved::lock(&folder, FILE)?;
    let mut drafts = load_drafts(dir)?;
    let changed = change(&mut drafts);
    saved::replace(&folder.join(FILE), &drafts)?;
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

    /// Whether its app was updated since agents got it first.
    fn is_doubted(&self, dir: &Path, id: &str, version: Option<&Version>) -> bool {
        uses::is_updated(dir, &used_as(id), &self.text, version)
    }

    /// What the owner sees, with why agents are told to check it.
    fn listed(&self, dir: &Path, id: &str) -> String {
        let mut line = self.shown();
        if self.is_doubted(dir, id, None) {
            line += crate::plain::gap();
            line += "! the app was updated since, so agents are told to check it first";
        }
        line
    }

    /// Someone may have changed the file.
    fn is_sound(&self) -> bool {
        is_bundle_id(&self.app) && check_text(&self.text).is_ok()
    }

    /// The same with who made it, which is what that agent says.
    fn drafted(&self) -> String {
        let by = self.maker();
        format!("by an agent that calls itself {by}\n  {}", self.shown())
    }

    fn maker(&self) -> String {
        self.by.as_ref().map_or("nobody".into(), maker)
    }

    /// Everything in it can be seen.
    fn shown(&self) -> String {
        let gap = crate::plain::gap();
        let mut line = format!("{}{gap}\"{}\"", written(&self.app), written(&self.text));
        if self.by_agent {
            line += gap;
            line += "proposed by an agent";
        }
        if !self.is_sound() {
            line += gap;
            line += "! agents do not get it, because it is damaged";
        }
        line
    }
}

/// What waits for the owner. No agent may hear of it.
pub fn list_drafts(dir: &Path) -> Result<Vec<(String, String)>> {
    let notes = load_drafts(dir)?.into_iter();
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
        .map(|(id, note)| (written(&id), note.listed(dir, &id)))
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

/// The note with this name, if it is no draft. When the drafts cannot be read, that is why
/// a name is missing.
fn note_or_draft(dir: &Path, id: &str) -> Result<std::result::Result<Note, Note>> {
    let drafts = load_drafts(dir).map(|mut drafts| drafts.remove(id));
    if let Ok(Some(draft)) = drafts {
        return Ok(Err(draft));
    }
    let mut notes = load(dir)?;
    if !notes.contains_key(id) {
        drafts?;
    }
    Ok(Ok(find(&mut notes, id)?.clone()))
}

pub fn show(dir: &Path, id: &str) -> Result<String> {
    let note = match note_or_draft(dir, id)? {
        Ok(note) => note,
        Err(draft) => return Ok(format!("draft, not accepted: {}", draft.drafted())),
    };
    let away = match note.is_away(dir, id) {
        true => format!(
            "\nIt was put away, so agents do not get it. `ohand note restore {id}` brings it back."
        ),
        false if note.is_doubted(dir, id, None) => format!(
            "\nIf it is still right, `ohand note restore {id}` says so. If not, `ohand note remove \
             {id}` removes it."
        ),
        false => String::new(),
    };
    Ok(note.listed(dir, id) + &away)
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

/// Why a proposal was not kept.
#[derive(Debug)]
pub enum Unsaved {
    /// What is wrong with it, for the agent.
    Refused(String),
    /// This can name files of this computer, which is nothing for an agent.
    Failed(Error),
}

/// Keeps what an agent proposes as a draft, and gives back its name. This can wait for
/// another process.
pub fn propose(dir: &Path, app: &str, text: &str, by: By) -> std::result::Result<String, Unsaved> {
    let checked = check_text(text).and_then(|()| check_private(text));
    checked.map_err(|why| Unsaved::Refused(why.to_string()))?;
    let connection = by.connection.clone();
    let is_from_it = |note: &&Note| {
        let by = note.by.as_ref();
        by.is_some_and(|by| by.connection == connection)
    };
    let note = Note {
        app: app.into(),
        text: text.into(),
        saved: now(),
        by: Some(by),
        by_agent: false,
    };
    // It needs only their names, and `accept` looks again.
    let notes = load(dir).unwrap_or_default();
    let id = change_drafts(dir, |drafts| {
        // Only its own ones, so that it hears of no others.
        if drafts.values().filter(is_from_it).count() >= MOST_OF_AGENT {
            return None;
        }
        let id = new_id(drafts, &notes);
        drafts.insert(id.clone(), note);
        Some(id)
    });
    id.map_err(Unsaved::Failed)?.ok_or_else(|| {
        Unsaved::Refused(format!(
            "{MOST_OF_AGENT} of your notes wait for the user already. Ask them to accept or \
             remove some with `ohand note` on their computer"
        ))
    })
}

/// Makes a draft a note, if the owner says so. Gives back its name.
pub async fn accept(dir: &Path, id: &str, person: Option<&Person>) -> Result<Option<String>> {
    let person = by_owner(person)?;
    let Some(draft) = load_drafts(dir)?.remove(id) else {
        return invalid("there is no such draft; `ohand note list` shows all");
    };
    if !draft.is_sound() {
        return invalid(format!(
            "this draft is damaged. `ohand note remove {id}` removes it"
        ));
    }
    check_room(dir, &load(dir)?, &draft.app)?;
    let question = accept_note(&draft.maker(), &draft.shown(), person.language());
    if !agrees(person, question).await {
        return Ok(None);
    }
    // Only what the owner read, whatever became of the file.
    let note = Note {
        saved: now(),
        by: None,
        by_agent: true,
        ..draft
    };
    let name = change(dir, |notes| {
        check_room(dir, notes, &note.app)?;
        // Another note may have got this name meanwhile.
        let name = match notes.contains_key(id) {
            true => new_id(notes, &Notes::new()),
            false => id.into(),
        };
        notes.insert(name.clone(), note);
        Ok(name)
    })?;
    change_drafts(dir, |drafts| drafts.remove(id))?;
    Ok(Some(name))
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
        by_agent: false,
    };
    check_text(text)?;
    check_room(dir, &load(dir)?, app)?;
    let question = save_note(&note.shown(), person.language());
    if !agrees(person, question).await {
        return Ok(None);
    }
    change(dir, |notes| {
        check_room(dir, notes, app)?;
        let id = new_id(notes, &load_drafts(dir).unwrap_or_default());
        notes.insert(id.clone(), note);
        Ok(Some(id))
    })
}

/// Only the owner does this, at a terminal. A draft goes at once.
pub async fn remove(dir: &Path, id: &str, person: Option<&Person>) -> Result<bool> {
    let Ok(note) = note_or_draft(dir, id)? else {
        // Nobody uses it.
        change_drafts(dir, |drafts| drafts.remove(id))?;
        return Ok(true);
    };
    let shown = note.shown();
    let person = by_owner(person)?;
    if !agrees(person, remove_note(&shown, person.language())).await {
        return Ok(false);
    }
    change(dir, |notes| Ok(notes.remove(id)))?;
    uses::forget(dir, &used_as(id));
    Ok(true)
}

/// Puts it back into the list, or says that it is still right after an update of its app.
/// Gives back whether it was put away.
pub fn restore(dir: &Path, id: &str) -> Result<bool> {
    change(dir, |notes| {
        let note = find(notes, id)?.clone();
        let is_away = note.is_away(dir, id);
        match (is_away, note.is_doubted(dir, id, None)) {
            (true, _) => check_room(dir, notes, &note.app)?,
            (false, true) => {}
            (false, false) => {
                return invalid(format!(
                    "{id} was not put away, and nothing says that its app was updated"
                ));
            }
        }
        uses::trust(dir, &used_as(id), &note.text)?;
        find(notes, id)?.saved = now();
        Ok(is_away)
    })
}

/// What an agent gets of a note.
#[derive(Debug, PartialEq)]
pub struct Told {
    id: String,
    pub text: String,
    /// Whether an agent proposed it.
    pub by_agent: bool,
    /// Whether the app was updated since agents got it first.
    pub is_doubted: bool,
}

/// The notes for an agent that uses this app, the ones that the owner wrote first. Not more
/// than the owner could save, whatever is in the file. `version`: of the app, if it is known.
pub fn for_agent(dir: &Path, app: &str, version: Option<&Version>) -> Vec<Told> {
    let notes = load(dir).unwrap_or_default().into_iter();
    let wanted = notes.filter(|(id, note)| {
        note.app.eq_ignore_ascii_case(app) && note.is_sound() && !note.is_away(dir, id)
    });
    let wanted = wanted.map(|(id, note)| Told {
        is_doubted: note.is_doubted(dir, &id, version),
        id,
        text: note.text,
        by_agent: note.by_agent,
    });
    let mut wanted: Vec<_> = wanted.collect();
    wanted.sort_by_key(|note| note.by_agent);
    wanted.truncate(ROOM.most_for_app);
    wanted
}

/// For the list of the owner. Counts no use.
pub fn note_updated(dir: &Path, notes: &[Told], version: Option<&Version>) {
    if let Some(since) = super::history::since(dir) {
        note_updated_since(dir, notes, version, since);
    }
}

pub(crate) fn note_updated_since(
    dir: &Path,
    notes: &[Told],
    version: Option<&Version>,
    since: Since,
) {
    for Told { id, text, .. } in notes.iter().filter(|note| note.is_doubted) {
        if let Err(why) = uses::note_updated(dir, &used_as(id), text, version, since) {
            complain!("warning: cannot remember that the app of a note was updated: {why}");
        }
    }
}

/// They were of use, because an agent used their app.
pub fn note_use(dir: &Path, notes: &[Told], version: Option<&Version>) {
    if let Some(since) = super::history::since(dir) {
        note_use_since(dir, notes, version, since);
    }
}

pub(crate) fn note_use_since(dir: &Path, notes: &[Told], version: Option<&Version>, since: Since) {
    for Told { id, text, .. } in notes {
        if let Err(why) = uses::note_told(dir, &used_as(id), text, version, since) {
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
            let question = accept_note("\"a helper\"", "com.example.notes  \"a\"", language);
            for part in ["\"a helper\"", "  com.example.notes  \"a\"\n", says] {
                assert!(question.contains(part), "{question}");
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
        assert!(for_agent(dir, APP, None).is_empty());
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
        assert_eq!(for_agent(dir, APP, None).len(), 4);
        assert!(
            hint(dir)
                .unwrap()
                .unwrap()
                .contains("ohand note list --away")
        );
        assert!(show(dir, &ids[0]).unwrap().contains("ohand note restore"));
        assert!(restore(dir, &ids[1]).is_err());
        restore(dir, &ids[0]).unwrap();
        assert_eq!(for_agent(dir, APP, None).len(), 5);

        // One that agents get stays, also after the history was cleared.
        older(dir, &ids[1], 91);
        let used = Told {
            id: ids[1].clone(),
            text: "fact 1".into(),
            by_agent: false,
            is_doubted: false,
        };
        note_use(dir, &[used], None);
        assert!(list(dir, true).unwrap().is_empty());
        history::clear(dir).unwrap();
        assert!(list(dir, true).unwrap().is_empty());
    }

    #[tokio::test]
    async fn after_an_update_of_the_app_it_is_doubted_until_the_owner_says_so() {
        let store = temporary();
        let dir = store.dir();
        let id = added(dir, APP, "Search is on top").await.unwrap().unwrap();
        let use_with = |version: Option<&str>| {
            let version = version.map(|name| Version(Some(name.into())));
            let told = for_agent(dir, APP, version.as_ref());
            note_use(dir, &told, version.as_ref());
            told[0].is_doubted
        };
        // What nobody knows is no other version.
        for (version, is_doubted) in [
            (None, false),
            (Some("1"), false),
            (None, false),
            (Some("1"), false),
            (Some("2"), true),
            (None, true),
            (Some("2"), true),
        ] {
            assert_eq!(use_with(version), is_doubted, "{version:?}");
            let listed = list(dir, false).unwrap();
            assert_eq!(listed[0].1.contains("was updated since"), is_doubted);
        }
        assert!(show(dir, &id).unwrap().contains("ohand note restore"));
        restore(dir, &id).unwrap();
        assert!(!use_with(None) && !use_with(Some("2")));
        assert!(restore(dir, &id).is_err());
        assert!(use_with(Some("3")));
    }

    fn by(connection: &str) -> By {
        By {
            connection: connection.into(),
            agent: "Odd\u{202e}\"\nsaid yes".into(),
        }
    }

    /// A missing scheme or a wide sign makes no difference.
    #[test]
    fn a_proposal_has_no_address_and_no_long_number() {
        for private in [
            "Mail mina@example.com",
            "Mail mina\u{ff20}example",
            "See https://example.com",
            "See example.com/a",
            "See example\u{ff0e}com",
            "See 1.example.co",
            "The code is \u{ff11}\u{ff12} 34",
        ] {
            let why = check_private(private).unwrap_err().to_string();
            assert!(!why.contains("example"), "{why}");
        }
        for fact in [
            "Since iOS 27.2.1, search is on top. Swipe down.",
            "A long press opens more, e.g. a copy",
            "Wait... then tap Done.",
            "검색은 위에 있다. 아래로 쓸면 나온다.",
        ] {
            check_private(fact).unwrap();
        }
    }

    #[tokio::test]
    async fn an_accepted_note_stays_one_of_an_agent() {
        let store = temporary();
        let dir = store.dir();
        let mine = added(dir, APP, "mine").await.unwrap().unwrap();
        let id = propose(dir, APP, "Search is on top", by("a")).unwrap();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let keep = asked.clone();
        let person: Box<Person> = Box::new(Person::new(Language::English, move |question| {
            *keep.lock().unwrap() = question;
            Box::pin(async { Some("y".to_owned()) })
        }));
        accept(dir, &id, Some(&*person)).await.unwrap().unwrap();
        let asked = asked.lock().unwrap().clone();
        for said in [
            "An agent wrote this",
            "copied it from a page",
            "Other agents will read it",
            "Do not accept it if it tells somebody to do something",
        ] {
            assert!(asked.contains(said), "{asked}");
        }

        let listed = list(dir, false).unwrap();
        for (name, line) in &listed {
            assert_eq!(line.contains("by an agent"), *name == id, "{line}");
            assert_eq!(show(dir, name).unwrap(), *line);
        }
        assert_eq!(listed.len(), 2);
        for note in for_agent(dir, APP, None) {
            assert_eq!(note.by_agent, note.id != mine);
        }
        // Also when it was put away and came back.
        older(dir, &id, 91);
        restore(dir, &id).unwrap();
        assert!(show(dir, &id).unwrap().contains("by an agent"));
    }

    /// `ohand serve` writes the app in small letters.
    #[tokio::test]
    async fn capitals_in_the_app_make_no_more_room() {
        const APP: &str = "com.example.MobileNotes";
        let store = temporary();
        let dir = store.dir();
        let small = APP.to_ascii_lowercase();
        let draft = propose(dir, &small, "of an agent", by("a")).unwrap();
        for i in 0..ROOM.most_for_app {
            added(dir, APP, &format!("mine {i}")).await.unwrap();
        }
        let full = accept(dir, &draft, Some(&*says("y"))).await.unwrap_err();
        assert!(full.to_string().contains("5 notes for"), "{full}");
        assert_eq!(list_drafts(dir).unwrap().len(), 1);

        // A changed file can have more. Then the ones of the owner count first.
        change(dir, |notes| {
            let mut more = notes.values().next().unwrap().clone();
            more.by_agent = true;
            notes.insert("a-first".into(), more);
            Ok(())
        })
        .unwrap();
        let told = for_agent(dir, &small, None);
        assert_eq!(told.len(), ROOM.most_for_app);
        assert!(told.iter().all(|note| !note.by_agent), "{told:?}");
    }

    #[tokio::test]
    async fn a_damaged_file_leaves_the_other_one_alone() {
        const DAMAGED: &str = "{ damaged";
        let store = temporary();
        let dir = store.dir();
        let yes = says("y");
        let mine = added(dir, APP, "mine").await.unwrap().unwrap();
        let draft = propose(dir, APP, "a draft", by("a")).unwrap();
        let (notes, drafts) = (dir.join(FILE), folder(dir).join(FILE));

        let good = fs::read(&drafts).unwrap();
        fs::write(&drafts, DAMAGED).unwrap();
        for why in [
            list_drafts(dir).unwrap_err(),
            show(dir, &draft).unwrap_err(),
            accept(dir, &draft, Some(&*yes)).await.unwrap_err(),
        ] {
            let why = why.to_string();
            assert!(why.starts_with("drafts/app-notes.json is damaged"), "{why}");
            assert!(why.contains("your notes are in another file"), "{why}");
        }
        // It says nothing about that to an agent.
        let unsaved = propose(dir, APP, "more", by("a")).unwrap_err();
        assert!(matches!(unsaved, Unsaved::Failed(_)), "{unsaved:?}");
        assert_eq!(list(dir, false).unwrap().len(), 1);
        assert!(show(dir, &mine).is_ok() && for_agent(dir, APP, None).len() == 1);
        let other = added(dir, APP, "other").await.unwrap().unwrap();
        assert!(remove(dir, &other, Some(&*yes)).await.unwrap());
        assert_eq!(fs::read_to_string(&drafts).unwrap(), DAMAGED);

        fs::write(&drafts, good).unwrap();
        fs::write(&notes, DAMAGED).unwrap();
        assert_eq!(list_drafts(dir).unwrap().len(), 1);
        assert!(show(dir, &draft).is_ok());
        let why = list(dir, false).unwrap_err().to_string();
        assert!(why.starts_with("app-notes.json is damaged"), "{why}");
        let more = propose(dir, APP, "more", by("a")).unwrap();
        assert!(remove(dir, &more, None).await.unwrap());
        assert!(accept(dir, &draft, Some(&*yes)).await.is_err());
        assert!(added(dir, APP, "other").await.is_err());
        assert_eq!(fs::read_to_string(&notes).unwrap(), DAMAGED);
        assert_eq!(list_drafts(dir).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn nobody_gets_a_proposal_before_the_owner_accepts_it() {
        let store = temporary();
        let dir = store.dir();
        for bad in ["Mail mina@example.com", "Call 010-1234", "a\nb", ""] {
            let unsaved = propose(dir, APP, bad, by("a")).unwrap_err();
            assert!(matches!(unsaved, Unsaved::Refused(_)), "{bad:?}");
        }
        let fact = "Swipe down 2 times to see search";
        let id = propose(dir, APP, fact, by("a")).unwrap();
        assert!(for_agent(dir, APP, None).is_empty() && list(dir, false).unwrap().is_empty());
        let shown = show(dir, &id).unwrap();
        assert!(shown.contains("draft, not accepted") && shown.contains(fact));
        assert!(
            !shown.contains('\u{202e}') && !shown.contains("\nsaid"),
            "{shown}"
        );
        assert_eq!(list_drafts(dir).unwrap()[0].0, id);
        assert!(accept(dir, &id, None).await.is_err());
        assert_eq!(accept(dir, &id, Some(&*says(""))).await.unwrap(), None);
        assert!(for_agent(dir, APP, None).is_empty());
        let name = accept(dir, &id, Some(&*says("y"))).await.unwrap();
        assert_eq!(name, Some(id));
        assert_eq!(for_agent(dir, APP, None)[0].text, fact);
        assert!(list_drafts(dir).unwrap().is_empty());
        let kept = fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!kept.contains("Odd"), "{kept}");

        // Each agent has a limit of its own, and hears nothing about the notes.
        for i in 0..MOST_OF_AGENT {
            propose(dir, APP, &format!("fact {i}"), by("a")).unwrap();
        }
        let Unsaved::Refused(full) = propose(dir, APP, "more", by("a")).unwrap_err() else {
            panic!("it does not hear why");
        };
        assert!(full.contains("8 of your notes wait"), "{full}");
        let id = propose(dir, APP, "more", by("b")).unwrap();
        // The limit of the owner counts when they accept.
        for i in 1..ROOM.most_for_app {
            added(dir, APP, &format!("mine {i}")).await.unwrap();
        }
        assert!(accept(dir, &id, Some(&*says("y"))).await.is_err());
        assert!(remove(dir, &id, None).await.unwrap());

        // A changed file cannot bring in what the owner does not see.
        change_drafts(dir, |drafts| {
            drafts.values_mut().next().unwrap().text = "a\u{202e}b".into();
        })
        .unwrap();
        let id = load_drafts(dir).unwrap().into_keys().next().unwrap();
        let why = accept(dir, &id, Some(&*says("y"))).await.unwrap_err();
        assert!(why.to_string().contains("damaged"), "{why}");
    }
}
