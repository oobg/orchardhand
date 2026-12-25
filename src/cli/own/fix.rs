//! Proposes another name for a step of a saved preset when the app calls the thing by a
//! similar one now. The owner decides, and until then the preset stays as it is.

use std::{ops::RangeInclusive, path::Path};

use clap::ValueEnum;

use super::{Own, Page, Person, Step, agrees, asked, printable, word};
use crate::{
    cli::{setup::words::Language, steps::quoted},
    phone::Result,
    risk::{Asks, asks, ends_something, is_risky, is_vague},
};

/// An extra word like these turns a name into its opposite, or says a state.
const TURNS: [&str; 14] = [
    "no", "not", "non", "dont", "never", "un", "undo", "without", "on", "off", "안", "못", "끔",
    "켬",
];
/// The same inside a Korean word.
const TURNS_KOREAN: [&str; 6] = ["않", "해제", "끄기", "켜기", "말기", "취소"];

/// Only in memory. Its name is from the screen.
pub(super) struct Fix {
    at: usize,
    own: Own,
}

/// In small letters and without marks.
fn words(name: &str) -> Vec<String> {
    let name = name.to_lowercase().replace(['\'', '’'], "");
    let words = name.split(|c: char| !c.is_alphanumeric());
    let words = words.filter(|word| !word.is_empty());
    words.map(str::to_owned).collect()
}

fn turns(word: &String) -> bool {
    TURNS.contains(&&**word) || TURNS_KOREAN.iter().any(|part| word.contains(part))
}

/// Whether both may be names of the same thing: the same words, or all words of one and
/// some more.
fn is_similar(old: &str, new: &str) -> bool {
    let (old, new) = (words(old), words(new));
    if old.is_empty() || new.is_empty() {
        return false;
    }
    let numbers = |words: &[String]| -> Vec<String> {
        let with_digit = |word: &&String| word.contains(char::is_numeric);
        words.iter().filter(with_digit).cloned().collect()
    };
    // "Room 1" is not "Room 2", and a count changes every day.
    if numbers(&old) != numbers(&new) {
        return false;
    }
    if old.concat() == new.concat() {
        return true;
    }
    let (few, many) = match old.len() < new.len() {
        true => (&old, &new),
        false => (&new, &old),
    };
    let mut extra = many.clone();
    for word in few {
        let Some(at) = extra.iter().position(|other| other == word) else {
            return false;
        };
        extra.remove(at);
    }
    // The same words in another order can say something else.
    !extra.is_empty() && !extra.iter().any(turns)
}

/// Whether nothing about this name wants a person before it is pressed.
fn is_harmless(name: &str) -> bool {
    asks(name) == Asks::Never && !is_risky(name) && !is_vague(name) && !ends_something(name)
}

/// `values`: what was typed, which is never saved.
fn holds_a_value(old: &str, new: &str, values: &[String]) -> bool {
    let old = words(old);
    let typed: Vec<_> = values.iter().flat_map(|value| words(value)).collect();
    let mut added = words(new).into_iter().filter(|word| !old.contains(word));
    added.any(|word| typed.contains(&word))
}

impl Step {
    /// The line of this step with another name. None for `see`, which is what the owner
    /// wants to be sure of, and for a step that the owner made ask.
    fn renamed(&self, name: &str) -> Option<String> {
        match self {
            Self::Tap { thing, ask: false } => {
                Some(format!("tap --type {} {}", word(thing.kind), quoted(name)))
            }
            Self::Type {
                blank,
                kind,
                keyboard,
                ..
            } => {
                let keyboard = keyboard.to_possible_value()?;
                Some(format!(
                    "type {blank} {} --type {} --keyboard {}",
                    quoted(name),
                    word(*kind),
                    keyboard.get_name()
                ))
            }
            _ => None,
        }
    }
}

impl Own {
    /// With another name in one step, if nothing else changes.
    fn renamed(&self, at: usize, name: &str) -> Option<Self> {
        let line = self.steps[at].renamed(name)?;
        // The owner has to see just what is saved.
        if printable(&line) != line {
            return None;
        }
        let mut lines = self.lines.clone();
        lines[at] = line;
        let new = Self::new(self.app.clone(), lines).ok()?;
        new.check_keys().ok()?;
        let new = new.made_by(self.by.clone());
        let same_wish = new.steps[at].wants() == (self.steps[at].wants().0, name);
        let same_asks = |at| new.asks_at(at) == self.asks_at(at);
        (same_wish && (0..self.steps.len()).all(same_asks)).then_some(new)
    }
}

/// `at` is the step that is not on this page, and `steps` are all that have to fit there.
pub(super) fn find(
    own: &Own,
    page: &Page,
    steps: RangeInclusive<usize>,
    at: usize,
    values: &[String],
) -> Option<Fix> {
    let step = &own.steps[at];
    let (kind, old) = step.wants();
    let is_page = page.complete && page.app.bundle_id.as_deref() == Some(&own.app);
    if !is_page || !page.all((kind, old)).is_empty() || !is_harmless(old) {
        return None;
    }
    let same_kind = page.elements.iter().filter(|e| e.kind == kind);
    let names = same_kind.filter_map(|e| e.name.as_deref());
    let mut similar = names.filter(|name| is_similar(old, name));
    let (Some(name), None) = (similar.next(), similar.next()) else {
        return None;
    };
    if !is_harmless(name) || holds_a_value(old, name, values) {
        return None;
    }
    let new = own.renamed(at, name)?;
    let mut steps = steps.map(|at| &new.steps[at]);
    let fits = steps.all(|step| page.differs(&own.app, step).is_none());
    fits.then_some(Fix { at, own: new })
}

impl Fix {
    fn question(&self, name: &str, old: &Own, language: Language) -> String {
        let Self { at, own } = self;
        let saved = printable(&old.lines[*at]);
        asked::change(name, at + 1, &saved, &own.lines[*at], language)
    }

    /// Asks the owner, and changes the preset only after a yes.
    pub(super) async fn propose(
        self,
        dir: &Path,
        name: &str,
        old: &Own,
        person: &Person,
    ) -> Result<bool> {
        if !agrees(person, self.question(name, old, person.language)).await {
            return Ok(false);
        }
        // The question may have been there for a while.
        let is_same = |now: Own| now.app == old.app && now.lines == old.lines;
        if !Own::load(dir, name).is_ok_and(is_same) {
            return super::invalid("it was changed or removed in the meantime");
        }
        self.own.save(dir, name).map(|()| true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elements::Kind;

    const APP: &str = "com.example.notes";

    fn page(names: &[(&str, &str)]) -> Page {
        let elements: Vec<_> = names
            .iter()
            .map(|(kind, name)| serde_json::json!({"type": kind, "name": name, "focused": true}))
            .collect();
        serde_json::from_value(serde_json::json!({
            "screen_id": "1", "complete": true, "app": {"bundle_id": APP}, "elements": elements,
        }))
        .unwrap()
    }

    fn tap(name: &str) -> Own {
        let line = format!("tap --type button {} # mine", quoted(name));
        Own::new(APP.into(), vec![line]).unwrap()
    }

    /// The name that is proposed for a tap.
    fn proposed(old: &str, there: &[&str]) -> Option<String> {
        let buttons: Vec<_> = there.iter().map(|name| ("button", *name)).collect();
        let fix = find(&tap(old), &page(&buttons), 0..=0, 0, &[])?;
        Some(fix.own.steps[0].wants().1.into())
    }

    #[test]
    fn only_a_harmless_and_similar_name_is_proposed() {
        for (old, new) in [
            ("New", "New note"),
            ("New note", "New"),
            ("New note", "new-note"),
            ("New", "New…"),
            ("Room 1", "Room 1 lights"),
            ("새 메모", "새메모"),
            ("메모", "메모 쓰기"),
            ("Say \"hi\"", "Say \"hi\" \\ wave"),
        ] {
            assert_eq!(proposed(old, &[new, "Other"]).as_deref(), Some(new));
        }
        for (old, new) in [
            ("New", "Write"),
            ("New", "Renew"),
            ("Room 1", "Room 2"),
            ("Room 1", "Room 11"),
            ("Room", "Room 1"),
            ("1.5x", "15x"),
            ("Inbox", "Inbox 3"),
            ("Lights", "Lights off"),
            ("Lights", "Lights on"),
            ("Show again", "Don't show again"),
            ("Don't show again", "Show again"),
            ("Chat to family", "Family to chat"),
            ("알림", "알림 해제"),
            ("+", "–"),
            // These ask, or may.
            ("Message", "Send message"),
            ("Send message", "Message"),
            ("Chat", "Delete chat"),
            ("Ticket", "Pay ticket"),
            ("Ticket", "Ticket $10"),
            ("Follow", "Follow Mina"),
            ("Cancel", "Cancel search"),
            ("Search", "Cancel search"),
            ("Login", "Login code"),
            ("Note", "Note écrire"),
            // Nobody could see what is saved.
            ("New", "New\nnote"),
            ("New", "New\ntap --type button --name=Other"),
            ("New", "New\u{202e} note"),
            ("New", "New  note"),
        ] {
            assert_eq!(proposed(old, &[new, "Other"]), None, "{old} {new:?}");
        }
        assert_eq!(proposed("New", &["New note", "New chat"]), None);
        assert_eq!(proposed("New", &["New note", "New note"]), None);
        assert_eq!(proposed("New", &["New", "New", "New note"]), None);
    }

    #[test]
    fn both_languages_show_what_would_be_saved() {
        let old = tap("New");
        let fix = find(&old, &page(&[("button", "New note")]), 0..=0, 0, &[]).unwrap();
        for (language, asks) in [
            (Language::English, "Change the preset mine to this?"),
            (Language::Korean, "프리셋 mine, 이렇게 바꿀까요?"),
        ] {
            let question = fix.question("mine", &old, language);
            for part in [asks, &old.lines[0], &fix.own.lines[0]] {
                assert!(question.contains(part), "{part}: {question}");
            }
        }
    }

    #[test]
    fn the_whole_page_has_to_fit() {
        let there = [("button", "New note"), ("text", "Notes")];
        let own = |steps: &str| Own::read(APP, steps).unwrap();
        let find = |steps: &str, page: &Page, at| find(&own(steps), page, 0..=1, at, &[]);
        let steps = "see --type text --name Notes\ntap --type button --name New";
        assert!(find(steps, &page(&there), 1).is_some());
        assert!(find(steps, &page(&there[..1]), 1).is_none());
        let mut other = page(&there);
        other.complete = false;
        assert!(find(steps, &other, 1).is_none());
        let mut other = page(&there);
        other.app.bundle_id = Some("com.example.other".into());
        assert!(find(steps, &other, 1).is_none());
        let mut other = page(&there);
        other.elements[0].enabled = Some(false);
        assert!(find(steps, &other, 1).is_none());
        let mut other = page(&there);
        other.elements[0].kind = Kind::Link;
        assert!(find(steps, &other, 1).is_none());
        // What the owner looks for or wants to be asked about stays theirs.
        let see = "see --type text --name 'My notes'\ntap --type button --name 'New note'";
        assert!(find(see, &page(&there), 0).is_none());
        let ask = "see --type text --name Notes\ntap --ask --type button --name New";
        assert!(find(ask, &page(&there), 1).is_none());
    }

    #[test]
    fn a_field_keeps_its_blank_and_typed_text_is_not_saved() {
        let steps = "tap --type button --name New\n\
                     type {text} --name Find --type search_field --keyboard korean\n\
                     tap --type button --name Show";
        let own = Own::read(APP, steps).unwrap();
        let there = page(&[("search_field", "Find notes"), ("button", "Show Mina")]);
        let find = |at, values: &[&str]| {
            let values: Vec<_> = values.iter().map(|v| (*v).to_owned()).collect();
            find(&own, &there, at..=at, at, &values)
        };
        let fix = find(1, &["Mina"]).unwrap();
        let line = "type {text} --name=\"Find notes\" --type search_field --keyboard korean";
        assert_eq!(fix.own.lines[1], line);
        assert_eq!(fix.own.lines[0], own.lines[0]);
        assert_eq!(fix.own.lines[2], own.lines[2]);
        assert!(find(2, &["to mina"]).is_none());
        assert!(find(2, &["other"]).is_some());
    }
}
