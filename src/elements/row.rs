//! Finds the keys of a row that is pressed on one reading.

use serde::{Deserialize, Serialize};

use super::{Kind, choices::CALCULATOR};
use crate::control::{
    When,
    tree::{Element, Tree},
};

/// What a key can be on the screen.
pub const KEYS: [Kind; 2] = [Kind::Key, Kind::Button];

/// Keys that belong together, by the names that they may have.
#[derive(Clone, Serialize, Deserialize)]
pub struct Row {
    /// A bundle ID.
    pub app: String,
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
