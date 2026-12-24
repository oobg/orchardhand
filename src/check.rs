//! Accessibility checks on one screen that has already been read.
//!
//! The input is the `ohand.tree` JSON of `docs/spec/screen-tree-format.md`, so
//! this never talks to an iPhone. What the tree does not say is not judged, and
//! the report says so.

mod english;

use std::{collections::BTreeMap, fmt::Write};

use serde::{Deserialize, Serialize};

use crate::serve::state::is_bundle_id;

/// The version of the report. It changes when a field changes its meaning.
pub const VERSION: u32 = 1;
/// Apple's minimum size for a control on iPhone, in points.
pub const MINIMUM: f64 = 28.0;
/// Apple's default size for a control on iPhone, in points.
pub const RECOMMENDED: f64 = 44.0;
/// Characters of a name that the plain text shows.
const LONGEST_NAME: usize = 200;

/// Checks a screen.
///
/// `protected` are the bundle IDs of the apps that the owner protects. Upper and
/// lower case count as the same. The caller has to fill in `app.bundle_id`:
/// without it the app could be a protected one, so nothing is checked.
pub fn check<I>(tree: &str, protected: I) -> Result<Report, Refusal>
where
    I: IntoIterator<Item: AsRef<str>>,
{
    let head: Head = serde_json::from_str(tree).map_err(|_| Refusal::BadTree)?;
    if head.format != "ohand.tree" || head.version != 1 {
        return Err(Refusal::UnknownFormat);
    }
    if let Some(error) = head.error {
        return Err(Refusal::NotRead(error.code));
    }
    let id = head
        .app
        .and_then(|app| app.bundle_id)
        .filter(|id| is_bundle_id(id))
        .ok_or(Refusal::AppUnknown)?;
    if protected
        .into_iter()
        .any(|p| p.as_ref().eq_ignore_ascii_case(&id))
    {
        return Err(Refusal::Protected);
    }
    let tree: Tree = serde_json::from_str(tree).map_err(|_| Refusal::BadTree)?;
    if !tree.elements.iter().all(|e| is_ref(&e.id)) {
        return Err(Refusal::BadTree);
    }
    Ok(Report::of(tree))
}

/// Why a screen was not checked at all.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    /// The owner protects the app.
    Protected,
    /// The tree does not say which app it shows, or not with a usable bundle ID.
    AppUnknown,
    /// The screen could not be read. Holds the code from the tree.
    NotRead(String),
    /// Not an `ohand.tree`, or a version that is not known here.
    UnknownFormat,
    /// The tree is broken.
    BadTree,
}

impl Refusal {
    pub fn code(&self) -> &str {
        match self {
            Self::Protected => "protected",
            Self::AppUnknown => "app_unknown",
            Self::NotRead(code) => code,
            Self::UnknownFormat => "unknown_format",
            Self::BadTree => "bad_tree",
        }
    }

    pub fn plain(&self, language: Language) -> String {
        match language {
            Language::English => english::refusal(self),
        }
    }

    pub fn json(&self) -> String {
        visible_json(&serde_json::json!({
            "format": "ohand.check",
            "version": VERSION,
            "error": { "code": self.code(), "message": self.plain(Language::English) },
        }))
    }
}

/// The language of the plain text. Names from the screen are never translated.
///
/// Another language is one more file next to `english.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Language {
    #[default]
    English,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    format: &'static str,
    version: u32,
    pub screen_id: String,
    pub captured_at: String,
    pub app: App,
    /// Whether the whole screen arrived. If not, nothing on it was judged.
    pub complete: bool,
    pub elements: usize,
    /// The most serious first, then in the order of the screen.
    pub findings: Vec<Finding>,
    pub not_judged: Vec<NotJudged>,
    /// What no tree can show.
    pub not_checked: [Unchecked; 4],
    /// Passed on from the tree.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub name: Option<String>,
    pub bundle_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub level: Level,
    pub rule: Rule,
    /// More than one only for [`Rule::SameName`].
    pub elements: Vec<Found>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Probably a problem.
    Problem,
    /// Can be fine. A person has to judge it.
    Confirm,
    /// Works, but is not what Apple recommends.
    Advice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    NoName,
    SmallTarget,
    SameName,
}

/// An element in a finding. Its value is left out on purpose.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    #[serde(rename = "ref")]
    pub id: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// Left out for a field that may hold a password, and for every element that
    /// shares its name with one.
    pub name: Option<String>,
    /// In points, to one decimal.
    pub size: Option<Size>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotJudged {
    pub why: Why,
    /// Empty when it is about the whole screen.
    pub elements: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Part of the screen did not arrive.
    ScreenIncomplete,
    /// It is not known if the element can be tapped.
    TypeUnknown,
    /// The iPhone sent no name, which is not the same as an empty one. Or it is a
    /// field with an empty name: a search field on a real iPhone had only a value.
    NameUnknown,
    /// No position, or an empty one.
    SizeUnknown,
    /// Keys are not measured, because most belong to the keyboard of iOS.
    KeySize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unchecked {
    Contrast,
    CutOffText,
    PicturesWithoutDescription,
    ElementsMissingFromTree,
}

/// The types of the tree. One that is not known here counts as unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Kind {
    Switch,
    SearchField,
    Link,
    Key,
    Button,
    Heading,
    Text,
    TextField,
    PasswordField,
    Image,
    Slider,
    Tab,
    #[serde(other)]
    Unknown,
}

impl Kind {
    fn takes_taps(self) -> bool {
        !matches!(
            self,
            Self::Heading | Self::Text | Self::Image | Self::Unknown
        )
    }

    fn is_field(self) -> bool {
        matches!(
            self,
            Self::SearchField | Self::TextField | Self::PasswordField
        )
    }
}

impl Report {
    fn of(tree: Tree) -> Self {
        // An app without elements is a reading that failed, not an empty screen.
        let complete = tree.complete && tree.missing.is_empty() && !tree.elements.is_empty();
        let (findings, not_judged) = if complete {
            judge(&tree.elements)
        } else {
            let whole = NotJudged {
                why: Why::ScreenIncomplete,
                elements: Vec::new(),
            };
            (Vec::new(), vec![whole])
        };
        Self {
            format: "ohand.check",
            version: VERSION,
            screen_id: tree.screen_id,
            captured_at: tree.captured_at,
            app: tree.app,
            complete,
            elements: tree.elements.len(),
            findings,
            not_judged,
            not_checked: [
                Unchecked::Contrast,
                Unchecked::CutOffText,
                Unchecked::PicturesWithoutDescription,
                Unchecked::ElementsMissingFromTree,
            ],
            warnings: tree.warnings,
        }
    }

    pub fn count(&self, level: Level) -> usize {
        self.findings.iter().filter(|f| f.level == level).count()
    }

    /// One thing per line, the result first. For a screen reader.
    pub fn plain(&self, language: Language) -> String {
        match language {
            Language::English => english::report(self),
        }
    }

    /// For programs. Use this and not `serde_json`, which leaves invisible
    /// characters as they are.
    pub fn json(&self) -> String {
        visible_json(self)
    }
}

fn judge(elements: &[Element]) -> (Vec<Finding>, Vec<NotJudged>) {
    let mut findings = Vec::new();
    let mut open: BTreeMap<Why, Vec<String>> = BTreeMap::new();
    let mut names: Vec<(&str, Vec<&Element>)> = Vec::new();

    for element in elements {
        let mut skip = |why| open.entry(why).or_default().push(element.id.clone());
        if element.kind == Kind::Unknown {
            skip(Why::TypeUnknown);
        }
        if !element.kind.takes_taps() {
            continue;
        }

        match element.name.as_deref().map(str::trim) {
            None => skip(Why::NameUnknown),
            Some("") if element.kind.is_field() => skip(Why::NameUnknown),
            Some("") => findings.push(Finding::one(Level::Problem, Rule::NoName, element)),
            Some(name) => match names.iter_mut().find(|(known, _)| *known == name) {
                Some((_, same)) => same.push(element),
                None => names.push((name, vec![element])),
            },
        }

        match element.size() {
            _ if element.kind == Kind::Key => skip(Why::KeySize),
            None => skip(Why::SizeUnknown),
            Some(size) => {
                let side = size.width.min(size.height);
                let level = if side < MINIMUM {
                    Some(Level::Problem)
                } else if side < RECOMMENDED {
                    Some(Level::Advice)
                } else {
                    None
                };
                if let Some(level) = level {
                    findings.push(Finding::one(level, Rule::SmallTarget, element));
                }
            }
        }
    }

    findings.extend(
        names
            .into_iter()
            .filter(|(_, same)| same.len() > 1)
            .map(|(_, same)| Finding {
                level: Level::Confirm,
                rule: Rule::SameName,
                elements: same.into_iter().map(Element::found).collect(),
            }),
    );
    // An app can put what was typed into the name of a password field.
    let secret: Vec<_> = elements
        .iter()
        .filter(|e| e.may_be_password())
        .filter_map(|e| e.name.as_deref().map(str::trim))
        .filter(|name| !name.is_empty())
        .collect();
    for found in findings.iter_mut().flat_map(|f| &mut f.elements) {
        found.name = found
            .name
            .take()
            .filter(|name| found.kind != Kind::PasswordField && !secret.contains(&name.trim()));
    }
    findings.sort_by_key(|f| f.level);
    let open = open
        .into_iter()
        .map(|(why, elements)| NotJudged { why, elements })
        .collect();
    (findings, open)
}

impl Finding {
    fn one(level: Level, rule: Rule, element: &Element) -> Self {
        Self {
            level,
            rule,
            elements: vec![element.found()],
        }
    }
}

/// Read before anything else, so that a protected app is refused first.
#[derive(Deserialize)]
struct Head {
    format: String,
    version: u32,
    error: Option<TreeError>,
    app: Option<App>,
}

#[derive(Deserialize)]
struct TreeError {
    code: String,
}

#[derive(Deserialize)]
struct Tree {
    screen_id: String,
    captured_at: String,
    complete: bool,
    missing: Vec<String>,
    warnings: Vec<String>,
    app: App,
    elements: Vec<Element>,
}

/// Leaves out `value` and `identifier`, which can hold what a person typed. A
/// value that is never read cannot end up in a report.
#[derive(Deserialize)]
struct Element {
    #[serde(rename = "ref")]
    id: String,
    #[serde(rename = "type")]
    kind: Kind,
    name: Option<String>,
    value_status: Option<String>,
    frame: Option<Frame>,
}

#[derive(Deserialize)]
struct Frame {
    width: f64,
    height: f64,
}

impl Element {
    /// The tree withholds a value that may be a password, whatever the type.
    fn may_be_password(&self) -> bool {
        self.kind == Kind::PasswordField || self.value_status.as_deref() == Some("withheld")
    }

    fn size(&self) -> Option<Size> {
        let tenths = |points: f64| (points * 10.0).round() / 10.0;
        let frame = self.frame.as_ref()?;
        let size = Size {
            width: tenths(frame.width),
            height: tenths(frame.height),
        };
        (size.width > 0.0 && size.height > 0.0).then_some(size)
    }

    fn found(&self) -> Found {
        Found {
            id: self.id.clone(),
            kind: self.kind,
            name: self.name.clone(),
            size: self.size(),
        }
    }
}

fn is_ref(id: &str) -> bool {
    id.strip_prefix('e').is_some_and(|n| {
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Characters that a reader cannot see, or that move the text around them.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            // Zero-width space and byte order mark.
            '\u{200b}' | '\u{feff}'
            // Reading direction.
            | '\u{61c}' | '\u{200e}' | '\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            // Line separators.
            | '\u{2028}' | '\u{2029}'
            // Tags.
            | '\u{e0000}'..='\u{e007f}'
        )
}

/// JSON on one line, with hidden characters as `\u` escapes. They only occur
/// inside strings, where an escape means the same.
fn visible_json(value: &impl Serialize) -> String {
    let json = serde_json::to_string(value).expect("plain data always becomes JSON");
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if is_hidden(c) {
            for unit in c.encode_utf16(&mut [0; 2]) {
                let _ = write!(out, "\\u{unit:04x}");
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A name in quotes on one line, so that text from an app cannot look like
/// another line of the report.
fn quoted(name: &str) -> String {
    let mut out = String::from("\"");
    for c in name.chars().take(LONGEST_NAME) {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            c if is_hidden(c) => out.extend(c.escape_unicode()),
            c => out.push(c),
        }
    }
    out.push('"');
    let more = name.chars().count().saturating_sub(LONGEST_NAME);
    if more > 0 {
        let _ = write!(out, "…(+{more})");
    }
    out
}
