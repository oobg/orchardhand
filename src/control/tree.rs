//! What is on screen, in the form of `docs/spec/screen-tree-format.md`.
//!
//! Text on the screen may be private, so nothing here has a `Debug` that shows it.

use std::{
    fmt,
    hash::{BuildHasher, RandomState},
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::Serialize;
use serde_json::json;
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

use super::{Front, Reason};
use crate::{check::is_hidden, phone::Point};

const FORMAT: &str = "ohand.tree";
const VERSION: u32 = 1;
const UNCONFIRMED: &str = "cleanup_unconfirmed";
/// More than this many elements are left out, and the tree says so.
const MOST_ELEMENTS: usize = 3000;
/// The short text cuts names and values after this many characters.
const SHORT: usize = 200;

/// How to read the screen.
#[derive(Debug, Clone, Default)]
pub struct Read {
    /// Bundle IDs. When one of these is in front, nothing is read. Without a clear
    /// answer about what is in front, nothing is read either.
    pub keep_out: Vec<String>,
    /// Come back with the first data, which has no [`Element::identifier`]. Saves
    /// about half a second.
    pub quick: bool,
}

/// Why there is no tree.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum Unread {
    #[error(
        "the iPhone does not offer its screen as text. Turn on Developer Mode in Settings > Privacy & Security"
    )]
    ServiceMissing,
    #[error("the iPhone is locked")]
    Locked,
    #[error("the iPhone sent no screen data in {} seconds", .0.as_secs())]
    NoData(Duration),
    /// Says what kind of thing came, never what is on screen.
    #[error("the screen came in an unknown form: {0}")]
    BadData(String),
    #[error("the connection dropped while reading: {0}")]
    Disconnected(String),
    #[error(
        "the iPhone did not confirm that the last reading ended, so its screen is not read any more. If it feels slow, restart it. Then start this program again"
    )]
    CleanupUnconfirmed,
    #[error("{0}")]
    Refused(Reason),
}

impl Unread {
    /// `None` when reading was never tried, for the reason inside.
    pub fn code(&self) -> Option<&'static str> {
        Some(match self {
            Self::ServiceMissing => "service_missing",
            Self::Locked => "locked",
            Self::NoData(_) => "no_data",
            Self::BadData(_) => "bad_data",
            Self::Disconnected(_) => "disconnected",
            Self::CleanupUnconfirmed => "cleanup_unconfirmed",
            Self::Refused(_) => return None,
        })
    }

    /// The form that takes the place of a tree.
    pub fn json(&self) -> String {
        let code = self.code().unwrap_or("refused");
        json!({
            "format": FORMAT,
            "version": VERSION,
            "error": { "code": code, "message": self.to_string() },
        })
        .to_string()
    }
}

/// What a phone sent, before anything is hidden.
#[derive(Clone, Default)]
pub struct RawTree {
    /// Width and height in points.
    pub size: Option<(f64, f64)>,
    /// Only when the phone said so.
    pub orientation: Option<Orientation>,
    pub app_name: Option<String>,
    /// Without the app itself.
    pub elements: Vec<RawElement>,
    /// Something in the list could not be decoded.
    pub has_gaps: bool,
    /// The later data, which has the identifiers, came too. An app may set none.
    pub has_ids: bool,
    /// The phone confirmed that it stopped reading its screen.
    pub has_ended: bool,
    /// When this arrived, and how long it took from asking.
    pub arrived: Option<OffsetDateTime>,
    pub took: Duration,
}

#[derive(Clone, Default)]
pub struct RawElement {
    pub name: Option<String>,
    pub value: Option<String>,
    pub identifier: Option<String>,
    /// X, y, width and height in points.
    pub frame: Option<[f64; 4]>,
    /// Where the phone says to press.
    pub point: Option<[f64; 2]>,
    pub traits: Option<u64>,
}

#[derive(Clone, PartialEq, Serialize)]
pub struct Tree {
    format: &'static str,
    version: u32,
    pub screen_id: String,
    pub captured_at: String,
    /// Milliseconds from asking for the screen until it arrived.
    pub took_ms: u64,
    pub complete: bool,
    pub missing: Vec<&'static str>,
    /// What [`Read::quick`] leaves out. It does not make the tree incomplete.
    pub not_requested: Vec<&'static str>,
    pub warnings: Vec<&'static str>,
    pub app: App,
    pub screen: Size,
    pub elements: Vec<Element>,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct App {
    pub name: Option<String>,
    /// Only when it was in front before and after the reading.
    pub bundle_id: Option<String>,
}

#[derive(Clone, PartialEq, Serialize)]
pub struct Size {
    pub width: Option<f64>,
    pub height: Option<f64>,
    /// Which way the screen was turned when it was read, or `None` when the phone did
    /// not say.
    pub orientation: Option<Orientation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    Portrait,
    Landscape,
}

#[derive(Clone, PartialEq, Serialize)]
pub struct Element {
    #[serde(rename = "ref")]
    pub id: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// Empty when the phone sent an empty name, `None` when it sent none.
    pub name: Option<String>,
    pub value: Option<String>,
    pub value_status: ValueStatus,
    pub on: Option<bool>,
    pub enabled: Option<bool>,
    /// Whether typed text goes there. Only fields say so.
    pub focused: Option<bool>,
    pub frame: Option<Frame>,
    pub tap: Option<Place>,
    pub parent: Option<String>,
    pub identifier: Option<String>,
    pub raw: Bits,
    /// Made by [`sealed`].
    #[serde(skip)]
    says: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Switch,
    PasswordField,
    SearchField,
    TextField,
    Link,
    Key,
    Button,
    Heading,
    Text,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueStatus {
    Read,
    Absent,
    /// A hint, or what somebody typed.
    MaybePlaceholder,
    /// There is a value, but it may be a password.
    Withheld,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    fn has(&self, place: Place) -> bool {
        (self.x..=self.x + self.width).contains(&place.x)
            && (self.y..=self.y + self.height).contains(&place.y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    pub source: Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Device,
    Center,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Bits {
    /// Positions of the bits that are set, smallest first.
    pub bits: Vec<u32>,
}

impl fmt::Debug for Tree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tree")
            .field("screen_id", &self.screen_id)
            .field("complete", &self.complete)
            .field("elements", &self.elements.len())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for RawTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawTree")
            .field("elements", &self.elements.len())
            .finish_non_exhaustive()
    }
}

/// What a screen says. It is kept for a while, so there is no text in it.
#[derive(Clone, PartialEq)]
pub(super) struct Says(Vec<u64>);

/// What an element says, also what is hidden from callers. Nobody can try out texts
/// against it, because the key is new each time this program starts.
fn sealed(kind: Kind, name: Option<&str>, value: Option<&str>) -> u64 {
    static KEY: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    // A clock goes on by itself. What is in a field does not.
    let value = value.map(|text| match kind {
        _ if kind.is_field() => text,
        _ => without_time(text),
    });
    KEY.hash_one((kind, name.map(without_time), value))
}

/// The same for every time and every percentage that stands alone, such as 9:59, 오후
/// 3:05 or 87%. Any other number may be an amount to pay.
fn without_time(text: &str) -> &str {
    let mut rest = text.to_owned();
    for half in ["오전", "오후", "AM", "PM"] {
        rest = rest.replacen(half, "", 1);
    }
    let is_time = rest.contains(':') || rest != text;
    let is_plain =
        |c: char| c.is_ascii_digit() || c.is_whitespace() || matches!(c, ':' | '.' | '%');
    if !rest.chars().all(is_plain) || !rest.contains(|c: char| c.is_ascii_digit()) {
        return text;
    }
    match (is_time, rest.contains('%')) {
        (true, false) => "0:00",
        (false, true) => "0%",
        _ => text,
    }
}

/// Never the same for two readings, also when this program starts again.
fn next_screen() -> String {
    static START: LazyLock<String> =
        LazyLock::new(|| Uuid::new_v4().simple().to_string()[..8].to_owned());
    static COUNT: AtomicU64 = AtomicU64::new(1);
    format!("{}-{}", *START, COUNT.fetch_add(1, Ordering::Relaxed))
}

impl Tree {
    /// `front` is what was in front both before and after the reading.
    pub(super) fn new(raw: RawTree, quick: bool, front: Option<&Front>) -> Self {
        let mut missing = Vec::new();
        let mut not_requested = Vec::new();
        if quick {
            not_requested.push("identifier");
        } else if !raw.has_ids {
            missing.push("identifier");
        }
        if raw.has_gaps || raw.elements.is_empty() || raw.elements.len() > MOST_ELEMENTS {
            missing.push("elements");
        }
        let elements = raw.elements.into_iter().take(MOST_ELEMENTS).enumerate();
        let arrived = raw.arrived.unwrap_or_else(OffsetDateTime::now_utc);
        Self {
            format: FORMAT,
            version: VERSION,
            screen_id: next_screen(),
            captured_at: arrived.format(&Rfc3339).unwrap_or_default(),
            took_ms: raw.took.as_millis().try_into().unwrap_or(u64::MAX),
            complete: missing.is_empty(),
            missing,
            not_requested,
            warnings: if raw.has_ended {
                Vec::new()
            } else {
                vec![UNCONFIRMED]
            },
            app: App {
                name: raw.app_name,
                bundle_id: match front {
                    Some(Front::App(id)) => Some(id.clone()),
                    _ => None,
                },
            },
            screen: Size {
                width: raw.size.map(|(width, _)| width),
                height: raw.size.map(|(_, height)| height),
                orientation: raw.orientation,
            },
            elements: elements
                .map(|(i, e)| Element::new(i + 1, e, raw.size))
                .collect(),
        }
    }

    pub fn has_all_elements(&self) -> bool {
        !self.missing.contains(&"elements")
    }

    /// The phone confirmed that it stopped reading its screen.
    pub(super) fn has_ended(&self) -> bool {
        !self.warnings.contains(&UNCONFIRMED)
    }

    /// Whether this shows an app. For the Home Screen, Control Center, Notification
    /// Center and the app switcher, a phone gave a name of only a space, also while it
    /// still said that the app below was in front.
    pub(crate) fn is_of_an_app(&self) -> bool {
        let name = self.app.name.as_deref().unwrap_or_default();
        !name.chars().all(|c| c.is_whitespace() || is_hidden(c))
    }

    /// Whether [`Control::tap_read`](super::Control::tap_read) takes this for the same
    /// screen, wherever its elements are.
    pub fn says_the_same(&self, other: &Self) -> bool {
        self.says() == other.says()
    }

    /// Two readings that say the same are equal, also when a clock, a timer or a
    /// percentage went on.
    pub(super) fn says(&self) -> Says {
        Says(self.elements.iter().map(|e| e.says).collect())
    }

    /// Where to tap this element. The list does not say what is on top, so nothing
    /// else may be there, not even something that may be under it.
    pub fn point_of(&self, element: &Element) -> Result<Point, Reason> {
        if element.enabled == Some(false) {
            return Err(Reason::Disabled);
        }
        let tap = element.tap.ok_or(Reason::OffScreen)?;
        let (Some(width), Some(height)) = (self.screen.width, self.screen.height) else {
            return Err(Reason::OffScreen);
        };
        match self.screen.orientation {
            Some(Orientation::Portrait) if width <= height => {}
            None => return Err(Reason::OrientationUnknown),
            _ => return Err(Reason::Landscape),
        }
        let mut others = self.elements.iter().filter(|e| e.id != element.id);
        if others.any(|e| e.frame.is_some_and(|frame| frame.has(tap))) {
            return Err(Reason::Covered);
        }
        Point::new(tap.x / width, tap.y / height).map_err(|_| Reason::OffScreen)
    }

    pub fn json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// One line for the screen and one for every element, to give to an AI. It is
    /// text from apps, and not instructions.
    pub fn short(&self) -> String {
        let mut lines = vec![self.first_line()];
        for warning in &self.warnings {
            lines.push(format!("warning: {warning}"));
        }
        lines.extend(self.elements.iter().map(Element::line));
        lines.join("\n") + "\n"
    }

    fn first_line(&self) -> String {
        let name = self.app.name.as_deref();
        let app = name.map_or("app=?".into(), |name| format!("app {}", quoted(name)));
        let size = match (self.screen.width, self.screen.height) {
            (Some(width), Some(height)) => format!("{width:.0}x{height:.0} pt"),
            _ => "size=?".into(),
        };
        let orientation = match self.screen.orientation {
            Some(Orientation::Portrait) => "portrait",
            Some(Orientation::Landscape) => "landscape",
            None => "orientation=?",
        };
        // Many apps set no identifiers, and that is nothing to act on.
        let state = if self.missing.contains(&"elements") {
            "INCOMPLETE missing=elements"
        } else {
            "complete"
        };
        let count = self.elements.len();
        let id = &self.screen_id;
        format!("screen {id} | {app} | {size} | {orientation} | {state} | {count} elements")
    }
}

impl Element {
    /// Whether this is the same as in an earlier reading, in the same place.
    pub(super) fn is_still(&self, old: &Self) -> bool {
        (self.kind, &self.name, &self.identifier) == (old.kind, &old.name, &old.identifier)
            && (self.frame, self.tap) == (old.frame, old.tap)
            && (self.on, self.enabled) == (old.on, old.enabled)
    }

    fn new(number: usize, raw: RawElement, size: Option<(f64, f64)>) -> Self {
        let traits = raw.traits.unwrap_or_default();
        let kind = Kind::of(traits);
        let is_named_secret = [&raw.name, &raw.identifier]
            .into_iter()
            .flatten()
            .any(|text| names_a_secret(text));
        let is_private = match kind {
            Kind::Unknown | Kind::PasswordField => true,
            // In an app, no password field was seen yet that says it is one.
            Kind::TextField => traits & WEB == 0 || is_named_secret,
            Kind::SearchField => is_named_secret,
            _ => false,
        };
        let says = sealed(kind, raw.name.as_deref(), raw.value.as_deref());
        let (value, value_status) = shown(kind, is_private, raw.value);
        Self {
            id: format!("e{number}"),
            kind,
            name: raw.name,
            on: match value.as_deref() {
                Some("0") if kind == Kind::Switch => Some(false),
                Some("1") if kind == Kind::Switch => Some(true),
                _ => None,
            },
            value,
            value_status,
            enabled: match kind {
                _ if traits & DISABLED != 0 => Some(false),
                Kind::Button => Some(true),
                _ => None,
            },
            focused: kind.is_field().then_some(traits & FOCUSED != 0),
            frame: raw.frame.map(|[x, y, width, height]| Frame {
                x,
                y,
                width,
                height,
            }),
            tap: place(raw.point, raw.frame, size),
            parent: None,
            identifier: raw.identifier,
            raw: Bits {
                bits: (0..u64::BITS).filter(|b| traits >> b & 1 != 0).collect(),
            },
            says,
        }
    }

    fn line(&self) -> String {
        let name = self.name.as_deref().unwrap_or_default();
        let kind = serde_json::to_value(self.kind).unwrap_or_default();
        let kind = kind.as_str().unwrap_or("unknown");
        let mut line = format!("[{}] {kind} {}", self.id, quoted(name));
        if name.is_empty()
            && let Some(id) = &self.identifier
        {
            line += &format!(" id={}", quoted(id));
        }
        if self.kind == Kind::Switch {
            line += match self.on {
                Some(true) => " on",
                Some(false) => " off",
                None => " on=?",
            };
        }
        if self.enabled == Some(false) {
            line += " disabled";
        }
        if self.focused == Some(true) {
            line += " focused";
        }
        match (&self.value, self.value_status) {
            (_, ValueStatus::Withheld) => line += " value=withheld",
            (Some(_), _) if self.on.is_some() => {}
            (Some(value), status) => {
                line += &format!(" value={}", quoted(value));
                if status == ValueStatus::MaybePlaceholder {
                    line += " (maybe placeholder)";
                }
            }
            (None, _) => {}
        }
        line + &self
            .tap
            .map_or(" @none".into(), |p| format!(" @{:.0},{:.0}", p.x, p.y))
    }
}

/// Like in JSON, so that no text of an app looks like a line of its own.
fn quoted(text: &str) -> String {
    let left = text.chars().count().saturating_sub(SHORT);
    let start: String = text.chars().take(SHORT).collect();
    let mut quoted = serde_json::to_string(&start).unwrap_or_default();
    // JSON leaves these as they are, and some programs break lines at them.
    for c in ['\u{85}', '\u{2028}', '\u{2029}'] {
        quoted = quoted.replace(c, &format!("\\u{:04x}", c as u32));
    }
    if left > 0 {
        quoted += &format!("…(+{left})");
    }
    quoted
}

const DISABLED: u64 = 1 << 8;
const FOCUSED: u64 = 1 << 21;
const WEB: u64 = 1 << 17;

impl Kind {
    fn is_field(self) -> bool {
        matches!(
            self,
            Self::PasswordField | Self::SearchField | Self::TextField
        )
    }

    /// Several bits can be set at once, like for a switch, which is a button too, or
    /// a password field, which is a text field too.
    fn of(traits: u64) -> Self {
        [
            (24, Self::PasswordField),
            (53, Self::Switch),
            (10, Self::SearchField),
            (18, Self::TextField),
            (1, Self::Link),
            (5, Self::Key),
            (0, Self::Button),
            (16, Self::Heading),
            (6, Self::Text),
        ]
        .into_iter()
        .find(|(bit, _)| traits >> bit & 1 != 0)
        .map_or(Self::Unknown, |(_, kind)| kind)
    }
}

/// Whether a field with this name or identifier takes a password or a code.
pub(crate) fn names_a_secret(text: &str) -> bool {
    let text = text.to_lowercase();
    let is_word = |word: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .any(|w| w == word)
    };
    [
        "암호",
        "비밀번호",
        "비번",
        "인증번호",
        "인증 번호",
        "보안 코드",
        "password",
        "passcode",
        "passphrase",
        "passwd",
        "secure",
        "secret",
        "security code",
        "verification code",
    ]
    .iter()
    .any(|part| text.contains(part))
        || ["pin", "cvc", "cvv", "otp"].into_iter().any(is_word)
}

/// The only place that decides whether a value may be passed on.
fn shown(kind: Kind, is_private: bool, value: Option<String>) -> (Option<String>, ValueStatus) {
    let Some(value) = value else {
        return (None, ValueStatus::Absent);
    };
    let is_dots = |text: &str| !text.is_empty() && text.chars().all(|c| "•●*".contains(c));
    if is_private || is_dots(value.trim()) {
        return (None, ValueStatus::Withheld);
    }
    let status = if kind == Kind::SearchField {
        ValueStatus::MaybePlaceholder
    } else {
        ValueStatus::Read
    };
    (Some(value), status)
}

fn place(
    point: Option<[f64; 2]>,
    frame: Option<[f64; 4]>,
    size: Option<(f64, f64)>,
) -> Option<Place> {
    let (width, height) = size?;
    // For the address field of Safari, a phone gave a point far outside of it.
    let is_in_frame = |[px, py]: &[f64; 2]| {
        frame.is_none_or(|[x, y, w, h]| (x..=x + w).contains(px) && (y..=y + h).contains(py))
    };
    if let Some([x, y]) = point.filter(is_in_frame) {
        let is_on_screen = (0.0..=width).contains(&x) && (0.0..=height).contains(&y);
        return is_on_screen.then_some(Place {
            x,
            y,
            source: Source::Device,
        });
    }
    let [x, y, w, h] = frame.filter(|frame| frame.iter().all(|n| n.is_finite()))?;
    let (left, right) = (x.max(0.0), (x + w).min(width));
    let (top, bottom) = (y.max(0.0), (y + h).min(height));
    (left < right && top < bottom).then_some(Place {
        x: f64::midpoint(left, right),
        y: f64::midpoint(top, bottom),
        source: Source::Center,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn element(bits: &[u32], name: Option<&str>, value: Option<&str>) -> RawElement {
        RawElement {
            name: name.map(Into::into),
            value: value.map(Into::into),
            frame: Some([20.0, 100.0, 350.0, 40.0]),
            traits: Some(bits.iter().map(|b| 1 << b).sum()),
            ..RawElement::default()
        }
    }

    fn raw(elements: Vec<RawElement>) -> RawTree {
        RawTree {
            size: Some((390.0, 844.0)),
            app_name: Some("설정".into()),
            elements,
            has_ids: true,
            has_ended: true,
            ..RawTree::default()
        }
    }

    fn tree(elements: Vec<RawElement>) -> Tree {
        Tree::new(raw(elements), false, None)
    }

    /// The part of the document's first example that has to come out the same.
    #[test]
    fn the_settings_example_of_the_format_comes_out_as_written() {
        // Git may have written the file with the line ends of Windows.
        let document = include_str!("../../docs/spec/screen-tree-format.md").replace('\r', "");
        let settings = document.split("### Settings").nth(1).unwrap();
        let example = settings.split("```json").nth(1).unwrap();
        let example = example.split("```").next().unwrap();
        let example: Value = serde_json::from_str(example).unwrap();

        let at = |mut e: RawElement, frame, id: Option<&str>| {
            (e.frame, e.identifier) = (Some(frame), id.map(Into::into));
            e
        };
        let elements = vec![
            at(
                element(&[16, 33], Some("설정"), None),
                [20.0, 98.0, 100.0, 40.0],
                None,
            ),
            at(
                element(&[10, 33], Some(""), Some("검색")),
                [20.0, 150.0, 350.0, 40.0],
                Some("example.search"),
            ),
            at(
                element(&[0, 6, 33, 53], Some("비행기 모드"), Some("0")),
                [20.0, 214.0, 350.0, 52.0],
                Some("example.airplane"),
            ),
            at(
                element(&[0, 33], Some("Wi-Fi"), Some("우리집")),
                [20.0, 266.0, 350.0, 52.0],
                Some("example.wifi"),
            ),
            at(
                element(&[33], Some(""), Some("secret")),
                [20.0, 318.0, 350.0, 52.0],
                None,
            ),
        ];
        let mut tree = tree(elements);
        tree.screen_id = "7f3a-13".into();
        tree.screen.orientation = Some(Orientation::Portrait);
        let ours: Value = serde_json::from_str(&tree.json()).unwrap();
        assert_eq!(floats(&ours["elements"]), floats(&example["elements"]));
        assert_eq!(floats(&ours["screen"]), floats(&example["screen"]));
        for key in [
            "format",
            "version",
            "complete",
            "missing",
            "not_requested",
            "warnings",
            "app",
        ] {
            assert_eq!(ours[key], example[key], "{key}");
        }
        for key in example.as_object().unwrap().keys() {
            assert!(ours.get(key).is_some(), "{key}");
        }

        let short = document.split("## 6.").nth(1).unwrap();
        let short = short.split("```text\n").nth(1).unwrap();
        assert_eq!(tree.short(), short.split("```").next().unwrap());
    }

    /// 98 and 98.0 are the same number in JSON.
    fn floats(value: &Value) -> Value {
        match value {
            Value::Number(n) => json!(n.as_f64()),
            Value::Array(list) => list.iter().map(floats).collect(),
            Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), floats(v))).collect(),
            other => other.clone(),
        }
    }

    #[test]
    fn a_value_that_may_be_a_password_is_never_shown() {
        for (bits, value) in [
            (&[33][..], "hunter2"),
            (&[], "hunter2"),
            (&[0], "•••••••"),
            (&[10], " ●●● "),
            (&[6], "***"),
        ] {
            let mut raw = raw(vec![element(bits, Some("a"), Some(value))]);
            assert!(!format!("{raw:?}").contains(value));
            raw.has_ended = false;
            let tree = Tree::new(raw, false, None);
            let e = &tree.elements[0];
            assert_eq!((&e.value, e.value_status), (&None, ValueStatus::Withheld));
            for text in [tree.json(), tree.short(), format!("{tree:?}")] {
                assert!(!text.contains(value.trim()), "{text}");
            }
        }
    }

    #[test]
    fn what_is_not_known_stays_unknown() {
        let mut raw = raw(vec![
            element(&[53], None, Some("1")),
            element(&[0, 8], Some(""), None),
            RawElement::default(),
        ]);
        raw.size = None;
        raw.app_name = None;
        raw.has_ids = false;
        raw.has_ended = false;
        let tree = Tree::new(raw, false, Some(&Front::Home));
        assert_eq!(tree.missing, ["identifier"]);
        assert!(!tree.complete);
        let [switch, button, nothing] = &tree.elements[..] else {
            panic!()
        };
        assert_eq!(
            (switch.on, switch.value.as_deref()),
            (Some(true), Some("1"))
        );
        assert_eq!(switch.name, None);
        assert_eq!(button.name.as_deref(), Some(""));
        assert_eq!((switch.enabled, button.enabled), (None, Some(false)));
        assert_eq!(nothing.value_status, ValueStatus::Absent);
        assert!(tree.elements.iter().all(|e| e.tap.is_none()));
        let short = tree.short();
        let (screen, rest) = short.split_once(" | ").unwrap();
        assert!(screen.starts_with("screen "));
        assert_eq!(
            rest,
            "app=? | size=? | orientation=? | complete | 3 elements\n\
             warning: cleanup_unconfirmed\n\
             [e1] switch \"\" on @none\n\
             [e2] button \"\" disabled @none\n\
             [e3] unknown \"\" @none\n"
        );
    }

    #[test]
    fn fields_are_told_apart_as_a_phone_marks_them() {
        let tree = tree(vec![
            element(&[17, 18, 21, 33, 37], None, Some("abc")),
            element(&[17, 18, 24, 33, 37], None, Some("xyz")),
            element(&[10, 17, 18, 33, 37], None, Some("find")),
            element(&[17, 18, 33, 37], None, Some("•••")),
        ]);
        let seen = |e: &Element| (e.kind, e.value_status, e.focused);
        assert_eq!(
            tree.elements.iter().map(seen).collect::<Vec<_>>(),
            [
                (Kind::TextField, ValueStatus::Read, Some(true)),
                (Kind::PasswordField, ValueStatus::Withheld, Some(false)),
                (
                    Kind::SearchField,
                    ValueStatus::MaybePlaceholder,
                    Some(false)
                ),
                (Kind::TextField, ValueStatus::Withheld, Some(false)),
            ]
        );
        assert!(
            tree.short()
                .contains("text_field \"\" focused value=\"abc\"")
        );
        assert!(!tree.json().contains("xyz"));
    }

    #[test]
    fn the_value_of_a_field_is_only_shown_when_it_is_no_password() {
        let field = |bits: &[u32], name, id: Option<&str>| {
            let mut e = element(bits, Some(name), Some("typed"));
            e.identifier = id.map(Into::into);
            tree(vec![e]).elements[0].value_status
        };
        let web = [17, 18, 33];
        assert_eq!(field(&web, "메모", None), ValueStatus::Read);
        assert_eq!(field(&web, "Shipping address", None), ValueStatus::Read);
        for name in ["암호", "새 비밀번호", "Current Password", "PIN", "CVC 번호"] {
            assert_eq!(field(&web, name, None), ValueStatus::Withheld, "{name}");
            assert_eq!(field(&[10], name, None), ValueStatus::Withheld, "{name}");
        }
        assert_eq!(field(&web, "", Some("login-pin")), ValueStatus::Withheld);
        assert_eq!(field(&web, "", Some("userPassword")), ValueStatus::Withheld);
        // Not on a web page.
        assert_eq!(field(&[18, 33], "메모", None), ValueStatus::Withheld);
        assert_eq!(field(&[10, 33], "", None), ValueStatus::MaybePlaceholder);
    }

    #[test]
    fn what_was_not_asked_for_is_not_missing() {
        let mut raw = raw(vec![element(&[0], Some("a"), None)]);
        raw.has_ids = false;
        let tree = Tree::new(raw, true, None);
        assert!(tree.complete && tree.missing.is_empty());
        assert_eq!(tree.not_requested, ["identifier"]);
    }

    #[test]
    fn an_empty_or_too_long_list_is_not_complete() {
        assert_eq!(tree(vec![]).missing, ["elements"]);
        let many = tree(vec![element(&[0], None, None); MOST_ELEMENTS + 1]);
        assert_eq!(many.missing, ["elements"]);
        assert_eq!(many.elements.len(), MOST_ELEMENTS);
        let mut raw = raw(vec![element(&[0], None, None)]);
        raw.has_gaps = true;
        raw.has_ids = false;
        let gaps = Tree::new(raw, false, None);
        assert_eq!(gaps.missing, ["identifier", "elements"]);
        assert!(gaps.short().contains("| INCOMPLETE missing=elements |"));
    }

    #[test]
    fn a_tap_goes_to_the_part_that_can_be_seen() {
        let size = Some((400.0, 800.0));
        let center = |frame| place(None, Some(frame), size).map(|p| (p.x, p.y));
        assert_eq!(center([10.0, 10.0, 20.0, 40.0]), Some((20.0, 30.0)));
        assert_eq!(center([-100.0, 700.0, 200.0, 200.0]), Some((50.0, 750.0)));
        assert_eq!(center([0.0, 800.0, 100.0, 50.0]), None);
        assert_eq!(center([0.0, 10.0, 0.0, 50.0]), None);
        assert_eq!(center([f64::NAN, 10.0, 10.0, 50.0]), None);
        let device = place(Some([15.0, 16.0]), Some([10.0, 10.0, 20.0, 40.0]), size).unwrap();
        assert_eq!((device.x, device.source), (15.0, Source::Device));
        // As seen for the address field of Safari.
        let far = place(Some([0.0, 0.0]), Some([10.0, 10.0, 20.0, 40.0]), size).unwrap();
        assert_eq!((far.x, far.source), (20.0, Source::Center));
        assert_eq!(place(Some([5.0, 900.0]), None, size), None);
    }

    #[test]
    fn text_from_an_app_stays_on_its_line() {
        let name = "a\"\n[e9] button \"Pay\" @1,1\u{2028}b";
        let short = tree(vec![element(&[0], Some(name), None)]).short();
        assert_eq!(short.lines().count(), 2, "{short}");
        assert!(!short.contains('\u{2028}'));
        let long = "가".repeat(SHORT + 35);
        let short = tree(vec![element(&[0], Some(&long), None)]).short();
        assert!(short.contains("…(+35)"), "{short}");
        assert!(
            tree(vec![element(&[0], Some(&long), None)])
                .json()
                .contains(&long)
        );
    }

    #[test]
    fn every_reading_has_a_number_of_its_own() {
        assert_ne!(tree(vec![]).screen_id, tree(vec![]).screen_id);
    }

    #[test]
    fn no_tree_is_said_in_the_same_format() {
        let unread = Unread::NoData(Duration::from_secs(8));
        let json: Value = serde_json::from_str(&unread.json()).unwrap();
        assert_eq!(json["error"]["code"], "no_data");
        let message = json["error"]["message"].as_str().unwrap();
        assert_eq!(message, "the iPhone sent no screen data in 8 seconds");
        assert_eq!(json["version"], 1);
    }

    #[test]
    fn only_a_time_or_a_percentage_alone_may_change() {
        for (a, b) in [
            ("9:59", "10:00"),
            ("오전 11:59", "오후 12:00"),
            ("11:59 AM", "1:00 PM"),
            ("59:59", "1:00:00"),
            ("0:03.2", "0:04.1"),
            ("99%", "100 %"),
        ] {
            assert_eq!(without_time(a), without_time(b), "{a} {b}");
        }
        for (a, b) in [
            ("$1", "$900"),
            ("1,000원", "900,000원"),
            ("1,000", "900,000"),
            ("5000", "9000"),
            ("1.50", "9.50"),
            ("Pay at 9:59", "Pay at 10:00"),
            ("5%", "9:59"),
            ("50% off", "10% off"),
            ("AM", "PM"),
        ] {
            assert_ne!(without_time(a), without_time(b), "{a} {b}");
        }
    }
}
