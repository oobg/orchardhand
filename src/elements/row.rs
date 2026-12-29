//! Finds the keys of a row that is pressed on one reading.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};

use super::{Kind, choices::CALCULATOR};
use crate::control::{
    When,
    tree::{Element, Tree},
};

/// What a key can be on the screen.
pub const KEYS: [Kind; 2] = [Kind::Key, Kind::Button];

#[derive(Deserialize)]
struct Pad {
    keys: BTreeMap<String, Vec<String>>,
}

static PAD: LazyLock<Pad> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../cli/presets/calc.json")).expect("built-in keypad")
});

/// Keep the exception local to a complete, unambiguous Calculator keypad.
fn arithmetic_pad(tree: &Tree) -> bool {
    tree.app.bundle_id.as_deref() == Some(CALCULATOR)
        && !tree.elements.iter().any(|e| e.kind.is_field())
        && PAD
            .keys
            .iter()
            .filter(|(key, _)| key.as_str() != "clear")
            .all(|(_, names)| only(tree, names).is_some())
}

/// Only the fixed arithmetic keys can be reused as targets.
pub(crate) fn calculator_key(tree: &Tree, element: &Element) -> bool {
    KEYS.contains(&element.kind.into())
        && element.value.is_none()
        && element.withheld.is_empty()
        && arithmetic_pad(tree)
        && PAD
            .keys
            .iter()
            .any(|(key, names)| key != "clear" && is_called(element, names))
}

/// C can turn into AC without a listener event. Never reuse its location,
/// even when the app's display name or the rest of the keypad is unfamiliar.
pub(crate) fn calculator_clear(tree: &Tree, element: &Element) -> bool {
    tree.app.bundle_id.as_deref() == Some(CALCULATOR) && is_called(element, &PAD.keys["clear"])
}

/// Only a fresh, unambiguous reading can dispense with the second scan.
pub(crate) fn can_clear_once(tree: &Tree, element: &Element) -> bool {
    calculator_clear(tree, element)
        && matches!(tree.app.name.as_deref(), Some("계산기" | "Calculator"))
        && element.value.as_deref().is_none_or(str::is_empty)
        && element.value_status != crate::control::tree::ValueStatus::Withheld
        && element.withheld.is_empty()
        && only(tree, &PAD.keys["clear"]).is_some_and(|key| key.id == element.id)
        && (arithmetic_pad(tree) || localized_clear_pad(tree, element))
        && super::choices::dangers(tree).1.is_empty()
}

// A fresh Clear key needs no mapping from operator symbols to spoken
// names. Keep the stricter full mapping for buttons and reusable keys.
fn localized_clear_pad(tree: &Tree, element: &Element) -> bool {
    element.kind == crate::control::tree::Kind::Key
        && !tree.elements.iter().any(|e| e.kind.is_field())
        && ('0'..='9').all(|digit| only(tree, &PAD.keys[&digit.to_string()]).is_some())
}

/// The mode key and Clear can occur alongside the arithmetic keys, but
/// must not themselves become reusable targets.
pub(crate) fn calculator_extra(tree: &Tree, element: &Element) -> bool {
    element.value.is_none()
        && element.withheld.is_empty()
        && arithmetic_pad(tree)
        && (matches!(
            element.name.as_deref(),
            Some("Calculator" | "계산기" | "Delete" | "삭제")
        ) || is_called(element, &PAD.keys["clear"]))
}

/// For unqualified CLI taps only. Never turn a missing digit or a word
/// such as "clear" into a different action.
pub(super) fn operator<'a>(tree: &'a Tree, symbol: &str) -> Option<&'a Element> {
    if !matches!(symbol, "+" | "-" | "*" | "/" | "%" | "." | "=") || !arithmetic_pad(tree) {
        return None;
    }
    only(tree, PAD.keys.get(symbol)?)
}

/// Keys that belong together, by the names that they may have.
#[derive(Clone, Serialize, Deserialize)]
pub struct Row {
    /// A bundle ID.
    pub app: String,
    /// The direction of a preceding clear in this run.
    #[serde(default)]
    pub orientation: Option<crate::control::tree::Orientation>,
    /// Each one has to be there exactly once, or none is pressed.
    pub keys: Vec<Vec<String>>,
    /// What to press, by the place in `keys`.
    pub presses: Vec<usize>,
    /// What the first one has to be called before it is pressed.
    pub first: Vec<String>,
}

impl Row {
    /// Only the keys of Calculator stay where they are, and undo nothing for good.
    pub fn is_allowed(&self) -> bool {
        self.app == CALCULATOR
    }

    /// The elements to press. The reason is not for callers, who have to look themselves.
    pub fn find(&self, tree: &Tree, when: When) -> Result<Vec<String>, String> {
        if tree.app.bundle_id.as_deref() != Some(&*self.app) {
            return Err("this is another app".into());
        }
        if self.orientation.is_some() && tree.screen.orientation != self.orientation {
            return Err("the screen turned".into());
        }
        let keys = self.keys.iter().map(|names| only(tree, names));
        let keys = keys.collect::<Option<Vec<_>>>();
        let keys = keys.ok_or("not every key is there once")?;
        let pressed = self.presses.iter().map(|key| keys.get(*key).copied());
        let pressed = pressed.collect::<Option<Vec<_>>>();
        let pressed = pressed.ok_or("there is no such key")?;
        let is_ready = pressed
            .first()
            .is_some_and(|key| is_called(key, &self.first));
        if when == When::Before && !is_ready {
            return Err("the first key has another name".into());
        }
        Ok(pressed.iter().map(|key| key.id.clone()).collect())
    }
}

fn is_called(element: &Element, names: &[String]) -> bool {
    element
        .name
        .as_ref()
        .is_some_and(|name| names.contains(name))
}

fn only<'a>(tree: &'a Tree, names: &[String]) -> Option<&'a Element> {
    let is_key = |e: &&Element| KEYS.contains(&e.kind.into()) && is_called(e, names);
    let mut all = tree.elements.iter().filter(is_key);
    all.next()
        .filter(|key| key.enabled != Some(false) && all.next().is_none())
}
