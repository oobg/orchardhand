//! A short list of what can be tapped, so that somebody can answer with a number.
//!
//! A number alone never decides about anything that is hard to undo. Which names those
//! are cannot be known for sure, so this leaves out too much rather than too little.

use std::{
    cmp::Reverse,
    collections::{HashMap, VecDeque},
};

use serde::{Deserialize, Serialize};

use super::{Kind, Named, Unclear, find, visible, written};
use crate::{
    check::is_hidden,
    control::tree::{self, Element, Tree},
    risk::{self, Asks},
};

/// More is no short list.
const MOST: usize = 12;
/// Letters of a name that are shown. It is tapped by the whole name all the same.
const SHOWN: usize = 40;

/// Texts above the list, and letters of each.
const QUESTIONS: usize = 3;
const ASKED: usize = 160;
pub(super) const SETTINGS: &str = "com.apple.Preferences";
pub(super) const CALCULATOR: &str = "com.apple.calculator";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct List {
    /// The number of the reading, which a pick has to name.
    pub screen: String,
    /// Texts of the screen that ask something, or that make a button a risk.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub questions: Vec<String>,
    /// How many more there are.
    #[serde(skip_serializing_if = "is_zero", default)]
    pub more_questions: usize,
    /// How many share the best fit for the goal, if several do. They come first, and those
    /// that are not in `items` any more count too.
    #[serde(skip_serializing_if = "is_zero", default)]
    pub equal_fits: usize,
    pub items: Vec<Item>,
    /// How many elements of the screen are not in `items`.
    pub more: usize,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// One that can be tapped. The name comes from the app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// Begins at 1, because 0 is none of them.
    pub number: usize,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub name: String,
    /// The middle in points, when another one has the same name, or looks like it.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub at: Option<(f64, f64)>,
    /// A number is not enough for this one.
    pub needs_name: bool,
}

/// The longest goal, in characters. It is only a few words.
const LONGEST_GOAL: usize = 200;

/// Asked before a goal waits for the iPhone.
pub fn check_goal(goal: &str) -> Result<(), String> {
    match goal.chars().nth(LONGEST_GOAL) {
        Some(_) => Err(format!(
            "the goal is too long: at most {LONGEST_GOAL} characters are allowed"
        )),
        None => Ok(()),
    }
}

/// As many as the screens that the control module knows of one reader.
const LISTS_KEPT: usize = 8;

/// The last lists that one reader got, and what their numbers mean.
#[derive(Default)]
pub struct Lists(VecDeque<Listed>);

struct Listed {
    list: List,
    named: Vec<Named>,
    goal: String,
}

/// Why a number does not say what to tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPick {
    /// It is 0.
    NoneOfThese,
    /// No list of this screen is known any more.
    OldScreen,
    NoSuchNumber,
    /// This may be hard to undo.
    NeedsName,
}

impl Lists {
    pub fn add(&mut self, tree: &Tree, goal: &str) -> Result<List, Unclear> {
        let (list, named) = choices(tree, goal)?;
        self.0.truncate(LISTS_KEPT - 1);
        self.0.push_front(Listed {
            list: list.clone(),
            named,
            goal: goal.into(),
        });
        Ok(list)
    }

    /// What this number means, and what the list was for.
    pub fn pick(&self, screen: &str, number: usize) -> Result<(Named, String), NoPick> {
        let at = number.checked_sub(1).ok_or(NoPick::NoneOfThese)?;
        let listed = self.0.iter().find(|l| l.list.screen == screen);
        let listed = listed.ok_or(NoPick::OldScreen)?;
        let found = listed.list.items.get(at).zip(listed.named.get(at));
        let (item, named) = found.ok_or(NoPick::NoSuchNumber)?;
        if item.needs_name {
            return Err(NoPick::NeedsName);
        }
        Ok((named.clone(), listed.goal.clone()))
    }
}

/// The best for `goal` first, and otherwise in the order of the screen. The second part
/// has what each number means.
pub fn choices(tree: &Tree, goal: &str) -> Result<(List, Vec<Named>), Unclear> {
    find::check(tree)?;
    let is_risky = needs_name(tree);
    let mut found: Vec<&Element> = tree
        .elements
        .iter()
        .filter(|e| takes_taps(e) || is_nameless_field(tree, e))
        .filter(|e| tree.point_of(e).is_ok())
        .collect();
    let goal = words(goal);
    let fit = |e: &&Element| fit(name_of(e), &goal);
    found.sort_by_cached_key(|e| Reverse(fit(e)));
    let best = found.first().map_or(0, fit);
    let equal_fits = found.iter().take_while(|e| best > 0 && fit(e) == best);
    let equal_fits = Some(equal_fits.count()).filter(|count| *count > 1);
    let mut looks: HashMap<String, usize> = HashMap::new();
    for element in &found {
        *looks.entry(short(name_of(element))).or_default() += 1;
    }
    found.truncate(MOST);
    let named: Vec<Named> = found.iter().map(|e| Named::of(tree, e)).collect();
    let items = found.iter().zip(&named).zip(1..);
    let items = items.map(|((e, named), number)| {
        let name = short(name_of(e));
        let is_one_of_several = named.number.is_some() || looks[&name] > 1;
        Item {
            number,
            kind: e.kind.into(),
            name,
            at: e.tap.filter(|_| is_one_of_several).map(|p| (p.x, p.y)),
            needs_name: is_risky(e),
        }
    });
    let (questions, more_questions) = questions(tree, &dangers(tree).1);
    let list = List {
        screen: tree.screen_id.clone(),
        questions,
        more_questions,
        equal_fits: equal_fits.unwrap_or_default(),
        items: items.collect(),
        more: tree.elements.len() - found.len(),
    };
    Ok((list, named))
}

/// Tells for each element whether a tap may do something that is hard to undo, so that a
/// number is not enough for it.
pub(super) fn needs_name(tree: &Tree) -> impl Fn(&Element) -> bool {
    let care = care(tree);
    move |e: &Element| care(e).is_some()
}

/// Why a number is not enough for an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Care {
    /// It may be a key for a code.
    Code,
    /// Nobody here can read all of its name.
    Foreign,
    HardToUndo,
    /// It may be the answer to a dangerous question.
    Answer,
    /// Its kind or its app is enough, or there is nothing to judge by.
    Plain,
}

/// The reason that says the most.
pub(super) fn care(tree: &Tree) -> impl Fn(&Element) -> Option<Care> {
    let app = tree.app.bundle_id.as_deref();
    let has_risk = has_risk(tree);
    let (plain, dangerous) = dangers(tree);
    let all: Vec<&str> = texts(tree).collect();
    let around = [&plain[..], &dangerous].concat();
    move |e: &Element| {
        let is_risky = || {
            risk::ends_what_is_asked(name_of(e), &all, &plain).is_some()
                || labels_of(e).any(|label| match risk::asks(label) {
                    Asks::Always => true,
                    Asks::NearRisk => has_risk,
                    Asks::Never => false,
                })
        };
        if may_be_of_a_code(app, name_of(e)) {
            Some(Care::Code)
        } else if labels_of(e).any(risk::is_foreign) {
            Some(Care::Foreign)
        } else if is_risky() {
            Some(Care::HardToUndo)
        } else if !dangerous.is_empty() && !risk::only_leaves(name_of(e), &around) {
            Some(Care::Answer)
        } else if app == Some(SETTINGS)
            || e.kind == tree::Kind::Switch
            // A field only gets the keyboard.
            || !name_of(e).contains(char::is_alphanumeric) && !is_nameless_field(tree, e)
        {
            Some(Care::Plain)
        } else {
            None
        }
    }
}

impl List {
    /// One line for each. `read` and `tap` are how the reader gets the whole screen and
    /// taps by a name.
    pub fn text(&self, read: &str, tap: &str) -> String {
        let mut out = format!("{}\nscreen {}\n", super::NOTE, self.screen);
        for question in &self.questions {
            out += &format!("text \"{question}\"\n");
        }
        if self.more_questions > 0 {
            out += &format!(
                "({} more texts like these: read them with {read})\n",
                self.more_questions
            );
        }
        for item in &self.items {
            out += &format!("{}", item.number);
            if item.needs_name {
                out.push('!');
            }
            if item.kind != Kind::Button {
                let kind = serde_json::to_value(item.kind).unwrap_or_default();
                out += &format!(" {}", kind.as_str().unwrap_or("unknown"));
            }
            out += &format!(" \"{}\"", item.name);
            if let Some((x, y)) = item.at {
                out += &format!(" @{x:.0},{y:.0}");
            }
            out.push('\n');
        }
        out += "0 none of these\n";
        let listed = self.items.len();
        match self.equal_fits {
            0 => {}
            all if all > listed => {
                let more = all - listed;
                out += &format!("(1 to {listed} and {more} more fit the goal equally well)\n");
            }
            2 => out += "(1 and 2 fit the goal equally well)\n",
            last => out += &format!("(1 to {last} fit the goal equally well)\n"),
        }
        if self.more > 0 {
            out += &format!(
                "({} elements are not in this list, such as texts and buttons without a name: see {read})\n",
                self.more
            );
        }
        if self.items.iter().any(|item| item.needs_name) {
            out += &format!("(! a number is not enough: ask the owner, then use {tap})\n");
        }
        out
    }
}

pub(super) fn name_of(element: &Element) -> &str {
    element.name.as_deref().unwrap_or_default()
}

/// A password is up to the owner, and what has no name cannot be chosen by it.
pub(super) fn takes_taps(element: &Element) -> bool {
    use tree::Kind::{Button, Key, Link, SearchField, Switch, TextField};
    matches!(
        element.kind,
        Button | Key | Link | SearchField | Switch | TextField
    ) && !name_of(element).trim().is_empty()
}

/// A field that can be chosen by its type alone, because it is the only one. Its value is no
/// name, because somebody may have typed it.
pub(super) fn is_nameless_field(tree: &Tree, element: &Element) -> bool {
    let is_same = |e: &&Element| e.kind == element.kind;
    name_of(element).is_empty()
        && !element.withheld.contains(&"name")
        && Named::by_type(element.kind.into()).is_some()
        && tree.elements.iter().filter(is_same).count() == 1
}

/// Said wherever [`may_be_of_a_code`] refuses something.
pub(crate) const OF_A_CODE: &str = "outside of Calculator, a key with one digit may belong to a passcode or a payment, so \
     ohand does not press it. Ask the person who has the iPhone to tap it";

/// Such a key may belong to a code, unless it is one of Calculator.
pub(crate) fn may_be_of_a_code(app: Option<&str>, name: &str) -> bool {
    app != Some(CALCULATOR) && is_digit(name)
}

/// Draws a key around the character before it.
const KEYCAP: char = '\u{20e3}';

fn is_digit(name: &str) -> bool {
    let mut name = name
        .chars()
        .filter(|c| !c.is_whitespace() && !is_hidden(*c) && *c != KEYCAP);
    name.next().is_some_and(char::is_numeric) && name.next().is_none()
}

/// Texts that ask something, or speak of something that is hard to undo. A dialog cannot
/// be told from the rest of a screen, but this is what matters in one. The most dangerous
/// come first, and the second part is how many are left out.
pub(super) fn questions(tree: &Tree, dangerous: &[&str]) -> (Vec<String>, usize) {
    let elements = tree.elements.iter().filter(|e| is_plain(e));
    let texts = elements.map(name_of);
    let mut texts: Vec<_> = texts
        .filter(|t| dangerous.contains(t) || risk::is_question(t) || risk::is_risky(t))
        .collect();
    texts.sort_by_key(|text| (!dangerous.contains(text), !risk::is_risky(text)));
    let shown = texts.iter().take(QUESTIONS);
    let shown: Vec<_> = shown.map(|text| cut(text, ASKED)).collect();
    let more = texts.len() - shown.len();
    (shown, more)
}

/// Every name and value.
pub(super) fn texts(tree: &Tree) -> impl Iterator<Item = &str> {
    tree.elements.iter().flat_map(texts_of)
}

pub(super) fn texts_of(element: &Element) -> impl Iterator<Item = &str> {
    let both = [element.name.as_deref(), element.value.as_deref()];
    both.into_iter().flatten()
}

/// The texts that are no buttons, and those of the screen that ask about something that
/// nobody can take back.
pub(super) fn dangers(tree: &Tree) -> (Vec<&str>, Vec<&str>) {
    let plain = tree.elements.iter().filter(|e| is_plain(e));
    let plain: Vec<_> = plain.flat_map(texts_of).collect();
    let dangerous = risk::dangerous_texts(&texts(tree).collect::<Vec<_>>(), &plain);
    (plain, dangerous)
}

/// The name, and the value when it can say what a tap does. What a field holds cannot.
pub(super) fn labels_of(element: &Element) -> impl Iterator<Item = &str> {
    let value = element.value.as_deref();
    let value = value.filter(|text| !element.kind.is_field() && !text.trim().is_empty());
    element.name.as_deref().into_iter().chain(value)
}

/// No button, field or picture.
pub(super) fn is_plain(element: &Element) -> bool {
    use tree::Kind::{Heading, Text, Unknown};
    matches!(element.kind, Heading | Text | Unknown)
}

/// Whether a text on this screen may be about something that is hard to undo.
fn has_risk(tree: &Tree) -> bool {
    tree.elements.iter().any(|e| !e.withheld.is_empty()) || texts(tree).any(risk::is_risky)
}

/// How many words of the name and the goal are the same. Korean adds endings to words,
/// so a part is enough.
fn fit(name: &str, goal: &[String]) -> usize {
    let is_same = |a: &str, b: &str| {
        a == b || (!a.is_ascii() && a.chars().count() > 1 && (b.contains(a) || a.contains(b)))
    };
    let fits = |word: &&String| goal.iter().any(|wanted| is_same(word, wanted));
    words(name).iter().filter(fits).count()
}

fn words(text: &str) -> Vec<String> {
    let text = text.to_lowercase();
    let words = text.split(|c: char| !c.is_alphanumeric());
    words.filter(|w| !w.is_empty()).map(Into::into).collect()
}

pub(super) fn short(name: &str) -> String {
    cut(name, SHOWN)
}

fn cut(name: &str, most: usize) -> String {
    let start: String = name.chars().take(most).collect();
    let start = written(&start);
    if name.chars().count() > most {
        return visible(&format!("{start}…"));
    }
    start
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_the_words_of_the_goal_comes_first() {
        let fit = |name, goal| fit(name, &words(goal));
        assert!(fit("레시피 보기", "레시피를 찾아줘") > fit("날씨", "레시피를 찾아줘"));
        assert!(fit("Weekly Recipes", "find recipes") > fit("Find", "open recipes"));
        assert_eq!(fit("A", ""), 0);
    }

    #[test]
    fn a_goal_has_a_longest_length() {
        for letter in ["a", "가"] {
            assert_eq!(check_goal(&letter.repeat(200)), Ok(()));
            assert!(check_goal(&letter.repeat(201)).is_err());
        }
    }
}
