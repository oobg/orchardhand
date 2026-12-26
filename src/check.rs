//! Accessibility checks on one screen that has already been read.
//!
//! The input is the `ohand.tree` JSON of `docs/spec/screen-tree-format.md`, so
//! this never talks to an iPhone. What the tree does not say is not judged, and
//! the report says so.

pub mod compare;
mod english;
mod share;
mod unclear;

pub use share::Format;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write,
};

use aho_corasick::AhoCorasick;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::serve::state::is_bundle_id;

const FORMAT: &str = "ohand.check";
/// The version of the report. It changes when a field changes its meaning.
pub const VERSION: u32 = 1;
/// Apple's minimum size for a control on iPhone, in points.
pub const MINIMUM: f64 = 28.0;
/// Apple's default size for a control on iPhone, in points.
pub const RECOMMENDED: f64 = 44.0;
/// An element has to be this much higher than the one before it, in points, to
/// count as a jump back up. Less is common within a row.
const JUMP: f64 = 44.0;
/// Seen on pictures in Safari. The screen tree still calls them `unknown`.
const PICTURE: u32 = 2;
/// The trait of what a person can turn up and down, such as a slider.
const ADJUSTABLE: u32 = 12;
/// More texts than this on a control are not its label, as on a page that can be tapped
/// anywhere.
const MOST_TEXTS: usize = 3;
/// Characters of a name that the plain text shows.
const LONGEST_NAME: usize = 200;
/// From this many characters on, a possible password is also looked for inside
/// other names, and other names inside of it. A shorter one would hide too many.
const FOUND_INSIDE: usize = 4;
/// Characters of a name that is compared with possible passwords. A longer one is
/// left out as if it had one.
const LONGEST_COMPARED: usize = 1000;
/// Bytes of all possible passwords together. With more, every name is left out.
const MOST_COMPARED: usize = 500_000;

/// Checks a screen.
///
/// `protected` are the bundle IDs of the apps that the owner protects. Upper and
/// lower case count as the same, and spaces around an ID do not count. An entry
/// that is no bundle ID could never match, so it is refused. The caller has to fill in `app.bundle_id`:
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
    let mut usable = true;
    for entry in protected {
        let entry = entry.as_ref().trim();
        if entry.eq_ignore_ascii_case(&id) {
            return Err(Refusal::Protected);
        }
        usable &= is_bundle_id(entry);
    }
    if !usable {
        return Err(Refusal::BadProtectedList);
    }
    let mut tree: Tree = serde_json::from_str(tree).map_err(|_| Refusal::BadTree)?;
    for element in &mut tree.elements {
        if element.kind == Kind::Unknown && element.raw.bits.contains(&PICTURE) {
            element.kind = Kind::Image;
        }
    }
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
    /// An entry in the list of protected apps is not a bundle ID.
    BadProtectedList,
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
            Self::BadProtectedList => "bad_protected_list",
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
            "format": FORMAT,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    format: String,
    version: u32,
    pub screen_id: String,
    pub captured_at: String,
    pub app: App,
    /// Whether the whole screen arrived. If not, nothing on it was judged.
    pub complete: bool,
    /// What was looked for, so that a later version with more rules can be compared.
    pub rules: Vec<Rule>,
    pub elements: usize,
    /// In points, if the iPhone said it.
    pub screen: Option<Size>,
    /// How many of them can be tapped, such as buttons and fields. Only the reading
    /// order is judged for the others.
    pub controls: usize,
    /// How many pictures were judged. One inside of a button is read with it.
    #[serde(default)]
    pub pictures: usize,
    /// How many have a place in the reading order.
    pub placed: usize,
    /// The most serious first, then in the order of the screen.
    pub findings: Vec<Finding>,
    pub not_judged: Vec<NotJudged>,
    /// What no tree can show.
    pub not_checked: Vec<Unchecked>,
    /// Whether [`Report::without_names`] took the names out.
    pub names_left_out: bool,
    /// Passed on from the tree.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub name: Option<String>,
    pub bundle_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub level: Level,
    pub rule: Rule,
    /// One, or all with the same name. For [`Rule::ReadingOrder`] the element and
    /// then the one that comes just before it. For [`Rule::TextNotInName`] the control
    /// and then the text on it.
    pub elements: Vec<Found>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Probably a problem.
    Problem,
    /// Can be fine. A person has to judge it.
    Confirm,
    /// Works, but is not what Apple recommends.
    Advice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    NoName,
    SmallTarget,
    SameName,
    ReadingOrder,
    UnclearName,
    /// It may be there only for looks, which nobody but a person can tell.
    PictureWithoutName,
    /// The text on a control is not in its name, so somebody who says what they see to
    /// the iPhone does not reach it.
    TextNotInName,
    /// A switch or slider sent no value, so a screen reader cannot say how it is set.
    StateNotTold,
}

/// An element of the report. Its value is left out on purpose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    #[serde(rename = "ref")]
    pub id: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// Left out for a field that may hold a password, and for every element whose
    /// name contains the name of one or is part of it.
    pub name: Option<String>,
    /// In points, to one decimal.
    pub size: Option<Size>,
    /// Where to press, in whole points from the top left, like in `ohand screen`.
    /// Without a name, it tells where the element is.
    pub at: Option<Place>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotJudged {
    pub why: Why,
    /// Empty when it is about the whole screen.
    pub elements: Vec<Found>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Part of the screen did not arrive.
    ScreenIncomplete,
    /// It is not known if the element can be tapped.
    TypeUnknown,
    /// The iPhone sent no name, which is not the same as an empty one. Or it is a
    /// field with an empty name: a search field on a real iPhone had only a value.
    NameUnknown,
    /// The tree left the name out, because it has a hidden value in it.
    NameWithheld,
    /// No position, or an empty one.
    SizeUnknown,
    /// Keys are not measured, because most belong to the keyboard of iOS.
    KeySize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unchecked {
    Contrast,
    CutOffText,
    /// Only in reports from before [`Rule::PictureWithoutName`].
    PicturesWithoutDescription,
    UnmarkedPictures,
    /// Only names that say nothing are found, such as "button" or "ic_close". A wrong
    /// one that looks fine is not.
    MeaningOfNames,
    ElementsMissingFromTree,
    /// Such as a selected tab or a field with a mistake in it.
    StatesOnlyShown,
    /// When something opens over the screen.
    FocusOfPopups,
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
        let screen = tree.screen.and_then(|screen| screen.size());
        let (findings, not_judged) = if complete {
            judge(&tree.elements, screen)
        } else {
            let whole = NotJudged {
                why: Why::ScreenIncomplete,
                elements: Vec::new(),
            };
            (Vec::new(), vec![whole])
        };
        Self {
            format: FORMAT.into(),
            version: VERSION,
            screen_id: tree.screen_id,
            captured_at: tree.captured_at,
            app: tree.app,
            complete,
            rules: vec![
                Rule::NoName,
                Rule::SmallTarget,
                Rule::SameName,
                Rule::ReadingOrder,
                Rule::UnclearName,
                Rule::PictureWithoutName,
                Rule::TextNotInName,
                Rule::StateNotTold,
            ],
            elements: tree.elements.len(),
            screen,
            controls: tree.elements.iter().filter(|e| e.kind.takes_taps()).count(),
            pictures: if complete {
                pictures(&tree.elements).count()
            } else {
                0
            },
            placed: placed(&tree.elements, screen).count(),
            findings,
            not_judged,
            not_checked: vec![
                Unchecked::Contrast,
                Unchecked::CutOffText,
                Unchecked::UnmarkedPictures,
                Unchecked::MeaningOfNames,
                Unchecked::ElementsMissingFromTree,
                Unchecked::StatesOnlyShown,
                Unchecked::FocusOfPopups,
            ],
            names_left_out: false,
            warnings: tree.warnings,
        }
    }

    /// Takes out every name from the screen, because a button can be called like a
    /// message or a person. The name of the app stays.
    pub fn without_names(mut self) -> Self {
        let found = self.findings.iter_mut().flat_map(|f| &mut f.elements);
        for found in found.chain(self.not_judged.iter_mut().flat_map(|n| &mut n.elements)) {
            found.name = None;
        }
        self.names_left_out = true;
        self
    }

    /// How many elements at least one check could not judge.
    pub fn not_fully_judged(&self) -> usize {
        not_fully_judged(&self.not_judged)
    }

    /// Whether something could be read too late or too early. One element cannot.
    pub fn has_order(&self) -> bool {
        self.complete && self.placed > 1
    }

    /// How many elements no check could judge, apart from the reading order.
    pub fn not_judged_at_all(&self) -> usize {
        let of = |whys: &[Why]| {
            let open = self.not_judged.iter().filter(|n| whys.contains(&n.why));
            let open = open.flat_map(|n| &n.elements);
            open.map(|e| &e.id).collect::<HashSet<_>>()
        };
        let size = of(&[Why::SizeUnknown, Why::KeySize]);
        let name = of(&[Why::NameUnknown, Why::NameWithheld]);
        // Of a picture, only the name is judged.
        let pictures = self.not_judged.iter().flat_map(|n| &n.elements);
        let pictures = pictures.filter(|e| e.kind == Kind::Image);
        let pictures: HashSet<_> = pictures.map(|e| &e.id).collect();
        of(&[Why::TypeUnknown]).len() + pictures.len() + name.intersection(&size).count()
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

fn not_fully_judged(open: &[NotJudged]) -> usize {
    let open = open.iter().flat_map(|n| &n.elements);
    open.map(|e| &e.id).collect::<HashSet<_>>().len()
}

fn judge(elements: &[Element], screen: Option<Size>) -> (Vec<Finding>, Vec<NotJudged>) {
    let mut findings = Vec::new();
    let mut open: BTreeMap<Why, Vec<Found>> = BTreeMap::new();
    let mut names: Vec<Vec<&Element>> = Vec::new();
    let mut known: HashMap<&str, usize> = HashMap::new();

    for element in elements {
        let mut skip = |why| open.entry(why).or_default().push(element.found());
        if element.kind == Kind::Unknown {
            skip(Why::TypeUnknown);
        }
        if !element.kind.takes_taps() {
            continue;
        }

        match element.name().map(str::trim) {
            None if element.is_name_withheld() => skip(Why::NameWithheld),
            None => skip(Why::NameUnknown),
            Some(name) if is_blank(name) => {
                if element.kind.is_field() {
                    skip(Why::NameUnknown);
                } else {
                    findings.push(Finding::one(Level::Problem, Rule::NoName, element));
                }
            }
            Some(name) => {
                // Not even that much is said about what may be a password. Keys belong to iOS.
                let is_judged = element.kind != Kind::Key && !element.may_be_password();
                if is_judged && unclear::says_nothing(name) {
                    findings.push(Finding::one(Level::Confirm, Rule::UnclearName, element));
                }
                let at = *known.entry(name).or_insert(names.len());
                if at == names.len() {
                    names.push(Vec::new());
                }
                names[at].push(element);
            }
        }

        match element.size() {
            _ if element.kind == Kind::Key => skip(Why::KeySize),
            None => skip(Why::SizeUnknown),
            Some(size) => {
                let side = size.width.min(size.height);
                let level = if side < MINIMUM && element.kind == Kind::Link {
                    // One inside of a text is as high as its line, and that is fine.
                    Some(Level::Confirm)
                } else if side < MINIMUM {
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

    for picture in pictures(elements) {
        let mut skip = |why| open.entry(why).or_default().push(picture.found());
        let rule = match picture.name().map(str::trim) {
            None if picture.is_name_withheld() => {
                skip(Why::NameWithheld);
                continue;
            }
            None => {
                skip(Why::NameUnknown);
                continue;
            }
            Some(name) if is_blank(name) => Rule::PictureWithoutName,
            Some(name) if !picture.may_be_password() && unclear::says_nothing(name) => {
                Rule::UnclearName
            }
            Some(_) => continue,
        };
        findings.push(Finding::one(Level::Confirm, rule, picture));
    }

    findings.extend(texts_not_in_names(elements).map(|(control, text)| Finding {
        level: Level::Confirm,
        rule: Rule::TextNotInName,
        elements: vec![control.found(), text.found()],
    }));
    let silent = elements.iter().filter(|e| {
        let is_adjustable = e.kind == Kind::Slider || e.raw.bits.contains(&ADJUSTABLE);
        (e.kind == Kind::Switch || is_adjustable) && e.value_status.as_deref() == Some("absent")
    });
    findings.extend(silent.map(|e| Finding::one(Level::Confirm, Rule::StateNotTold, e)));
    findings.extend(jumps(elements, screen).map(|(element, before)| Finding {
        level: Level::Confirm,
        rule: Rule::ReadingOrder,
        elements: vec![element.found(), before.found()],
    }));
    findings.extend(
        names
            .into_iter()
            .filter(|same| same.len() > 1)
            .map(|same| Finding {
                level: Level::Confirm,
                rule: Rule::SameName,
                elements: same.into_iter().map(Element::found).collect(),
            }),
    );
    let secrets: Option<HashSet<_>> = elements
        .iter()
        .filter(|e| e.may_be_password() || e.is_name_withheld())
        .filter_map(|e| e.name.as_deref().map(comparable))
        .filter(|name| name.as_deref() != Some(""))
        .collect();
    let secrets = secrets.as_ref().and_then(Secrets::of);
    let found = findings.iter_mut().flat_map(|f| &mut f.elements);
    for found in found.chain(open.values_mut().flatten()) {
        found.name = found.name.take().filter(|name| {
            found.kind != Kind::PasswordField && secrets.as_ref().is_some_and(|s| !s.are_in(name))
        });
    }
    findings.sort_by_key(|f| f.level);
    let open = open
        .into_iter()
        .map(|(why, elements)| NotJudged { why, elements })
        .collect();
    (findings, open)
}

/// The pictures that a screen reader comes to on their own. The iPhone does not say what
/// belongs to what, so one that lies within a button counts as a part of it.
fn pictures(elements: &[Element]) -> impl Iterator<Item = &Element> {
    let controls: Vec<_> = elements
        .iter()
        .filter(|e| e.kind.takes_taps() && e.kind != Kind::Key && e.size().is_some())
        .filter_map(|e| e.frame.as_ref())
        .collect();
    let pictures = elements.iter().filter(|e| e.kind == Kind::Image);
    pictures.filter(move |picture| {
        let frame = picture.frame.as_ref();
        !frame.is_some_and(|frame| controls.iter().any(|control| frame.is_within(control)))
    })
}

/// Every control with a text on it that its name does not have. An app often sends no such
/// text, and then nothing is known.
fn texts_not_in_names(elements: &[Element]) -> impl Iterator<Item = (&Element, &Element)> {
    let is_control = |e: &&Element| {
        e.kind.takes_taps()
            && !e.kind.is_field()
            && !matches!(e.kind, Kind::Key | Kind::Slider)
            && e.size().is_some()
    };
    let lies_on = |e: &Element, control: &Element| match (&e.frame, &control.frame) {
        (Some(frame), Some(on)) => e.size().is_some() && frame.is_within(on),
        _ => false,
    };
    let controls: Vec<_> = elements.iter().filter(is_control).collect();
    let texts: Vec<_> = elements.iter().filter(|e| e.kind == Kind::Text).collect();
    let mut found = Vec::new();
    for &control in &controls {
        let Some(name) = control.name().filter(|name| !is_blank(name)) else {
            continue;
        };
        let mut others = controls
            .iter()
            .filter(|other| !std::ptr::eq(**other, control));
        if control.may_be_password() || others.any(|other| lies_on(other, control)) {
            continue;
        }
        let on_it: Vec<_> = texts.iter().filter(|text| lies_on(text, control)).collect();
        if on_it.len() > MOST_TEXTS {
            continue;
        }
        let name = comparable(name);
        let is_missing = |text: &&&&Element| {
            let shown = text.name().filter(|_| !text.may_be_password());
            // A number on a badge or a sign is no label.
            let shown = shown.filter(|s| s.chars().filter(|c| c.is_alphabetic()).count() > 1);
            match (&name, shown.and_then(comparable)) {
                (Some(name), Some(shown)) => !name.contains(&shown),
                _ => false,
            }
        };
        if let Some(text) = on_it.iter().find(is_missing) {
            found.push((control, **text));
        }
    }
    found.into_iter()
}

/// The elements that have a place in the reading order. A list goes on above and below
/// the screen, and what is there comes before or after everything else.
fn placed(elements: &[Element], screen: Option<Size>) -> impl Iterator<Item = (&Element, &Frame)> {
    let is_seen = move |frame: &Frame| {
        screen.is_none_or(|screen| {
            frame.x < screen.width
                && frame.y < screen.height
                && frame.x + frame.width > 0.0
                && frame.y + frame.height > 0.0
        })
    };
    elements
        .iter()
        .filter(|e| e.size().is_some())
        .filter_map(|e| Some((e, e.frame.as_ref()?)))
        .filter(move |(_, frame)| is_seen(frame))
}

/// Every element that comes after one further down, with that one. The iPhone sends
/// them in the order in which a screen reader goes through them.
fn jumps(elements: &[Element], screen: Option<Size>) -> impl Iterator<Item = (&Element, &Element)> {
    let is_rtl = |name: &str| {
        name.chars().any(|c| {
            matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}')
        })
    };
    let names = elements.iter().filter_map(Element::name);
    let named = names.clone().filter(|name| !is_blank(name)).count();
    let from_right = names.filter(|name| is_rtl(name)).count() * 2 > named;

    let placed: Vec<_> = placed(elements, screen).collect();
    let jumps: Vec<_> = placed
        .windows(2)
        .filter(|pair| {
            let (before, frame) = (pair[0].1, pair[1].1);
            let is_next_column = if from_right {
                frame.x + frame.width <= before.x
            } else {
                frame.x >= before.x + before.width
            };
            frame.y + frame.height <= before.y && before.y - frame.y >= JUMP && !is_next_column
        })
        .map(|pair| (pair[1].0, pair[0].0))
        .collect();
    jumps.into_iter()
}

/// The names of the elements that may hold a password. An app can put what was
/// typed into the name, and repeat it in the name of another element.
struct Secrets<'a> {
    whole: &'a HashSet<String>,
    /// To find a password inside another name.
    inside: AhoCorasick,
    /// Every end of every name, sorted, to find another name inside one of these.
    ends: Vec<&'a str>,
}

impl<'a> Secrets<'a> {
    /// `None` if there is too much to compare.
    fn of(whole: &'a HashSet<String>) -> Option<Self> {
        if whole.iter().map(String::len).sum::<usize>() > MOST_COMPARED {
            return None;
        }
        let long = whole.iter().filter(|name| is_telling(name));
        let inside = AhoCorasick::new(long).ok()?;
        let mut ends: Vec<_> = whole
            .iter()
            .flat_map(|name| name.char_indices().map(|(at, _)| &name[at..]))
            .collect();
        ends.sort_unstable();
        Some(Self {
            whole,
            inside,
            ends,
        })
    }

    fn are_in(&self, name: &str) -> bool {
        // A name that cannot be compared could hold one.
        let Some(name) = comparable(name) else {
            return !self.whole.is_empty();
        };
        self.whole.contains(&name)
            || self.inside.is_match(&name)
            || is_telling(&name) && {
                let at = self.ends.partition_point(|end| *end < name.as_str());
                self.ends.get(at).is_some_and(|end| end.starts_with(&name))
            }
    }
}

fn is_telling(name: &str) -> bool {
    name.chars().nth(FOUND_INSIDE - 1).is_some()
}

/// A name without what a reader may not notice: upper case, spaces, characters
/// that cannot be seen, and different ways to write the same character. `None` if
/// it is too long, before or after.
pub(crate) fn comparable(name: &str) -> Option<String> {
    let too_long = |text: &str| text.chars().nth(LONGEST_COMPARED).is_some();
    if too_long(name) {
        return None;
    }
    let is_seen = |c: &char| !c.is_whitespace() && !is_hidden(*c);
    let same: String = name
        .chars()
        .filter(is_seen)
        .nfkc()
        // Some characters turn into several with spaces between them.
        .filter(is_seen)
        .flat_map(char::to_lowercase)
        // One character can become 18.
        .take(LONGEST_COMPARED + 1)
        .collect();
    // The upper case of this letter is two letters.
    let same = same.replace('ß', "ss");
    (!too_long(&same)).then_some(same)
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
    screen: Option<Screen>,
    elements: Vec<Element>,
}

#[derive(Deserialize)]
struct Screen {
    width: Option<f64>,
    height: Option<f64>,
}

impl Screen {
    fn size(&self) -> Option<Size> {
        let (width, height) = (self.width?, self.height?);
        (width > 0.0 && height > 0.0).then_some(Size { width, height })
    }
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
    /// Missing in older trees.
    #[serde(default)]
    withheld: Vec<String>,
    frame: Option<Frame>,
    tap: Option<Tap>,
    #[serde(default)]
    raw: Raw,
}

#[derive(Default, Deserialize)]
struct Raw {
    /// Which traits are set.
    #[serde(default)]
    bits: Vec<u32>,
}

#[derive(Deserialize)]
struct Tap {
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
struct Frame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Frame {
    /// A little over the edge is still within.
    fn is_within(&self, other: &Self) -> bool {
        const EDGE: f64 = 1.0;
        self.x >= other.x - EDGE
            && self.y >= other.y - EDGE
            && self.x + self.width <= other.x + other.width + EDGE
            && self.y + self.height <= other.y + other.height + EDGE
    }
}

impl Element {
    /// The tree withholds a value that may be a password, whatever the type. A
    /// field that does not clearly say what happened to its value counts too.
    fn may_be_password(&self) -> bool {
        match self.value_status.as_deref() {
            _ if self.kind == Kind::PasswordField => true,
            Some("withheld") => true,
            Some("read" | "absent" | "maybe_placeholder") => false,
            _ => self.kind.is_field(),
        }
    }

    fn is_name_withheld(&self) -> bool {
        self.withheld.iter().any(|what| what == "name")
    }

    /// Without one that the tree says it left out and still has.
    fn name(&self) -> Option<&str> {
        self.name.as_deref().filter(|_| !self.is_name_withheld())
    }

    fn size(&self) -> Option<Size> {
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
            name: self.name().map(str::to_owned),
            size: self.size(),
            at: self.tap.as_ref().map(|tap| Place {
                x: tap.x.round_ties_even(),
                y: tap.y.round_ties_even(),
            }),
        }
    }
}

fn tenths(points: f64) -> f64 {
    (points * 10.0).round() / 10.0
}

fn is_ref(id: &str) -> bool {
    id.strip_prefix('e').is_some_and(|n| {
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Characters that a reader cannot see, or that move the text around them.
pub(crate) fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            // What Unicode calls "default ignorable": without a shape of its own.
            // Soft hyphens, fillers, joiners, reading direction, variations, tags.
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}'
            | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fff8}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
            // Line separators and the empty braille pattern.
            | '\u{2028}' | '\u{2029}' | '\u{2800}'
            // Notes between lines, and signs of old scripts and of music that
            // most fonts do not draw.
            | '\u{fff9}'..='\u{fffb}' | '\u{70f}' | '\u{1107f}'
            | '\u{13430}'..='\u{1343f}' | '\u{16fe4}' | '\u{1d159}'
        )
}

/// Whether nothing in a name can be seen. Joiners and the emoji variation are
/// part of normal text, so they are shown but never judged.
fn is_blank(name: &str) -> bool {
    name.chars().all(|c| {
        c.is_whitespace() || (is_hidden(c) && !matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0f}'))
    })
}

/// JSON on one line, with hidden characters as `\u` escapes. They only occur
/// inside strings, where an escape means the same.
pub(crate) fn visible_json(value: &impl Serialize) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{
        Front,
        tree::{RawElement, RawTree, Tree},
    };

    /// Synthetic input through the same tree conversion as a quick screen reading.
    #[test]
    fn checks_only_pictures_that_have_their_own_element() {
        let element = |name: &str, y, traits| RawElement {
            name: Some(name.into()),
            frame: Some([20.0, y, 60.0, 60.0]),
            traits: Some(traits),
            ..RawElement::default()
        };
        let raw = RawTree {
            size: Some((390.0, 844.0)),
            app_name: Some("Shop".into()),
            elements: vec![
                // In Safari, omitting alt gave an empty name on a picture.
                element("", 100.0, 1 << 2),
                element("A red shoe", 200.0, 1 << 2),
                // With alt="", only the row label could be matched.
                element("Row C", 250.0, 1 << 6),
                // A button with a picture as its face is a button.
                element("", 300.0, 1 << 2 | 1),
                element("", 400.0, 0),
            ],
            has_ended: true,
            ..RawTree::default()
        };
        let front = Front::App("com.example.shop".into());
        // Quick, like for the command.
        let tree = Tree::new(raw, true, Some(&front));
        for picture in &tree.elements[..2] {
            assert_eq!(picture.kind, crate::control::tree::Kind::Unknown);
            assert_eq!(picture.raw.bits, [2]);
        }
        let none: [&str; 0] = [];
        let report = check(&tree.json(), none).unwrap();
        let found: Vec<_> = report.findings.iter().map(|f| f.rule).collect();
        assert_eq!(found, [Rule::NoName, Rule::PictureWithoutName]);
        assert_eq!(report.findings[1].elements[0].id, tree.elements[0].id);
        assert_eq!(report.pictures, 2);
        assert_eq!(report.not_fully_judged(), 1);
    }
}
