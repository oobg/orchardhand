//! The sections of a screen, so that nobody has to read every element.
//!
//! An iPhone sends one flat list. Only two things in it tell for sure where something
//! begins: a heading, and the keys of a keyboard while a field has the cursor. So lists,
//! tabs and dialogs are not named here, and nothing is left out without saying so.

use std::{collections::BTreeMap, fmt::Write as _, ops::Range};

use serde::{Deserialize, Serialize};

use super::{Language, NOTE, summary::summary, visible};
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
    /// What it is and what can be done there, in a few sentences.
    Summary(Language),
}

/// The last line, instead of an outline that would save nothing.
const WHOLE: &str = "(this is the whole screen: its sections would not be shorter to read)\n";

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

#[derive(Debug, Clone, Copy)]
struct Form {
    /// Also how large each element is, after its place.
    sizes: bool,
    /// The number of each element, such as `[e5]`. No tool of an agent takes one.
    numbers: bool,
}

/// `sizes`: also say how large each element is, after its place.
pub fn part(tree: &Tree, part: &Part, sizes: bool) -> Result<String, NoSection> {
    let numbers = true;
    write_part(tree, part, Form { sizes, numbers })
}

/// The same without the numbers of the elements.
pub fn part_for_agent(tree: &Tree, part: &Part, sizes: bool) -> Result<String, NoSection> {
    let numbers = false;
    write_part(tree, part, Form { sizes, numbers })
}

/// Like [`super::text`], without the numbers of the elements.
pub fn text_for_agent(tree: &Tree) -> String {
    let (sizes, numbers) = (false, false);
    Page::of(tree, Form { sizes, numbers }).whole()
}

fn write_part(tree: &Tree, part: &Part, form: Form) -> Result<String, NoSection> {
    let whole = || Page::of(tree, form).whole();
    Ok(match part {
        Part::All => whole(),
        Part::Summary(language) => summary(tree, *language),
        Part::Outline => outline(tree, form).unwrap_or_else(|| whole() + WHOLE),
        Part::Section(name) => {
            let sections = sections(&tree.elements);
            let found: Vec<_> = sections.iter().filter(|s| s.is_called(name)).collect();
            if found.is_empty() {
                return Err(if tree.missing.contains(&"elements") {
                    NoSection::Incomplete
                } else {
                    NoSection::Unknown
                });
            }
            Page::of(tree, form).with(&found)
        }
    })
}

/// `None` when even the shortest section after it would make it as long as the whole
/// screen, so that it could save nothing.
fn outline(tree: &Tree, form: Form) -> Option<String> {
    let page = Page::of(
        tree,
        Form {
            sizes: false,
            ..form
        },
    );
    let sections = sections(&tree.elements);
    let outline = page.outline(&sections);
    let count = |text: &str| text.chars().count();
    let shortest = sections.iter().map(|s| count(&page.with(&[s]))).min()?;
    (count(&outline) + shortest < count(&page.whole())).then_some(outline)
}

/// The lines of the whole screen.
struct Page<'a> {
    tree: &'a Tree,
    above: String,
    /// Every element is one line, whatever its name.
    elements: Vec<String>,
    form: Form,
}

impl<'a> Page<'a> {
    fn of(tree: &'a Tree, form: Form) -> Self {
        let short = tree.short();
        let mut above: Vec<String> = short.lines().map(Into::into).collect();
        let mut elements = above.split_off(above.len() - tree.elements.len());
        for (line, element) in elements.iter_mut().zip(&tree.elements) {
            if let Some(frame) = element.frame.filter(|_| form.sizes) {
                let _ = write!(line, " {:.0}x{:.0}", frame.width, frame.height);
            }
            let number = format!("[{}] ", element.id);
            if !form.numbers && line.starts_with(&number) {
                line.drain(..number.len());
            }
        }
        Self {
            tree,
            above: above.join("\n") + "\n",
            elements,
            form,
        }
    }

    fn whole(&self) -> String {
        let mut text = self.above.clone();
        for line in &self.elements {
            text += line;
            text.push('\n');
        }
        format!("{NOTE}\n{}", visible(&text))
    }

    fn outline(&self, sections: &[Section<'_>]) -> String {
        let mut out = self.above.clone();
        let _ = writeln!(out, "sections: {}", sections.len());
        for section in sections {
            let _ = writeln!(out, "{}", section.line(self.tree, self.form));
        }
        format!("{NOTE}\n{}", visible(&out))
    }

    fn with(&self, sections: &[&Section<'_>]) -> String {
        let mut out = self.above.clone();
        for section in sections {
            let _ = writeln!(out, "section {}", section.line(self.tree, self.form));
            for line in &self.elements[section.elements.clone()] {
                out += line;
                out.push('\n');
            }
        }
        format!("{NOTE}\n{}", visible(&out))
    }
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
pub(super) fn keyboard(elements: &[Element]) -> Range<usize> {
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
    fn line(&self, tree: &Tree, form: Form) -> String {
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
        let (count, all, kinds) = (elements.len(), tree.elements.len(), kinds.join(", "));
        let mut line = format!("{name}: {count} of {all} elements ({kinds})");
        if form.numbers {
            let id = |element: Option<&Element>| element.map_or(String::new(), |e| e.id.clone());
            let (first, last) = (id(elements.first()), id(elements.last()));
            let _ = write!(line, ", from {first} to {last}");
        }
        line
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

    #[tokio::test]
    async fn an_agent_gets_the_same_without_the_numbers() {
        let many = [
            ("Wi-Fi", HEADING),
            ("[e1] a, from e1 to e2", BUTTON),
            ("b", BUTTON),
        ];
        let mut all = many.to_vec();
        all.extend([("c", BUTTON); 30]);
        all.push(("Other", HEADING));
        all.extend([("d", BUTTON); 30]);
        let tree = tree(&all).await;
        for sizes in [false, true] {
            for which in [Part::All, Part::Outline, Part::Section("Wi-Fi".into())] {
                let person = part(&tree, &which, sizes).unwrap();
                let agent = part_for_agent(&tree, &which, sizes).unwrap();
                assert_eq!(without_numbers(&person), agent, "{which:?}");
                assert!(agent.len() < person.len());
            }
        }
        // What an app wrote stays.
        assert!(text_for_agent(&tree).contains("\nbutton \"[e1] a, from e1 to e2\""));
        assert_eq!(
            part(&tree, &Part::All, false).unwrap(),
            crate::elements::text(&tree)
        );
    }

    /// The text without what begins a line with a number, or ends it with two.
    fn without_numbers(text: &str) -> String {
        let number = regex::Regex::new(r"(?m)^\[e\d+\] |, from e\d+ to e\d+$").unwrap();
        number.replace_all(text, "").into_owned()
    }

    fn lines(text: &str) -> Vec<&str> {
        // The note and the line about the screen.
        text.lines().skip(2).collect()
    }

    fn section(name: &str) -> Part {
        Part::Section(name.into())
    }

    /// Whether or not it is worth it.
    fn listed(tree: &Tree) -> String {
        let (sizes, numbers) = (false, true);
        Page::of(tree, Form { sizes, numbers }).outline(&sections(&tree.elements))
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
        let outline = listed(&tree);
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
        let wifi = part(&tree, &section("Wi-Fi"), false).unwrap();
        let whole = part(&tree, &Part::All, false).unwrap();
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
            assert_eq!(lines(&part(&tree, &section(name), false).unwrap()).len(), 2);
        }
        for name in ["wi-fi", "keyboard", ""] {
            assert_eq!(
                part(&tree, &section(name), false),
                Err(NoSection::Unknown),
                "{name}"
            );
        }
        let empty = self::tree(&[]).await;
        assert_eq!(lines(&listed(&empty)), ["sections: 0"]);
    }

    #[tokio::test]
    async fn an_outline_that_saves_nothing_is_the_whole_screen() {
        let row = ("A row with a name of some length", BUTTON);
        let screen = |rows| {
            [
                &[("One", HEADING)][..],
                &vec![row; rows],
                &[("Two", HEADING)],
            ]
            .concat()
        };
        let length = |text: &str| text.chars().count();
        let mut were_long = Vec::new();
        for rows in 0..20 {
            let tree = tree(&screen(rows)).await;
            let whole = part(&tree, &Part::All, false).unwrap();
            let outline = part(&tree, &Part::Outline, false).unwrap();
            let is_long = outline == listed(&tree);
            if is_long {
                let two = part(&tree, &section("Two"), false).unwrap();
                assert!(length(&outline) + length(&two) < length(&whole));
            } else {
                assert_eq!(outline, whole + WHOLE);
            }
            were_long.push(is_long);
        }
        assert!(!were_long[0] && were_long[19] && were_long.is_sorted());
        // One section is always the whole screen.
        let one = tree(&[row; 30]).await;
        assert!(part(&one, &Part::Outline, false).unwrap().ends_with(WHOLE));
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
        let outline = listed(&tree);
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
            part(&tree, &section(KEYBOARD), false).is_ok()
        };
        let chat = [
            &[("Chat", HEADING), ("Text", FIELD | FOCUSED)][..],
            &keyboard(),
        ]
        .concat();
        assert!(has_one(&chat).await);
        let outline = listed(&tree(&chat).await);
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
        let outline = listed(&tree(&more).await);
        assert!(
            outline.contains("after the keyboard: 1 of 30 elements"),
            "{outline}"
        );
    }
}
