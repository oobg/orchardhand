//! The sections of a screen, so that nobody has to read every element.
//!
//! An iPhone sends one flat list. Only two things in it tell for sure where something
//! begins: a heading, and the keys of a keyboard while a field has the cursor. So lists,
//! tabs and dialogs are not named here, and nothing is left out without saying so.

use std::{collections::BTreeMap, fmt::Write as _, ops::Range};

use serde::{Deserialize, Serialize};

use super::{NOTE, visible};
use crate::control::tree::{Element, Kind, Tree};

/// What comes before the first heading.
const START: &str = "start";
const KEYBOARD: &str = "keyboard";
/// Fewer could be a few keys that an app drew itself.
const KEYS: usize = 20;

/// How much of a screen somebody wants to read.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    #[default]
    All,
    /// One line for each section.
    Outline,
    /// The section with this name, or all of them if several have it.
    Section(String),
}

struct Section<'a> {
    name: &'a str,
    /// Named by the app, and not here.
    is_heading: bool,
    elements: Range<usize>,
}

/// Why there is no such section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoSection {
    /// The whole screen arrived, and no section has the name.
    Unknown,
    /// A part of the screen did not arrive, so it may be there.
    Incomplete,
}

pub fn part(tree: &Tree, part: &Part) -> Result<String, NoSection> {
    let short = tree.short();
    let mut above: Vec<&str> = short.lines().collect();
    // Every element is one line, whatever its name.
    let elements = above.split_off(above.len() - tree.elements.len());
    let sections = sections(&tree.elements);
    let mut out = above.join("\n") + "\n";
    match part {
        Part::All => return Ok(super::text(tree)),
        Part::Outline => {
            let _ = writeln!(out, "sections: {}", sections.len());
            for section in &sections {
                let _ = writeln!(out, "{}", section.line(tree));
            }
        }
        Part::Section(name) => {
            let mut found = sections.iter().filter(|s| s.is_called(name)).peekable();
            if found.peek().is_none() {
                return Err(if tree.missing.contains(&"elements") {
                    NoSection::Incomplete
                } else {
                    NoSection::Unknown
                });
            }
            for section in found {
                let _ = writeln!(out, "section {}", section.line(tree));
                for line in &elements[section.elements.clone()] {
                    out += line;
                    out.push('\n');
                }
            }
        }
    }
    Ok(format!("{NOTE}\n{}", visible(&out)))
}

/// Together they hold every element once, in the same order.
fn sections(elements: &[Element]) -> Vec<Section<'_>> {
    let keyboard = keyboard(elements);
    let mut sections: Vec<Section<'_>> = Vec::new();
    for (i, element) in elements.iter().enumerate() {
        let is_inside = keyboard.contains(&i);
        let begins = if is_inside {
            (i == keyboard.start).then_some((KEYBOARD, false))
        } else if element.kind == Kind::Heading {
            Some((element.name.as_deref().unwrap_or_default(), true))
        } else if i == 0 {
            Some((START, false))
        } else if i == keyboard.end {
            // What belongs to it cannot be known.
            Some(("after the keyboard", false))
        } else {
            None
        };
        match (begins, sections.last_mut()) {
            (None, Some(last)) => last.elements.end = i + 1,
            (begins, _) => {
                let (name, is_heading) = begins.unwrap_or((START, false));
                sections.push(Section {
                    name,
                    is_heading,
                    elements: i..i + 1,
                });
            }
        }
    }
    sections
}

/// From its first to its last key. The digits of Calculator are keys too, but no field
/// has the cursor there.
fn keyboard(elements: &[Element]) -> Range<usize> {
    let is_key = |e: &Element| e.kind == Kind::Key;
    let has_cursor = elements.iter().any(|e| e.focused == Some(true));
    let count = elements.iter().filter(|e| is_key(e)).count();
    let first = elements.iter().position(is_key).unwrap_or_default();
    let last = elements.iter().rposition(is_key).unwrap_or_default();
    let keys = first..last + 1;
    // Between the keys are only buttons such as shift. Anything else, and it is not
    // clear what this is.
    let is_one = elements
        .get(keys.clone())
        .is_some_and(|keys| keys.iter().all(|e| is_key(e) || e.kind == Kind::Button));
    if has_cursor && count >= KEYS && is_one {
        keys
    } else {
        0..0
    }
}

impl Section<'_> {
    fn is_called(&self, name: &str) -> bool {
        self.name == name || (self.is_heading && super::written(self.name) == name)
    }

    /// Its name, and how many elements of which kind it has.
    fn line(&self, tree: &Tree) -> String {
        let elements = &tree.elements[self.elements.clone()];
        let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
        for element in elements {
            let kind = serde_json::to_value(element.kind).unwrap_or_default();
            *kinds
                .entry(kind.as_str().unwrap_or("unknown").into())
                .or_default() += 1;
        }
        let kinds: Vec<_> = kinds
            .iter()
            .map(|(kind, n)| format!("{n} {kind}"))
            .collect();
        let is_withheld = elements
            .first()
            .is_some_and(|e| e.withheld.contains(&"name"));
        let name = if self.is_heading && is_withheld {
            "\"\" name=withheld".into()
        } else if self.is_heading {
            serde_json::Value::from(self.name).to_string()
        } else {
            self.name.into()
        };
        format!(
            "{name}: {} of {} elements ({}), from {} to {}",
            elements.len(),
            tree.elements.len(),
            kinds.join(", "),
            elements.first().map_or("", |e| &e.id),
            elements.last().map_or("", |e| &e.id),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{
        Control, Limits,
        tree::{RawElement, RawTree, Read},
    };

    const HEADING: u64 = 1 << 16;
    const BUTTON: u64 = 1;
    const KEY: u64 = 1 << 5;
    const FIELD: u64 = 1 << 18;
    const FOCUSED: u64 = 1 << 21;

    async fn tree(elements: &[(&str, u64)]) -> Tree {
        let phone = crate::fake::Fake::default();
        let element = |(name, traits): &(&str, u64)| RawElement {
            name: Some((*name).into()),
            traits: Some(*traits),
            ..RawElement::default()
        };
        phone.shows(RawTree {
            app_name: Some("Notes".into()),
            elements: elements.iter().map(element).collect(),
            has_ended: true,
            ..RawTree::default()
        });
        let control = Control::start(phone, Limits::default());
        control.read_tree(Read::default()).await.unwrap()
    }

    fn lines(text: &str) -> Vec<&str> {
        // The note and the line about the screen.
        text.lines().skip(2).collect()
    }

    fn section(name: &str) -> Part {
        Part::Section(name.into())
    }

    /// 26 letters with shift between them.
    fn keyboard() -> Vec<(&'static str, u64)> {
        let mut keys = vec![("a", KEY); 19];
        keys.push(("shift", BUTTON));
        keys.extend([("b", KEY); 7]);
        keys
    }

    #[tokio::test]
    async fn headings_begin_sections_and_no_element_is_lost() {
        let screen = [
            ("Back", BUTTON),
            ("Wi-Fi", HEADING),
            ("Home", BUTTON),
            ("Work", BUTTON),
            ("Pay\u{200b}\n", HEADING),
            ("Other", HEADING),
            ("Wi-Fi", HEADING),
            ("More", BUTTON),
        ];
        let tree = tree(&screen).await;
        let outline = part(&tree, &Part::Outline).unwrap();
        assert!(outline.starts_with(NOTE), "{outline}");
        assert_eq!(
            lines(&outline),
            [
                "sections: 5",
                "start: 1 of 8 elements (1 button), from e1 to e1",
                "\"Wi-Fi\": 3 of 8 elements (2 button, 1 heading), from e2 to e4",
                "\"Pay\\u200b\\n\": 1 of 8 elements (1 heading), from e5 to e5",
                "\"Other\": 1 of 8 elements (1 heading), from e6 to e6",
                "\"Wi-Fi\": 2 of 8 elements (1 button, 1 heading), from e7 to e8",
            ]
        );
        // Both, with the same numbers as in the whole list.
        let wifi = part(&tree, &section("Wi-Fi")).unwrap();
        let whole = part(&tree, &Part::All).unwrap();
        let shown: Vec<_> = lines(&wifi)
            .into_iter()
            .filter(|l| l.starts_with('['))
            .collect();
        let all = lines(&whole);
        assert_eq!(shown, [all[1], all[2], all[3], all[6], all[7]]);
        assert_eq!(
            lines(&wifi).len(),
            7,
            "each one says how much it has: {wifi}"
        );
        // Like in the outline, or like the app wrote it.
        for name in ["Pay\\u200b\\n", "Pay\u{200b}\n"] {
            assert_eq!(lines(&part(&tree, &section(name)).unwrap()).len(), 2);
        }
        for name in ["wi-fi", "keyboard", ""] {
            assert_eq!(
                part(&tree, &section(name)),
                Err(NoSection::Unknown),
                "{name}"
            );
        }
        let empty = self::tree(&[]).await;
        assert_eq!(
            lines(&part(&empty, &Part::Outline).unwrap()),
            ["sections: 0"]
        );
    }

    #[tokio::test]
    async fn a_heading_without_its_name_says_why() {
        let phone = crate::fake::Fake::default();
        let element = |name: Option<&str>, value: Option<&str>, traits| RawElement {
            name: name.map(Into::into),
            value: value.map(Into::into),
            traits: Some(traits),
            ..RawElement::default()
        };
        phone.shows(RawTree {
            elements: vec![
                element(Some("Password"), Some("hunter22"), 1 << 24 | FIELD),
                element(Some("Is it hunter22?"), None, HEADING),
                element(None, None, HEADING),
            ],
            has_ended: true,
            ..RawTree::default()
        });
        let control = Control::start(phone, Limits::default());
        let tree = control.read_tree(Read::default()).await.unwrap();
        let outline = part(&tree, &Part::Outline).unwrap();
        let lines = &lines(&outline)[2..];
        assert!(
            lines[0].starts_with("\"\" name=withheld: 1 of 3"),
            "{outline}"
        );
        assert!(lines[1].starts_with("\"\": 1 of 3"), "{outline}");
    }

    #[tokio::test]
    async fn only_what_is_surely_a_keyboard_is_called_one() {
        let has_one = async |screen: &[(&str, u64)]| {
            let tree = tree(screen).await;
            part(&tree, &section(KEYBOARD)).is_ok()
        };
        let chat = [
            &[("Chat", HEADING), ("Text", FIELD | FOCUSED)][..],
            &keyboard(),
        ]
        .concat();
        assert!(has_one(&chat).await);
        let outline = part(&tree(&chat).await, &Part::Outline).unwrap();
        assert!(outline.contains("keyboard: 27 of 29 elements (1 button, 26 key), from e3 to e29"));

        // The keys of a calculator, and a few keys below a field.
        let calculator = [&[("Total", HEADING)][..], &keyboard()].concat();
        assert!(!has_one(&calculator).await);
        assert!(!has_one(&[("Text", FIELD | FOCUSED), ("1", KEY), ("2", KEY)]).await);
        // Something else between the keys.
        let mut mixed = chat.clone();
        mixed.insert(10, ("Really send?", 1 << 6));
        assert!(!has_one(&mixed).await);
        // What comes after it stays a section of its own.
        let mut more = chat;
        more.push(("Allow", 1 << 6));
        let outline = part(&tree(&more).await, &Part::Outline).unwrap();
        assert!(
            outline.contains("after the keyboard: 1 of 30 elements"),
            "{outline}"
        );
    }
}
