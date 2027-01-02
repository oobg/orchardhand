//! What is on screen, in the form of `docs/spec/screen-tree-format.md`.
//!
//! Text on the screen may be private, so nothing here has a `Debug` that shows it.

use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    hash::{BuildHasher, RandomState},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use aho_corasick::AhoCorasick;
use serde::Serialize;
use serde_json::json;
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use super::{Expect, Front, Layout, Reason};
use crate::{
    check::{comparable, is_hidden},
    phone::Point,
    vault,
};

const FORMAT: &str = "ohand.tree";
const VERSION: u32 = 1;
const UNCONFIRMED: &str = "cleanup_unconfirmed";
pub(crate) const LEFT_OUT: &str = "changing_parts_left_out";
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
    /// about half a second. The values of fields on web pages are withheld then,
    /// because only the identifier may say that one takes a password.
    pub quick: bool,
    /// Who reads, when several use the same iPhone. A screen can only be named by the one
    /// who read it, and each has some of their own. With a name here, that begins with
    /// [`Told::set`] on [`Tree::told`].
    pub reader: String,
    /// Readers who will not come back, so that nothing is kept for them.
    pub gone: Vec<String>,
    /// Whoever asked gets only a part of it. So after an input with an unknown result,
    /// they have not seen what it did.
    pub is_part: bool,
    /// To see what the last input did. A Calculator tap sequence can return
    /// just the display (missing other elements), otherwise at most one
    /// result scan. Other inputs can read again when the screen changes.
    pub is_result: bool,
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
        "the iPhone did not confirm that the last screen reading ended. Check the screen before repeating any input"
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

/// Where the letters go now.
#[derive(Debug, PartialEq)]
pub(super) enum Focus {
    Field(FocusedField),
    Password,
    /// No field, or more than one.
    Unclear,
}

/// A field that the iPhone itself marks as one for a password. What it holds is left out.
#[derive(PartialEq)]
pub(super) struct PasswordField {
    name: Option<String>,
    /// Left edge and width. The keyboard may move the rest.
    across: [f64; 2],
    /// Whether it holds something, and never what.
    pub(super) is_filled: bool,
}

impl PasswordField {
    /// Whether this is the same one after some keys. A button that comes with the first letter
    /// can make it narrower.
    pub(super) fn is_same(&self, before: &Self) -> bool {
        (&self.name, self.across[0]) == (&before.name, before.across[0])
    }
}

/// What it holds is only to compare. It never leaves the control module.
#[derive(Clone, PartialEq)]
pub(super) struct FocusedField {
    /// A change of AX root vetoes a match, even if the new app uses the same labels.
    app: u64,
    kind: Kind,
    is_web: bool,
    /// A named tap opened Safari's editor. Later reads must still show it alone.
    pub(super) safari_editor: bool,
    name: Option<String>,
    /// Only in a reading that waits for it.
    identifier: Option<String>,
    /// Left edge and width. The rest moves with the keyboard and with the text.
    across: Option<[f64; 2]>,
    /// Upper edge and height.
    vertical: Option<[f64; 2]>,
    pub(super) value: String,
    /// Whether the phone gave an empty string, before interpreting hints.
    /// None when it gave no value at all.
    was_empty: Option<bool>,
    /// It gives its name as its value, as some empty fields do.
    is_hint: bool,
    is_odd: bool,
    /// Its name is unique, or it is the sole field and has an identifier.
    is_only_one: bool,
    /// This was the only field on a complete screen.
    alone: bool,
    /// A complete reading showed other fields with this name at other left edges.
    by_left_edge: bool,
}

/// The field that the tap before a text was on.
pub(super) struct Tapped {
    field: FocusedField,
    by: TappedBy,
}

enum TappedBy {
    Point,
    Name,
    /// Safari shows the tab title until a tap opens its native address editor.
    SafariAddress,
}

impl Tapped {
    /// For a tap on this element of a screen, by its name. An error says why no text can
    /// go there.
    pub(super) fn on(
        tree: &Tree,
        element: &Element,
        tap_name: Option<&str>,
    ) -> Result<Self, Reason> {
        if element.kind == Kind::PasswordField {
            return Err(Reason::SecureField);
        }
        if !element.kind.is_field() {
            return Err(Reason::FieldUnclear);
        }
        let field = FocusedField {
            app: KEY.hash_one(&tree.app.name),
            kind: element.kind,
            is_web: element.is_web(),
            safari_editor: false,
            name: element.name.clone(),
            identifier: element.identifier.clone(),
            across: element.frame.map(|frame| [frame.x, frame.width]),
            vertical: element.frame.map(|frame| [frame.y, frame.height]),
            value: String::new(),
            was_empty: None,
            is_hint: false,
            is_odd: false,
            is_only_one: false,
            alone: false,
            by_left_edge: false,
        };
        match field.is_for_a_secret() {
            Some(true) => return Err(Reason::SecureField),
            None => return Err(Reason::FieldUnclear),
            Some(false) => {}
        }
        let by = if tree.app.bundle_id.as_deref() == Some(SAFARI)
            && tree.has_everything()
            && element.kind == Kind::TextField
            && element.identifier.as_deref() == Some("TabBarItemTitle")
            && matches!(tap_name, Some("주소" | "Address"))
            && element.name.as_deref() == tap_name
            && !field.is_web
            && element.holds.is_some()
            && element.focused == Some(false)
            && !tree
                .elements
                .iter()
                .any(|e| e.kind == Kind::Key || e.id != element.id && e.kind.is_field())
        {
            TappedBy::SafariAddress
        } else {
            TappedBy::Name
        };
        Ok(Self { field, by })
    }

    /// A field with a unique name can move. Otherwise a point also needs its left edge.
    fn matches(&self, name: Option<&str>, left: Option<f64>) -> bool {
        self.field.name.as_deref() == name
            && (!matches!(self.by, TappedBy::Point)
                || self.field.is_only_one
                || self.field.across.map(|[x, _]| x) == left)
    }

    /// A reading with gaps cannot confirm that a name is still unique.
    pub(super) fn check_focus(&self, now: &mut FocusedField) -> Result<(), Reason> {
        if self.field.is_web != now.is_web
            || self.field.has_identifier() && self.field.name != now.name
        {
            return Err(Reason::FieldChanged);
        }
        if self.field.app == now.app
            && self.field.kind == now.kind
            && self.matches(now.name.as_deref(), now.across.map(|[x, _]| x))
            && (!self.field.is_only_one || now.is_only_one)
        {
            now.safari_editor = matches!(self.by, TappedBy::SafariAddress)
                && now.identifier.as_deref() == Some("URL");
            Ok(())
        } else {
            Err(Reason::FieldUnclear)
        }
    }

    /// Stop at the first ambiguous or protected reading, even before the keyboard appears.
    /// The password trait can change the kind. Count it only for refusal and only when
    /// that field has the cursor. Another field may still have it just after the tap.
    pub(super) fn check(&self, tree: &RawTree, expect: &Expect) -> Result<(), Reason> {
        if names_an_app(tree.app_name.as_deref()) && self.field.app != tree.app_mark() {
            return Err(Reason::FieldChanged);
        }
        if matches!(self.by, TappedBy::SafariAddress)
            && let Err(why) = tree.check_address_fields()
        {
            return match tree.focus() {
                Focus::Password => Err(Reason::SecureField),
                _ => Err(why),
            };
        }
        let mut candidates = tree.elements.iter().filter(|e| {
            let traits = e.traits.unwrap_or_default();
            let kind = Kind::of(traits);
            (kind == self.field.kind || kind == Kind::PasswordField && traits & FOCUSED != 0)
                && self.matches(e.name.as_deref(), e.frame.map(|[x, ..]| x))
        });
        let Some(one) = candidates.next() else {
            return Ok(());
        };
        if candidates.next().is_some() {
            return Err(Reason::FieldUnclear);
        }
        let traits = one.traits.unwrap_or_default();
        if traits & FOCUSED == 0 {
            return Ok(());
        }
        if Kind::of(traits) == Kind::PasswordField
            || FocusedField::new(one.clone(), tree.app_mark()).is_for_a_secret() == Some(true)
        {
            return Err(Reason::SecureField);
        }
        // Never splice an identifier from another reading into this transition.
        if matches!(self.by, TappedBy::SafariAddress) && !tree.has_ids {
            return Err(Reason::FieldUnclear);
        }
        if !tree.has_ids || !self.field.has_identifier() || self.field.identifier == one.identifier
        {
            return Ok(());
        }

        // Only the tap may change the identifier. Arming and readback compare
        // against the editor's own identifier from here on.
        if matches!(self.by, TappedBy::SafariAddress)
            && matches!(expect, Expect::App(id) if id == SAFARI)
            && one.identifier.as_deref() == Some("URL")
            && traits & WEB == 0
            && !tree.has_gaps
            && tree.has_keys()
        {
            return match tree.focus() {
                Focus::Password => Err(Reason::SecureField),
                Focus::Field(now) if now.alone && now.is_for_a_secret() == Some(false) => Ok(()),
                _ => Err(Reason::FieldUnclear),
            };
        }
        Err(Reason::FieldChanged)
    }
}

impl FocusedField {
    /// Return could submit a real value that happens to match the field's name.
    pub(super) fn require_empty(&self) -> Result<(), Reason> {
        if self.was_empty == Some(true) {
            Ok(())
        } else {
            Err(Reason::Invalid(
                "choose an empty field. Return could send what is already there".into(),
            ))
        }
    }

    /// Before anything is typed, a value like the name counts as empty.
    pub(super) fn before_typing(mut self) -> Self {
        if self.is_hint {
            self.value.clear();
        }
        self
    }

    /// Whether what it held at first may have been a hint: some iPhones give a search field no
    /// name, and what it says while it is empty as its value. A hint goes with the first
    /// letter.
    pub(super) fn may_hold_a_hint(&self) -> bool {
        self.kind == Kind::SearchField && self.is_nameless() && !self.value.is_empty()
    }

    /// Without a starting value, existing letters could hide a partial input.
    /// A hint identical to the requested text also proves nothing.
    pub(super) fn compared<'a>(&self, value: &'a str, text: &str) -> Option<&'a str> {
        if self.lacks_value() {
            return None;
        }
        let is_name = |text: &str| self.is_hint && self.name.as_deref() == Some(text);
        match is_name(value) {
            true if is_name(text) => None,
            true => Some(""),
            false => Some(value),
        }
    }

    pub(super) fn has_identifier(&self) -> bool {
        self.identifier.as_deref().is_some_and(|id| !id.is_empty())
    }

    pub(super) fn same_source(&self, before: &Self) -> bool {
        self.app == before.app
            && self.kind == before.kind
            && self.is_web == before.is_web
            && (!before.safari_editor || self.alone && self.name == before.name)
            && self.identifier.as_deref().unwrap_or_default()
                == before.identifier.as_deref().unwrap_or_default()
    }

    pub(super) fn is_same_field(&self, other: &Self) -> bool {
        self.may_have_moved_from(other)
            && (self.across == other.across
                || self.by_left_edge && other.by_left_edge && self.is_tapped(other))
    }

    /// A unique name or a sole field with the same identifier can follow the keyboard.
    pub(super) fn is_only_one_like(&self, other: &Self) -> bool {
        self.may_have_moved_from(other) && self.is_only_one && other.is_only_one
    }

    pub(super) fn is_nameless(&self) -> bool {
        self.name.as_deref().is_none_or(str::is_empty)
    }

    /// Whether both have no name, and are as far to the left and as wide. A field on a web
    /// page that has no name has an empty one before or after its first letter, and none at
    /// all otherwise. Fields below each other are often like this, so what it holds has to
    /// tell the rest.
    pub(super) fn is_as_nameless_as(&self, other: &Self) -> bool {
        self.is_nameless()
            && other.is_nameless()
            && self.same_source(other)
            && self.across.is_some()
            && self.across == other.across
    }

    /// With only one unlabelled field, a trailing button can change its width.
    /// This is evidence only together with the text, never permission to start typing.
    pub(super) fn is_same_row(&self, other: &Self) -> bool {
        let (Some([x, _]), Some([old, _])) = (self.across, other.across) else {
            return false;
        };
        let top = |field: &Self| field.vertical.map(|[y, _]| y);
        top(self).is_some()
            && top(self) == top(other)
            && x == old
            && self.is_nameless()
            && other.is_nameless()
            && self.same_source(other)
            && (self.across == other.across || self.alone && other.alone)
    }

    /// An omitted value is not evidence that no letters arrived.
    pub(super) fn lacks_value(&self) -> bool {
        self.was_empty.is_none()
    }

    /// The same before anything was typed, so it has to hold the same too.
    pub(super) fn is_still(&self, other: &Self) -> bool {
        fn value(field: &FocusedField) -> &str {
            if field.is_hint { "" } else { &field.value }
        }
        let same = if other.is_only_one {
            self.is_only_one_like(other)
        } else {
            self.is_same_field(other)
        };
        same && self.lacks_value() == other.lacks_value() && value(self) == value(other)
    }

    /// The same, but it may be anywhere on the screen.
    pub(super) fn may_have_moved_from(&self, other: &Self) -> bool {
        self.same_source(other) && self.name == other.name
    }

    /// Whether this one, which has the keyboard now, is the one that was tapped. A field
    /// for a search gets narrower when "Cancel" appears beside it.
    pub(super) fn is_tapped(&self, tapped: &Self) -> bool {
        let left = |field: &Self| field.across.map(|[x, _]| x);
        (self.kind, &self.name, left(self)) == (tapped.kind, &tapped.name, left(tapped))
    }

    /// Whether it may be for a password, going by its name, its identifier and what it
    /// shows. `None` when its name does not say what it is for. A search field says that
    /// by its type.
    pub(super) fn is_for_a_secret(&self) -> Option<bool> {
        let name = self.name.as_deref();
        let mut says = [name, self.identifier.as_deref(), Some(&*self.value)]
            .into_iter()
            .flatten();
        if has_dots(self.kind, &self.value) || says.any(|text| names_a_secret(text) == Some(true)) {
            return Some(true);
        }
        if self.is_odd {
            return None;
        }
        match self.kind {
            Kind::SearchField => name.map_or(Some(false), names_a_secret),
            _ => name
                .filter(|name| says_a_purpose(name))
                .and_then(names_a_secret),
        }
    }
}

impl FocusedField {
    /// With the identifier of a later reading of the same field.
    pub(super) fn identified_by(self, later: &Self) -> Self {
        Self {
            was_empty: self.was_empty.zip(later.was_empty).map(|(a, b)| a && b),
            identifier: later.identifier.clone(),
            ..self
        }
    }

    /// Whether it may suggest how a text goes on, as for a search, an address or somebody to
    /// write to. `None` when nobody here can tell.
    pub(super) fn may_suggest(&self) -> Option<bool> {
        if self.kind == Kind::SearchField {
            return Some(true);
        }
        let name = self.name.as_deref().filter(|name| says_a_purpose(name))?;
        let mut says = [Some(name), self.identifier.as_deref()]
            .into_iter()
            .flatten();
        if says.any(names_suggestions) {
            return Some(true);
        }
        let is_plain = self.kind == Kind::TextField && !self.is_odd;
        (is_plain && !crate::risk::has_foreign_letters(name)).then_some(false)
    }
}

/// Going by its name or identifier, in English and Korean.
fn names_suggestions(text: &str) -> bool {
    const PARTS: [&str; 15] = [
        "address",
        "search",
        "website",
        "webpage",
        "email",
        "recipient",
        "location",
        "주소",
        "검색",
        "웹사이트",
        "링크",
        "이메일",
        "받는사람",
        "받는이",
        "수신",
    ];
    const WORDS: [&str; 7] = ["url", "uri", "web", "link", "to", "cc", "bcc"];
    let letters = without_signs(&text.to_lowercase());
    // `Add to note` is no field for a name.
    let is_whole = |word: &str| WORDS.contains(&word) && (word.len() > 2 || letters == word);
    PARTS.iter().any(|part| letters.contains(part)) || words(text).any(|word| is_whole(&word))
}

impl FocusedField {
    fn new(field: RawElement, app: u64) -> Self {
        let was_empty = field.value.as_ref().map(String::is_empty);
        let value = field.value.unwrap_or_default();
        Self {
            app,
            kind: Kind::of(field.traits.unwrap_or_default()),
            is_web: field.traits.unwrap_or_default() & WEB != 0,
            safari_editor: false,
            was_empty,
            is_hint: field.name.as_ref() == Some(&value),
            name: field.name,
            identifier: field.identifier,
            across: field.frame.map(|[x, _, width, _]| [x, width]),
            vertical: field.frame.map(|[_, y, _, height]| [y, height]),
            is_odd: field.is_odd,
            is_only_one: false,
            alone: false,
            by_left_edge: false,
            value,
        }
    }
}

impl std::fmt::Debug for FocusedField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusedField")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// What a screen says beside the keyboard on it, and where its cursor is. There is no text
/// in it, but it also tells when something changed that callers do not get.
pub(super) struct Rest {
    app: Option<String>,
    says: Vec<u64>,
    /// Of the same elements.
    kinds: Vec<Kind>,
    /// Of the same elements too.
    frames: Vec<Option<[f64; 4]>>,
    /// Which of them are called like an answer to a question.
    answers: Vec<bool>,
    cursor: usize,
    /// Where the keyboard on the screen begins, with the field right above it. `None`
    /// without a keyboard, or when its place is not certain.
    covered_from: Option<f64>,
}

/// Places do not count, because everything moves when the keyboard hides.
impl PartialEq for Rest {
    fn eq(&self, other: &Self) -> bool {
        (&self.app, &self.says, self.cursor) == (&other.app, &other.says, other.cursor)
    }
}

impl Rest {
    /// Whether this is the same screen as before, only without the keyboard that covered a
    /// part of it: everything is still there in the same order with the same cursor, and
    /// what came is in the covered part. Nothing that could
    /// be a window over the screen may have come.
    pub(super) fn only_lost_the_keyboard(&self, before: &Self) -> bool {
        let Some(from) = before.covered_from.filter(|_| self.covered_from.is_none()) else {
            return false;
        };
        if self.app != before.app || !names_an_app(self.app.as_deref()) {
            return false;
        }
        let mut old = before.says.iter().enumerate().peekable();
        let (mut kept, mut came) = (Vec::new(), Vec::new());
        for (i, says) in self.says.iter().enumerate() {
            match old.next_if(|(_, before)| *before == says) {
                Some((at, _)) if (i == self.cursor) != (at == before.cursor) => return false,
                Some(_) => kept.push(self.frames[i]),
                None => came.push(i),
            }
        }
        let was_covered = |&i: &usize| {
            let is_plain = matches!(
                self.kinds[i],
                Kind::Text | Kind::Button | Kind::Link | Kind::Heading
            );
            let Some(frame @ [_, y, _, h]) = self.frames[i] else {
                return false;
            };
            // What is over something else may be a window.
            let is_free =
                |other: &Option<[f64; 4]>| other.is_some_and(|other| !do_overlap(frame, other));
            is_plain && !self.answers[i] && y + h > from && kept.iter().all(is_free)
        };
        old.next().is_none() && came.iter().all(was_covered)
    }

    /// What is different later, only in kinds and numbers. One that says something else
    /// now counts as one that left and one that came.
    pub(super) fn differs_from(&self, before: &Self) -> String {
        let mut all: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        let count = |rest: &Self, kind: Kind, says: u64| {
            let same = |(k, s): &(&Kind, &u64)| (**k, **s) == (kind, says);
            rest.kinds.iter().zip(&rest.says).filter(same).count()
        };
        let mut seen = HashSet::new();
        for rest in [self, before] {
            for (&kind, &says) in rest.kinds.iter().zip(&rest.says) {
                if seen.insert(says) {
                    let (now, then) = (count(self, kind, says), count(before, kind, says));
                    let of = all.entry(kind.to_string()).or_default();
                    of.0 += now.saturating_sub(then);
                    of.1 += then.saturating_sub(now);
                }
            }
        }
        let mut what = Vec::new();
        if self.app != before.app {
            what.push("another app".to_owned());
        }
        for (kind, (came, left)) in all {
            if (came, left) != (0, 0) {
                what.push(format!("{kind} +{came} -{left}"));
            }
        }
        if what.is_empty() && self.says != before.says {
            what.push("another order".into());
        }
        if self.says.get(self.cursor) != before.says.get(before.cursor) {
            what.push("the cursor is in something else".into());
        }
        what.join(", ")
    }
}

impl RawTree {
    /// Compare AX roots without keeping a label that may repeat a secret.
    pub(super) fn app_mark(&self) -> u64 {
        KEY.hash_one(&self.app_name)
    }

    /// The same without what only a complete reading has.
    pub(super) fn without_identifiers(&self) -> Self {
        let mut tree = self.clone();
        tree.has_ids = false;
        tree.elements.iter_mut().for_each(|e| e.identifier = None);
        tree
    }

    /// A name or an identifier came in a form that is not known.
    pub(super) fn is_odd(&self) -> bool {
        self.elements.iter().any(|e| e.is_odd)
    }

    /// What it says without the keyboard, which hides while keys come from a computer and
    /// moves the rest. `None` when the reading is not complete or has no one cursor.
    pub(super) fn rest(&self) -> Option<Rest> {
        self.whole_rest().ok()
    }

    /// An error says why it is not certain what the screen says.
    pub(super) fn whole_rest(&self) -> Result<Rest, &'static str> {
        if self.elements.is_empty() {
            return Err("nothing was on the screen");
        }
        if self.has_gaps {
            return Err("a part could not be read");
        }
        if !self.has_ids {
            return Err("the identifiers did not come");
        }
        let kind = |e: &RawElement| Kind::of(e.traits.unwrap_or_default());
        let keyboard = self.places_of_keyboard();
        let mut on_keyboard = vec![false; self.elements.len()];
        for &i in &keyboard {
            on_keyboard[i] = true;
        }
        let beside = self
            .elements
            .iter()
            .enumerate()
            .filter_map(|(i, e)| (!on_keyboard[i]).then_some(e));
        let is_focused =
            |e: &RawElement| e.traits.unwrap_or_default() & FOCUSED != 0 && kind(e).is_field();
        let mut focused = beside.clone().enumerate().filter(|(_, e)| is_focused(e));
        let (Some((cursor, _)), None) = (focused.next(), focused.next()) else {
            return Err("not exactly one field had the cursor");
        };
        let count = self.elements.len() - keyboard.len();
        let mut says = Vec::with_capacity(count);
        let mut kinds = Vec::with_capacity(count);
        let mut frames = Vec::with_capacity(count);
        let mut answers = Vec::with_capacity(count);
        for e in beside {
            let kind = kind(e);
            says.push(sealed(kind, e.name.as_deref(), e.value.as_deref()));
            kinds.push(kind);
            frames.push(e.frame);
            answers.push(is_an_answer(e.name.as_deref()));
        }
        Ok(Rest {
            app: self.app_name.clone(),
            says,
            kinds,
            covered_from: self.covered_from(&keyboard, frames[cursor]),
            frames,
            answers,
            cursor,
        })
    }

    /// Where the part begins that these places of the keyboard cover, with a field of one
    /// line right above it, as the address of a browser.
    fn covered_from(&self, keyboard: &[usize], field: Option<[f64; 4]>) -> Option<f64> {
        /// The most between the two.
        const BETWEEN: f64 = 44.0;
        /// The most that one line is high.
        const LINE: f64 = 60.0;
        let mut tops = keyboard
            .iter()
            .map(|&i| self.elements[i].frame.map(|f| f[1]));
        let top = tops.next()??;
        let top = tops.try_fold(top, |top, y| Some(top.min(y?)))?;
        let [_, y, _, h] = field?;
        let is_attached = h <= LINE && y < top && (y + h - top).abs() <= BETWEEN;
        Some(if is_attached { y } else { top })
    }

    /// Where the keyboard is in the list: the nameless frame at the bottom of the screen
    /// with keys in it, those keys, and the words that it suggests right above. Nothing
    /// when that is not certain, such as for the keys of an app.
    fn places_of_keyboard(&self) -> Vec<usize> {
        /// Rounding in what the phone gives.
        const ABOUT: f64 = 1.0;
        let kind = |i: usize| Kind::of(self.elements[i].traits.unwrap_or_default());
        let is_empty = |text: &Option<String>| text.as_deref().is_none_or(str::is_empty);
        let Some((width, height)) = self.size else {
            return Vec::new();
        };
        let all = 0..self.elements.len();
        let mut candidates = None;
        let mut keys_in = |[x, y, w, h]: [f64; 4]| -> Vec<usize> {
            let is_in = |&i: &usize| {
                self.elements[i].frame.is_some_and(|[kx, ky, kw, kh]| {
                    kx >= x - ABOUT
                        && ky >= y - ABOUT
                        && kx + kw <= x + w + ABOUT
                        && ky + kh <= y + h + ABOUT
                })
            };
            let keys = candidates.get_or_insert_with(|| {
                all.clone()
                    .filter(|&i| kind(i) == Kind::Key)
                    .collect::<Vec<_>>()
            });
            keys.iter().copied().filter(is_in).collect()
        };
        let mut boards = all.clone().filter_map(|i| {
            let e = &self.elements[i];
            let frame @ [_, y, w, h] = e.frame?;
            let is_one = kind(i) == Kind::Unknown
                && is_empty(&e.name)
                && is_empty(&e.value)
                && w >= width - ABOUT
                && y + h >= height - ABOUT;
            if !is_one {
                return None;
            }
            let keys = keys_in(frame);
            (!keys.is_empty()).then_some((i, y, keys))
        });
        let (Some((board, top, keys)), None) = (boards.next(), boards.next()) else {
            return Vec::new();
        };
        let first = keys[0].min(board);
        let is_suggested = |&i: &usize| {
            let e = &self.elements[i];
            let ends = e.frame.map(|[_, y, _, h]| y + h);
            kind(i) == Kind::Button
                && is_empty(&e.identifier)
                && ends.is_some_and(|ends| (ends - top).abs() <= ABOUT)
        };
        let mut places: Vec<_> = (0..first).rev().take_while(is_suggested).collect();
        places.push(board);
        places.extend(keys);
        places
    }

    /// Where letters go, and the keyboard that is up, when no caller has looked. So
    /// everything has to be certain that a caller would see in a picture.
    pub(super) fn ready_field(self) -> Result<(FocusedField, Option<Layout>), Reason> {
        let keyboard = self.keyboard();
        self.input_field(true).map(|field| (field, keyboard))
    }

    /// Only a complete, stationary, uniquely focused field warrants another
    /// reading when AX omitted every identifier. Check the retry just as strictly.
    pub(super) fn check_id_retry(&self, before: &FocusedField) -> Result<(), Reason> {
        let now = match self.focus() {
            Focus::Password => return Err(Reason::SecureField),
            Focus::Unclear => return Err(Reason::FieldUnclear),
            Focus::Field(now) => now,
        };
        let valid = |axis: Option<[f64; 2]>| {
            axis.is_some_and(|[at, size]| at.is_finite() && size.is_finite() && size > 0.0)
        };
        if !before.has_identifier()
            || !before.alone
            || !now.alone
            || before.is_nameless()
            || before.is_for_a_secret() != Some(false)
            || now.is_for_a_secret() != Some(false)
            || !valid(before.across)
            || !valid(before.vertical)
        {
            return Err(Reason::FieldUnclear);
        }
        if now.app != before.app
            || now.kind != before.kind
            || now.is_web != before.is_web
            || now.name != before.name
            || now.across != before.across
            || now.vertical != before.vertical
            || (self.has_ids && now.identifier != before.identifier)
            || (!self.has_ids && self.elements.iter().any(|e| e.identifier.is_some()))
        {
            return Err(Reason::FieldChanged);
        }
        Ok(())
    }

    /// Connecting our keyboard hides the on-screen keys and can move the cursor.
    pub(super) fn after_arming(self, wanted: &FocusedField) -> Result<FocusedField, Reason> {
        if !self.has_ids {
            return Err(Reason::FieldUnclear);
        }
        let mut now = self.input_field(false)?;
        if now.identifier != wanted.identifier || !now.is_still(wanted) {
            return Err(Reason::FieldChanged);
        }
        now.safari_editor = wanted.safari_editor;
        Ok(now)
    }

    fn input_field(self, needs_keys: bool) -> Result<FocusedField, Reason> {
        if self.elements.is_empty() {
            return Err(Reason::KeyboardUnknown);
        }
        if !names_an_app(self.app_name.as_deref()) {
            return Err(Reason::CoveredBySystem);
        }
        let way = Orientation::for_input(self.orientation)?;
        if let Some(size) = self.size {
            way.check_size(size)?;
        }
        let has_keys = !needs_keys || self.has_keys();
        match self.focus() {
            Focus::Password => Err(Reason::SecureField),
            Focus::Field(field) if has_keys => match field.is_for_a_secret() {
                Some(false) => Ok(field),
                Some(true) => Err(Reason::SecureField),
                None => Err(Reason::FieldUnclear),
            },
            Focus::Field(_) | Focus::Unclear => Err(Reason::NoField),
        }
    }

    /// The one field that is at this point. Not when a text could not tell it from
    /// another one on this screen.
    pub(super) fn field_at(&self, point: Point) -> Result<Tapped, Reason> {
        let (width, height) = self.size.ok_or(Reason::FieldUnclear)?;
        let (px, py) = (point.x() * width, point.y() * height);
        let is_hit = |e: &&RawElement| {
            let is_on =
                |[x, y, w, h]: [f64; 4]| (x..=x + w).contains(&px) && (y..=y + h).contains(&py);
            Kind::of(e.traits.unwrap_or_default()).is_field() && e.frame.is_some_and(is_on)
        };
        let mut hit = self.elements.iter().filter(is_hit);
        let (Some(field), None) = (hit.next(), hit.next()) else {
            return Err(Reason::FieldUnclear);
        };
        let field = self.describe_field(field);
        let fields = self
            .elements
            .iter()
            .filter(|e| Kind::of(e.traits.unwrap_or_default()).is_field());
        let twins = fields.filter(|e| field.is_tapped(&FocusedField::new((*e).clone(), field.app)));
        match twins.count() {
            1 => Ok(Tapped {
                field,
                by: TappedBy::Point,
            }),
            _ => Err(Reason::SameFields),
        }
    }

    fn named_like<'a>(&'a self, field: &'a FocusedField) -> impl Iterator<Item = &'a RawElement> {
        self.elements.iter().filter(move |e| {
            Kind::of(e.traits.unwrap_or_default()) == field.kind && e.name == field.name
        })
    }

    /// Missing elements could hide another field with the same name or identifier.
    fn describe_field(&self, raw: &RawElement) -> FocusedField {
        let mut field = FocusedField::new(raw.clone(), self.app_mark());
        if !self.has_gaps {
            field.alone = names_an_app(self.app_name.as_deref()) && !self.has_other_fields();
            if field.is_nameless() {
                field.is_only_one = field.alone && field.has_identifier();
            } else {
                let unique = self.named_like(&field).nth(1).is_none();
                field.is_only_one = unique;
                field.by_left_edge = !field.is_only_one && !self.left_is_ambiguous(&field);
            }
        }
        field
    }

    fn field_traits(&self) -> impl Iterator<Item = u64> {
        self.elements
            .iter()
            .filter_map(|e| e.traits)
            .filter(|&traits| Kind::of(traits).is_field())
    }

    fn has_other_fields(&self) -> bool {
        self.field_traits().nth(1).is_some()
    }

    /// A missing cursor can come back. A web field or a second field rules out
    /// the address transition even in a reading without a cursor.
    fn check_address_fields(&self) -> Result<(), Reason> {
        let mut fields = self.field_traits();
        match (fields.next(), fields.next()) {
            (_, Some(_)) => Err(Reason::FieldUnclear),
            (Some(traits), _) if traits & WEB != 0 => Err(Reason::FieldChanged),
            _ => Ok(()),
        }
    }

    /// A missing cursor can reappear. Two matches cannot be told apart by their text.
    pub(super) fn is_ambiguous_after(&self, field: &FocusedField) -> bool {
        if field.safari_editor {
            return self.has_gaps || self.check_address_fields().is_err();
        }
        if field.is_nameless() {
            return field.is_only_one && (self.has_gaps || self.has_other_fields());
        }
        if self.has_gaps {
            return true;
        }
        if field.by_left_edge {
            self.left_is_ambiguous(field)
        } else {
            self.named_like(field).nth(1).is_some()
        }
    }

    /// A point can distinguish fields only while their left edges stay distinct.
    fn left_is_ambiguous(&self, field: &FocusedField) -> bool {
        let Some([left, _]) = field.across else {
            return true;
        };
        let mut found = false;
        for e in self.named_like(field) {
            let Some([x, ..]) = e.frame else {
                return true;
            };
            if x == left {
                if found {
                    return true;
                }
                found = true;
            } else if e.traits.unwrap_or_default() & FOCUSED != 0 {
                return true;
            }
        }
        false
    }

    pub(super) fn focus(&self) -> Focus {
        let is_focused = |e: &&RawElement| {
            let traits = e.traits.unwrap_or_default();
            traits & FOCUSED != 0 && Kind::of(traits).is_field()
        };
        let mut focused = self.elements.iter().filter(is_focused);
        // A full reading may reveal a password identifier even when the quick
        // one showed an ordinary field. A second cursor cannot hide that veto.
        if focused.clone().any(|field| {
            Kind::of(field.traits.unwrap_or_default()) == Kind::PasswordField
                || field.value.as_deref().is_some_and(is_only_dots)
                || [&field.name, &field.identifier]
                    .into_iter()
                    .flatten()
                    .any(|text| names_a_secret(text) == Some(true))
        }) {
            return Focus::Password;
        }
        match (focused.next(), focused.next()) {
            (Some(field), None) => Focus::Field(self.describe_field(field)),
            _ => Focus::Unclear,
        }
    }

    /// The one empty password field of an app, if a password may go into it and it has the
    /// cursor. When anything is not certain, there is none.
    pub(super) fn password_field(&self) -> Result<PasswordField, Reason> {
        let field = self.password_field_with_keys()?;
        if field.is_filled {
            return Err(Reason::PasswordField(
                "the password field may hold something already; empty it first",
            ));
        }
        Ok(field)
    }

    /// The same once keys went out, so it may hold something.
    pub(super) fn password_field_with_keys(&self) -> Result<PasswordField, Reason> {
        let not = |why| Err(Reason::PasswordField(why));
        if self.elements.is_empty() {
            return Err(Reason::KeyboardUnknown);
        }
        if !names_an_app(self.app_name.as_deref()) {
            return Err(Reason::CoveredBySystem);
        }
        if self.orientation.is_some_and(Orientation::is_landscape) {
            return Err(Reason::Landscape);
        }
        if let Some(why) = self.app_name.as_deref().and_then(vault::refuses_name) {
            return Err(Reason::NoPasswordHere(why));
        }
        let mut says = (self.elements.iter()).flat_map(|e| [&e.name, &e.value, &e.identifier]);
        if says.any(|text| text.as_deref().is_some_and(vault::names_apple_account)) {
            return Err(Reason::NoPasswordHere(
                "the screen is about the Apple account, and its password is never typed",
            ));
        }
        if self.has_gaps {
            return Err(Reason::Incomplete);
        }
        let traits = |e: &RawElement| e.traits.unwrap_or_default();
        let is_password = |e: &&RawElement| Kind::of(traits(e)) == Kind::PasswordField;
        let mut fields = self.elements.iter().filter(is_password);
        let (first, second) = (fields.next(), fields.next());
        let Some(field) = first else {
            return not("no field on the screen says that it is for a password");
        };
        if second.is_some() {
            return not("there is more than one password field on the screen");
        }
        if traits(field) & WEB != 0 {
            return Err(Reason::NoPasswordHere(
                "the password field is on a web page, and nobody can tell for certain which site asks",
            ));
        }
        let is_focused =
            |e: &&RawElement| traits(e) & FOCUSED != 0 && Kind::of(traits(e)).is_field();
        let mut focused = self.elements.iter().filter(is_focused);
        if !focused.next().is_some_and(|e| std::ptr::eq(e, field)) || focused.next().is_some() {
            return not("the password field does not have the cursor; tap it first");
        }
        // An empty one may give its name.
        let holds = field.value.as_deref().unwrap_or_default();
        let is_filled = !holds.is_empty() && field.name.as_deref() != Some(holds);
        let Some([x, _, width, _]) = field.frame else {
            return Err(Reason::Incomplete);
        };
        Ok(PasswordField {
            name: field.name.clone(),
            across: [x, width],
            is_filled,
        })
    }

    /// Whether a keyboard is on the screen.
    pub(super) fn has_keys(&self) -> bool {
        let is_key = |e: &RawElement| Kind::of(e.traits.unwrap_or_default()) == Kind::Key;
        self.elements.iter().any(is_key)
    }

    /// Which keyboard is up, going by the letters on its keys.
    pub(super) fn keyboard(&self) -> Option<Layout> {
        Layout::with_keys(|letter| {
            self.elements.iter().any(|e| {
                Kind::of(e.traits.unwrap_or_default()) == Kind::Key
                    && e.name
                        .as_deref()
                        .is_some_and(|name| name.eq_ignore_ascii_case(letter))
            })
        })
    }

    /// The same for a password, which nobody can check afterwards. So the letters have to be in
    /// the places of an English keyboard, and keys with other letters are refused.
    pub(super) fn keyboard_for_password(&self) -> Result<Option<Layout>, Reason> {
        let keyboard = self.keyboard();
        let letters = self.letter_keys();
        match keyboard {
            Some(Layout::English) if !is_qwerty(&letters) => Err(Reason::KeyboardUnknown),
            None if !letters.is_empty() => Err(Reason::KeyboardUnknown),
            known => Ok(known),
        }
    }

    /// Every key on the screen with one letter, and where it is.
    fn letter_keys(&self) -> Vec<(char, Option<[f64; 4]>)> {
        let is_key = |e: &&RawElement| Kind::of(e.traits.unwrap_or_default()) == Kind::Key;
        let letter = |e: &RawElement| {
            let mut chars = e.name.as_deref()?.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_alphabetic() => Some((c.to_ascii_lowercase(), e.frame)),
                _ => None,
            }
        };
        let keys = self.elements.iter().filter(is_key);
        keys.filter_map(letter).collect()
    }
}

/// Whether these are the letters of an English keyboard: each once, in its row and in order.
fn is_qwerty(keys: &[(char, Option<[f64; 4]>)]) -> bool {
    let mut above = f64::NEG_INFINITY;
    let mut count = 0;
    for row in ["qwertyuiop", "asdfghjkl", "zxcvbnm"] {
        let mut left = f64::NEG_INFINITY;
        let mut lowest = above;
        for letter in row.chars() {
            let mut same = keys.iter().filter(|(c, _)| *c == letter);
            let (Some((_, Some([x, y, ..]))), None) = (same.next(), same.next()) else {
                return false;
            };
            if *x <= left || *y <= above {
                return false;
            }
            left = *x;
            lowest = lowest.max(*y);
            count += 1;
        }
        above = lowest;
    }
    count == keys.len()
}

/// What a reading says about the screen as a whole, without anything that is on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Surface {
    /// None for an app. A blank root alone cannot distinguish Home from a cover.
    pub overlay: Option<Overlay>,
    /// `None` when the reading may have left it out.
    pub keyboard: Option<Keys>,
}

/// A hint for state only. Input and redaction use the root and card trait
/// directly, even on a partial or contradictory reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Overlay {
    System,
    ControlCenter,
    NotificationCenter,
    Alert,
    Siri,
    AppSwitcher,
}

/// Use the same evidence in a raw dump and in a reading cleared for delivery.
/// A notification can mention any of these names. Ignore ordinary text,
/// button titles, app icons and individual controls that can be customized.
fn overlay<'a>(
    root: Option<&str>,
    cards: bool,
    complete: bool,
    elements: impl Iterator<Item = (Kind, Option<&'a str>, Option<&'a str>)>,
) -> Option<Overlay> {
    if names_an_app(root) {
        return None;
    }
    if cards {
        return Some(Overlay::AppSwitcher);
    }
    if !complete || root.is_none() {
        return Some(Overlay::System);
    }
    let mut found = None;
    let mut note = |what| {
        found = match found {
            Some(old) if old != what => Some(Overlay::System),
            _ => Some(what),
        };
    };
    let (mut allow, mut deny) = (false, false);
    for (kind, name, id) in elements {
        let name = name.unwrap_or_default().trim();
        if matches!(kind, Kind::Unknown | Kind::Heading) {
            match id {
                Some("ControlCenter") => note(Overlay::ControlCenter),
                Some("NotificationCenter") => note(Overlay::NotificationCenter),
                Some("SystemAlert") => note(Overlay::Alert),
                Some("Siri") => note(Overlay::Siri),
                _ => {}
            }
        }
        if kind == Kind::Heading {
            match name {
                "Control Center" | "제어 센터" => note(Overlay::ControlCenter),
                "Notification Center" | "알림 센터" => note(Overlay::NotificationCenter),
                "Siri" | "시리" => note(Overlay::Siri),
                _ => {}
            }
        } else if kind == Kind::Button {
            match name {
                "Allow"
                | "Allow Once"
                | "Allow While Using App"
                | "허용"
                | "한 번 허용"
                | "앱을 사용하는 동안 허용" => allow = true,
                "Don’t Allow" | "Don't Allow" | "허용 안 함" => deny = true,
                _ => {}
            }
        }
    }
    if allow && deny {
        note(Overlay::Alert);
    }
    Some(found.unwrap_or(Overlay::System))
}

/// The keyboard on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keys {
    /// There is none.
    None,
    Known(Layout),
    /// Another one, such as numbers.
    Other,
}

impl RawTree {
    pub(super) fn is_of_an_app(&self) -> bool {
        names_an_app(self.app_name.as_deref())
    }

    /// Check the whole dump before any truncation or filtering of cards.
    pub(crate) fn is_app_list(&self) -> bool {
        !self.is_of_an_app()
            && self
                .elements
                .iter()
                .any(|e| e.traits.unwrap_or_default() & CARD != 0)
    }

    /// May be used without keeping any text, keyboard or orientation.
    pub(super) fn overlay(&self) -> Option<Overlay> {
        overlay(
            self.app_name.as_deref(),
            self.is_app_list(),
            self.has_ended && !self.has_gaps && self.elements.len() <= MOST_ELEMENTS,
            self.elements.iter().map(|e| {
                (
                    Kind::of(e.traits.unwrap_or_default()),
                    e.name.as_deref(),
                    e.identifier.as_deref(),
                )
            }),
        )
    }

    /// `None` when it has nothing, as some readings do for no known reason.
    pub(crate) fn surface(&self) -> Option<Surface> {
        if self.elements.is_empty() {
            return None;
        }
        let is_key = |e: &RawElement| Kind::of(e.traits.unwrap_or_default()) == Kind::Key;
        let keyboard = match self.elements.iter().any(is_key) {
            true => Some(self.keyboard().map_or(Keys::Other, Keys::Known)),
            false => (!self.has_gaps).then_some(Keys::None),
        };
        Some(Surface {
            overlay: self.overlay(),
            keyboard,
        })
    }
}

impl Tree {
    /// Keep the original capture time. Each delivery still has its own
    /// references and acknowledgement, even for an identical screen.
    pub(super) fn redeliver(&self) -> Self {
        Self {
            screen_id: next_screen(),
            told: Told::default(),
            ..self.clone()
        }
    }

    /// The same for what a caller got.
    pub(crate) fn surface(&self) -> Option<Surface> {
        if self.elements.is_empty() {
            return None;
        }
        let keys = || self.elements.iter().filter(|e| e.kind == Kind::Key);
        let has_all = self.has_everything();
        let layout = Layout::with_keys(|letter| {
            let mut names = keys().filter_map(|e| e.name.as_deref());
            names.any(|name| name.eq_ignore_ascii_case(letter))
        });
        let keyboard = match (layout, keys().next()) {
            (Some(layout), _) => Some(Keys::Known(layout)),
            (None, Some(_)) => has_all.then_some(Keys::Other),
            (None, None) => has_all.then_some(Keys::None),
        };
        Some(Surface {
            overlay: overlay(
                self.app.name.as_deref(),
                self.is_app_list(),
                self.has_ended() && has_all,
                self.elements
                    .iter()
                    .map(|e| (e.kind, e.name.as_deref(), e.identifier.as_deref())),
            ),
            keyboard,
        })
    }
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
    /// The name or the identifier came in a form that is not known.
    pub is_odd: bool,
    /// What the phone itself calls it, for [`Device::focus`](super::Device::focus).
    pub handle: Option<Vec<u8>>,
}

/// Whether the reader got to know what was read.
#[derive(Debug, Clone, Default)]
pub struct Told(Arc<AtomicBool>);

impl Told {
    pub fn set(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub(super) fn is_set(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// It says nothing about the screen.
impl PartialEq for Told {
    fn eq(&self, _: &Self) -> bool {
        true
    }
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
    /// Decided while withheld values are still available for comparison.
    #[serde(skip)]
    pub(super) repeats_withheld: bool,
    /// What was in front all the time while this was read, as the phone said right before
    /// and after. `None` when that changed.
    #[serde(skip)]
    pub front: Option<Front>,
    #[serde(skip)]
    pub told: Told,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    Portrait,
    /// Named as in iOS: the Home button would be on the left.
    LandscapeLeft,
    LandscapeRight,
    UpsideDown,
}

impl Orientation {
    pub(crate) fn is_landscape(self) -> bool {
        matches!(self, Self::LandscapeLeft | Self::LandscapeRight)
    }

    pub(crate) fn for_input(value: Option<Self>) -> Result<Self, Reason> {
        match value {
            None | Some(Self::UpsideDown) => Err(Reason::OrientationUnknown),
            Some(way) => Ok(way),
        }
    }

    /// AX frames and caller coordinates are in the interface. The digitizer
    /// counts from the top left of the upright phone. In landscape_left its
    /// bottom edge is the left edge of the interface.
    pub(super) fn digitizer(self, point: Point) -> Point {
        let (x, y) = (point.x(), point.y());
        match self {
            Self::Portrait => point,
            Self::LandscapeLeft => Point::new(y, 1.0 - x).unwrap(),
            Self::LandscapeRight => Point::new(1.0 - y, x).unwrap(),
            Self::UpsideDown => unreachable!("checked before input"),
        }
    }

    pub(super) fn check_size(self, (width, height): (f64, f64)) -> Result<(), Reason> {
        if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
            return Err(Reason::OffScreen);
        }
        if self.is_landscape() != (width > height) {
            return Err(Reason::Landscape);
        }
        Ok(())
    }
}

impl Size {
    pub(crate) fn direction(&self) -> Result<Orientation, Reason> {
        let way = Orientation::for_input(self.orientation)?;
        way.check_size(self.width.zip(self.height).ok_or(Reason::OffScreen)?)?;
        Ok(way)
    }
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
    /// Which of `name` and `identifier` are left out, because they contain the value
    /// that is withheld here, or a password from elsewhere on the screen.
    pub withheld: Vec<&'static str>,
    pub raw: Bits,
    /// How far along a slider is, from 0 to 100. Only for moving it, because the value
    /// of what has no known type is withheld.
    #[serde(skip)]
    pub(crate) percent: Option<f64>,
    /// Made by [`sealed`], also of what is hidden from callers.
    #[serde(skip)]
    says: u64,
    /// What a field holds, made the same way. `None` for anything else, and for what is or
    /// may be a password.
    #[serde(skip)]
    holds: Option<u64>,
    #[serde(skip)]
    pub(super) handle: Option<Vec<u8>>,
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

/// What is in the same place as something to tap. It says nothing of its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overlap {
    pub kind: Kind,
    /// X, y, width and height in whole points.
    pub frame: [i32; 4],
    /// Where the tap would have gone.
    pub aim: Aim,
}

/// What the iPhone says of the point to tap in an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aim {
    /// A point of its own.
    Own,
    /// Only the middle, which it may give for any element. So it does not say that nothing
    /// is over it.
    Middle,
    /// None that lies in the element, so the middle was used.
    Missing,
}

impl Aim {
    fn of(element: &Element, tap: Place) -> Self {
        if tap.source == Source::Center {
            return Self::Missing;
        }
        let is_middle = |frame: Frame| {
            let x = frame.x + frame.width / 2.0;
            let y = frame.y + frame.height / 2.0;
            (tap.x - x).abs() <= ROUNDING && (tap.y - y).abs() <= ROUNDING
        };
        match element.frame.is_some_and(is_middle) {
            true => Self::Middle,
            false => Self::Own,
        }
    }
}

impl std::fmt::Display for Overlap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [x, y, width, height] = self.frame;
        write!(
            f,
            "{} at {x},{y}, {width} wide and {height} high. {}",
            self.kind,
            match self.aim {
                Aim::Own => "The point that the iPhone gives for the tap is in there too",
                Aim::Middle => "For the tap, the iPhone only gives the middle",
                Aim::Missing => "The iPhone gives no point for the tap",
            }
        )
    }
}

/// A field is under a button only if it is this many times as large.
const LARGER: f64 = 2.0;
/// A field for a few lines is at most this high. A question of an app does not fit into it.
const LOW: f64 = 120.0;
/// So many keys make a keyboard.
const KEYBOARD: usize = 10;
/// The most points above the first row of keys.
const SUGGESTIONS: f64 = 80.0;
/// So many points of a list have to be off the screen. An effect may go a little over it.
const CUT_OFF: f64 = 20.0;
/// Its pages scroll below its own bars, and cannot come over them. In another app, a page
/// may lie over the buttons of the app.
const SAFARI: &str = "com.apple.mobilesafari";
const MAPS: &str = "com.apple.Maps";
/// The list in Maps began 16 points above the search field, and ended 8 points above the
/// bottom of the screen.
const AROUND_SEARCH: f64 = 24.0;
/// Frames may miss each other by so many points. On an iPhone, the last row of keys ended a
/// third of a point below what is around all keys.
const ROUNDING: f64 = 1.0;

impl Frame {
    fn area(self) -> f64 {
        self.width * self.height
    }

    /// Whether all of `other` is in it, but for [`ROUNDING`].
    fn holds(self, other: Self) -> bool {
        self.x <= other.x + ROUNDING
            && self.y <= other.y + ROUNDING
            && other.x + other.width <= self.x + self.width + ROUNDING
            && other.y + other.height <= self.y + self.height + ROUNDING
    }

    #[expect(clippy::cast_possible_truncation, reason = "it is only shown")]
    fn rounded(self) -> [i32; 4] {
        [self.x, self.y, self.width, self.height].map(|n| n.round() as i32)
    }

    fn has(&self, place: Place) -> bool {
        self.covers(place.x, place.y)
    }

    pub(super) fn covers(&self, x: f64, y: f64) -> bool {
        (self.x..=self.x + self.width).contains(&x) && (self.y..=self.y + self.height).contains(&y)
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

impl Element {
    /// Whether this is only a text, and all of it lies in this low field. An app can write
    /// there what the field is for, and such a text takes no taps.
    fn is_hint_in(&self, field: &Self) -> bool {
        let is_open = matches!(field.kind, Kind::TextField | Kind::SearchField);
        let (Some(text), Some(around)) = (self.frame, field.frame) else {
            return false;
        };
        self.kind == Kind::Text
            && is_open
            && self.is_web() == field.is_web()
            && around.height <= LOW
            && around.holds(text)
    }

    /// Whether it is a part of a web page.
    fn is_web(&self) -> bool {
        self.raw.bits.iter().any(|bit| 1 << bit == WEB)
    }
}

/// What a screen says. It is kept for a while, so there is no text in it.
#[derive(Clone, PartialEq)]
pub(super) struct Says(pub(super) Option<Orientation>, Vec<u64>);

/// Only compared in this process, never sent with the list.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChoiceLayout(u64);

/// What the text fields of a screen hold, also where callers do not get it. It is only kept
/// in memory, and there is no text in it.
#[derive(Clone)]
pub(super) struct Holds(Vec<Option<u64>>);

impl Holds {
    /// Whether a field holds something else in `now`. Passwords are never compared: `now`
    /// has to be complete, because only the identifier says of some fields that they are for
    /// one.
    pub(super) fn is_other_in(&self, now: &Self) -> bool {
        let mut both = self.0.iter().zip(&now.0);
        both.any(|both| matches!(both, (Some(before), Some(now)) if before != now))
    }
}

/// Nobody can try out texts against a hash, because this is new each time this program
/// starts.
static KEY: LazyLock<RandomState> = LazyLock::new(RandomState::new);

/// For comparing a text later without keeping it.
pub(super) fn hidden_mark(text: &str) -> u64 {
    KEY.hash_one(text)
}

fn names_an_app(name: Option<&str>) -> bool {
    let name = name.unwrap_or_default();
    !name.chars().all(|c| c.is_whitespace() || is_hidden(c))
}

fn do_overlap([ax, ay, aw, ah]: [f64; 4], [bx, by, bw, bh]: [f64; 4]) -> bool {
    ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah
}

/// What the buttons of windows are called that ask something, in English and Korean.
fn is_an_answer(name: Option<&str>) -> bool {
    const ANSWERS: [&str; 18] = [
        "ok",
        "cancel",
        "allow",
        "allow once",
        "don't allow",
        "yes",
        "no",
        "delete",
        "continue",
        "확인",
        "취소",
        "허용",
        "한 번 허용",
        "허용 안 함",
        "예",
        "아니요",
        "삭제",
        "계속",
    ];
    let name = name
        .unwrap_or_default()
        .trim()
        .replace('\u{2019}', "'")
        .to_lowercase();
    ANSWERS.contains(&&*name)
}

fn sealed(kind: Kind, name: Option<&str>, value: Option<&str>) -> u64 {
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
    pub(crate) fn new(raw: RawTree, quick: bool, front: Option<&Front>) -> Self {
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
        let mut elements = Vec::with_capacity(raw.elements.len());
        let mut secrets = Vec::new();
        let mut withheld = Vec::new();
        for (i, element) in raw.elements.into_iter().enumerate() {
            let (element, hidden) = Element::new(i + 1, element, raw.size, raw.has_ids);
            match hidden {
                Some((value, true)) => secrets.push(value),
                Some((value, false)) if quick => withheld.push(value),
                _ => {}
            }
            elements.push(element);
        }
        elements.truncate(MOST_ELEMENTS);
        let mut app = App {
            name: raw.app_name,
            bundle_id: match front {
                Some(Front::App(id)) => Some(id.clone()),
                _ => None,
            },
        };
        let mut repeats_withheld = false;
        if let Some(secrets) = Secrets::of(&secrets) {
            app.name.take_if(|text| secrets.are_in(text));
            // The original bundle ID also occurs in the monitored foreground.
            repeats_withheld = app.bundle_id.take_if(|id| secrets.are_in(id)).is_some();
            for element in &mut elements {
                let is_key = element.kind == Kind::Key;
                element.leave_out(|what, text| {
                    // A key that lost its name would tell what was typed.
                    let is_known = is_key && what != "value" && is_name_of_a_key(text);
                    !is_known && secrets.are_in(text)
                });
            }
        }
        // A value on an unlabelled control can be a PIN too. Preserve the
        // ordinary display rules, but never retain a second copy for replay.
        if let Some(hidden) = Secrets::of(&withheld) {
            let labels = elements
                .iter()
                .flat_map(|e| [&e.name, &e.identifier, &e.value]);
            repeats_withheld |= [&app.name, &app.bundle_id]
                .into_iter()
                .chain(labels)
                .flatten()
                .any(|text| hidden.are_in(text));
        }
        let arrived = raw.arrived.unwrap_or_else(OffsetDateTime::now_utc);
        Self {
            front: front.cloned(),
            told: Told::default(),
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
            app,
            repeats_withheld,
            screen: Size {
                width: raw.size.map(|(width, _)| width),
                height: raw.size.map(|(_, height)| height),
                orientation: raw.orientation,
            },
            elements,
        }
    }

    pub fn has_all_elements(&self) -> bool {
        !self.missing.contains(&"elements")
    }

    /// Also nothing was left out because it was changing.
    pub(crate) fn has_everything(&self) -> bool {
        self.has_all_elements() && !self.warnings.contains(&LEFT_OUT)
    }

    /// A complete reading of the app or Home, with no cleanup warning.
    pub(super) fn is_known_screen(&self) -> bool {
        if !self.complete || !self.warnings.is_empty() {
            return false;
        }
        match &self.front {
            Some(Front::App(_)) => self.app.bundle_id.is_some() && self.is_of_an_app(),
            // A space is the observed system surface name. A blank name
            // alone never identifies Home over an app or a switcher card.
            Some(Front::Home) => {
                self.app
                    .name
                    .as_ref()
                    .is_some_and(|name| name.trim().is_empty())
                    && !self.is_app_list()
            }
            _ => false,
        }
    }

    /// An exact comparison of what this reader could see, including names,
    /// identifiers and geometry. Ignore the new reading's ID and time. Neither
    /// private field values nor the phone's handles participate in the comparison.
    pub(super) fn public_sample(&self, how: &Read) -> Option<u64> {
        if !self.is_known_screen() {
            return None;
        }
        let visible = (
            &how.reader,
            &how.keep_out,
            &self.app,
            &self.screen,
            &self.elements,
        );
        Some(KEY.hash_one(serde_json::to_vec(&visible).ok()?))
    }

    /// Keeps only what an earlier reading also had, and says whether that was all.
    pub(super) fn keep_shared(&mut self, earlier: &Self) -> bool {
        let all = self.elements.len();
        if self.app.name == earlier.app.name {
            let seen: HashSet<_> = earlier.elements.iter().map(Element::shown).collect();
            self.elements.retain(|e| seen.contains(&e.shown()));
        } else {
            self.elements.clear();
        }
        if self.elements.len() == all {
            return true;
        }
        let left: HashSet<_> = self.elements.iter().map(|e| e.id.clone()).collect();
        for element in &mut self.elements {
            element.parent.take_if(|parent| !left.contains(parent));
        }
        self.warnings.push(LEFT_OUT);
        false
    }

    /// Leaves everything else out, and says so. `keep` may change what stays.
    pub(crate) fn keep_only(&mut self, why: &'static str, keep: impl FnMut(&mut Element) -> bool) {
        self.elements.retain_mut(keep);
        for element in &mut self.elements {
            // It could be one that was left out.
            element.parent = None;
        }
        self.warnings.push(why);
    }

    /// Gives the elements that are left the references of a screen with nothing else on it.
    pub(crate) fn number_again(&mut self) {
        for (element, number) in self.elements.iter_mut().zip(1..) {
            element.id = format!("e{number}");
        }
    }

    /// The phone confirmed that it stopped reading its screen.
    pub(crate) fn has_ended(&self) -> bool {
        !self.warnings.contains(&UNCONFIRMED)
    }

    /// Compare the selected and resulting AX roots, including when the
    /// selection came from a delivered screen. Never retain the name.
    pub(super) fn app_mark(&self) -> u64 {
        KEY.hash_one(&self.app.name)
    }

    /// Whether this shows an app. For the Home Screen, Control Center, Notification
    /// Center and the app switcher, a phone gave a name of only a space, also while it
    /// still said that the app below was in front.
    pub(crate) fn is_of_an_app(&self) -> bool {
        names_an_app(self.app.name.as_deref())
    }

    /// Whether this shows the list of open apps. On a phone, everything on it had this
    /// trait, also in a quick reading. An app, the Home Screen and Control Center did not.
    pub(super) fn is_app_list(&self) -> bool {
        let is_card = |e: &Element| e.raw.bits.iter().any(|bit| 1 << bit == CARD);
        !self.is_of_an_app() && self.elements.iter().any(is_card)
    }

    /// Whether [`Control::tap_read`](super::Control::tap_read) takes this for the same
    /// screen, wherever its elements are.
    pub fn says_the_same(&self, other: &Self) -> bool {
        self.screen.orientation == other.screen.orientation
            && self.elements.len() == other.elements.len()
            && self
                .elements
                .iter()
                .map(|e| e.says)
                .eq(other.elements.iter().map(|e| e.says))
    }

    /// Two readings that say the same are equal, also when a clock, a timer or a
    /// percentage went on.
    pub(super) fn says(&self) -> Says {
        Says(
            self.screen.orientation,
            self.elements.iter().map(|e| e.says).collect(),
        )
    }

    /// A process-local comparison of the screen, including its geometry.
    /// No elements, identifiers, field values or labels leave the reading.
    pub(super) fn layout(&self) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let mut state = KEY.build_hasher();
        self.screen.direction().ok()?.hash(&mut state);
        self.screen.width?.to_bits().hash(&mut state);
        self.screen.height?.to_bits().hash(&mut state);
        for e in &self.elements {
            (e.says, e.geometry()).hash(&mut state);
        }
        Some(state.finish())
    }

    /// The positions and public state that a numbered list was based on.
    /// Unlike `layout`, this must not depend on any withheld value.
    pub(crate) fn choice_layout(&self) -> ChoiceLayout {
        use std::hash::{Hash, Hasher};
        let mut state = KEY.build_hasher();
        self.app.name.hash(&mut state);
        self.screen.width.map(f64::to_bits).hash(&mut state);
        self.screen.height.map(f64::to_bits).hash(&mut state);
        for e in &self.elements {
            (e.on, e.geometry()).hash(&mut state);
            // A clock in plain text can advance. On controls, "9:00" and
            // "10:00" can be different appointments at the same two points.
            if !matches!(e.kind, Kind::Text | Kind::Heading) {
                (e.kind, &e.name, &e.value).hash(&mut state);
            }
        }
        ChoiceLayout(state.finish())
    }

    /// The same for what callers get, so that no answer depends on the rest.
    pub(super) fn shows(&self) -> Says {
        let shows = |e: &Element| {
            let says = sealed(e.kind, e.name.as_deref(), e.value.as_deref());
            let is_withheld = e.value_status == ValueStatus::Withheld;
            KEY.hash_one((says, is_withheld, e.withheld.contains(&"name")))
        };
        Says(
            self.screen.orientation,
            self.elements.iter().map(shows).collect(),
        )
    }

    pub(super) fn holds(&self) -> Holds {
        Holds(self.elements.iter().map(|e| e.holds).collect())
    }

    /// Where the only element with the cursor is in the list.
    pub(super) fn cursor(&self) -> Option<usize> {
        let mut with = self.elements.iter().enumerate();
        let mut with = with.by_ref().filter(|(_, e)| e.focused == Some(true));
        match (with.next(), with.next()) {
            (Some((place, _)), None) => Some(place),
            _ => None,
        }
    }

    pub(super) fn is_quick(&self) -> bool {
        self.not_requested.contains(&"identifier")
    }

    /// Bucket frames in reading order. Clamping both ends and the tap to the
    /// same cells keeps the index conservative even for off-screen frames.
    pub(crate) fn batch_points(&self) -> impl Fn(&Element) -> Result<Point, Reason> {
        let side = self.elements.len().isqrt().clamp(1, 64);
        let cell = move |x: f64, extent: Option<f64>| {
            ((x / extent.unwrap_or(1.) * side as f64) as usize).min(side - 1)
        };
        let column = move |x| cell(x, self.screen.width);
        let row = move |y| cell(y, self.screen.height);
        let mut cells = vec![Vec::new(); side * side];
        // Bound memory on screens full of large overlapping containers.
        // In that case the ordinary ordered scan is cheaper than replication.
        let mut budget = 16 * self.elements.len();
        for (i, e) in self.elements.iter().enumerate() {
            let Some(f) = e.frame else { continue };
            let columns = column(f.x)..=column(f.x + f.width);
            let rows = row(f.y)..=row(f.y + f.height);
            let size = columns.clone().count() * rows.clone().count();
            if size > budget {
                cells.clear();
                break;
            }
            budget -= size;
            for y in rows {
                for x in columns.clone() {
                    cells[y * side + x].push(i);
                }
            }
        }
        move |e| {
            if e.enabled == Some(false) {
                return Err(Reason::Disabled);
            }
            if cells.is_empty() {
                return self.place_of(e, true);
            }
            self.place_among(e, true, |tap| {
                let bucket = &cells[row(tap.y) * side + column(tap.x)];
                bucket.iter().map(|&i| &self.elements[i])
            })
        }
    }

    /// Where to tap this element: the point that the iPhone gives for it, or the middle. The
    /// list does not say what is on top, so nothing else may be at that point, but for what is
    /// [`Self::is_under`] it and for its [`hint`](Element::is_hint_in). No other point is tried instead.
    pub fn point_of(&self, element: &Element) -> Result<Point, Reason> {
        if element.enabled == Some(false) {
            return Err(Reason::Disabled);
        }
        self.place_of(element, true)
    }

    /// Focus needs the same screen coordinates, but nothing is pressed through an overlay.
    pub(crate) fn place_of(&self, element: &Element, touching: bool) -> Result<Point, Reason> {
        self.place_among(element, touching, |_| self.elements.iter())
    }

    fn place_among<'a, I: Iterator<Item = &'a Element>>(
        &'a self,
        element: &Element,
        touching: bool,
        candidates: impl FnOnce(Place) -> I,
    ) -> Result<Point, Reason> {
        let tap = element.tap.ok_or(Reason::OffScreen)?;
        let (Some(width), Some(height)) = (self.screen.width, self.screen.height) else {
            return Err(Reason::OffScreen);
        };
        self.screen.direction()?;
        if touching {
            self.check_overlap(element, tap, candidates(tap))?;
        }
        Point::new(tap.x / width, tap.y / height).map_err(|_| Reason::OffScreen)
    }

    fn check_overlap<'a>(
        &self,
        element: &Element,
        tap: Place,
        mut candidates: impl Iterator<Item = &'a Element>,
    ) -> Result<(), Reason> {
        let over = candidates.find(|e| {
            let is_there = e.id != element.id && e.frame.is_some_and(|frame| frame.has(tap));
            is_there && !self.is_under(e, element) && !e.is_hint_in(element)
        });
        if let Some(over) = over {
            return Err(Reason::Overlapped(Overlap {
                kind: over.kind,
                frame: over.frame.map(Frame::rounded).unwrap_or_default(),
                aim: Aim::of(element, tap),
            }));
        }
        Ok(())
    }

    /// Everything that the list has at this point.
    pub(crate) fn at(&self, point: Point) -> impl Iterator<Item = &Element> {
        let size = self.screen.width.zip(self.screen.height);
        let place = size.map(|(width, height)| (point.x() * width, point.y() * height));
        let is_there =
            move |e: &&Element| place.zip(e.frame).is_some_and(|((x, y), f)| f.covers(x, y));
        self.elements.iter().filter(is_there)
    }

    /// Whether `other` is surely below something that is tapped, although both are in the
    /// same place.
    fn is_under(&self, other: &Element, tapped: &Element) -> bool {
        let is_in_safari = self.app.bundle_id.as_deref() == Some(SAFARI);
        if is_in_safari && other.is_web() && !tapped.is_web() {
            return true;
        }
        if self.is_over_maps_list(other, tapped) {
            return true;
        }
        let is_control = matches!(tapped.kind, Kind::Button | Kind::Key);
        let (Some(below), Some(above)) = (other.frame, tapped.frame) else {
            return false;
        };
        if !is_control || !below.holds(above) {
            return false;
        }
        match other.kind {
            // A bar lies over a long text, and a button to clear it lies in a field. Under a
            // field, no one could reach them.
            Kind::TextField | Kind::SearchField => below.area() >= LARGER * above.area(),
            // What groups the keys of the keyboard, or a part of a list that was scrolled
            // under a bar.
            Kind::Unknown => self.is_keyboard(other, below) || self.is_cut_off(below, above),
            Kind::Heading => self.is_maps_title(other, below, tapped, above),
            _ => false,
        }
    }

    /// Maps also shows a card without a search field. Its title spans both buttons.
    /// Close comes immediately before the heading in the reading, at its right edge.
    /// Only the plain heading can be discounted. Check everything else at the tap.
    fn is_maps_title(&self, title: &Element, bar: Frame, close: &Element, button: Frame) -> bool {
        if self.app.bundle_id.as_deref() != Some(MAPS)
            || close.kind != Kind::Button
            || !matches!(close.name.as_deref(), Some("Close" | "닫기"))
            || close.raw.bits != [0, PLAIN]
            || title.raw.bits != [16, PLAIN]
            || title.name.as_deref().is_none_or(str::is_empty)
            || title.value_status != ValueStatus::Absent
            || !title.tap.is_some_and(|p| bar.has(p) && !button.has(p))
        {
            return false;
        }
        let Some(width) = self.screen.width else {
            return false;
        };
        let inset = bar.x + bar.width - (button.x + button.width);
        // A short, nearly screen-wide row and a square button, in points.
        if bar.width < 0.8 * width
            || bar.height > 2.0 * button.height
            || !(28.0..=56.0).contains(&button.width)
            || (button.height - button.width).abs() > ROUNDING
            || !(0.0..=32.0).contains(&inset)
        {
            return false;
        }
        let adjacent = self
            .elements
            .windows(2)
            .any(|pair| pair[0].id == close.id && pair[1].id == title.id);
        let in_bar = |e: &&Element| e.kind == Kind::Button && e.frame.is_some_and(|f| bar.holds(f));
        adjacent
            && !self.elements.iter().any(|e| e.kind == Kind::SearchField)
            && self.elements.iter().filter(in_bar).count() == 2
    }

    /// The search field of Maps lies over the list of what was found. That list is one
    /// element, from a little above the field to the bottom of the screen. Elsewhere the
    /// same may be a dialog, so this is only for Maps.
    fn is_over_maps_list(&self, list: &Element, tapped: &Element) -> bool {
        if self.app.bundle_id.as_deref() != Some(MAPS)
            || list.kind != Kind::Unknown
            || !list.raw.bits.iter().all(|bit| *bit == PLAIN)
        {
            return false;
        }
        let Some(field) = self.search_field() else {
            return false;
        };
        let (Some(frame), Some(bar), Some(height)) = (list.frame, field.frame, self.screen.height)
        else {
            return false;
        };
        let begins = bar.y - frame.y;
        let ends = height - (frame.y + frame.height);
        if !(frame.holds(bar) && begins <= AROUND_SEARCH && ends <= AROUND_SEARCH) {
            return false;
        }
        // The search field itself, or a button in it or beside it.
        let is_beside = |button: Frame, field: Frame| {
            button.y + ROUNDING >= field.y
                && button.y + button.height <= field.y + field.height + ROUNDING
        };
        tapped.id == field.id
            || tapped.kind == Kind::Button
                && tapped
                    .frame
                    .zip(field.frame)
                    .is_some_and(|(button, field)| is_beside(button, field))
    }

    /// The only one there is.
    fn search_field(&self) -> Option<&Element> {
        let is_one = |e: &&Element| e.kind == Kind::SearchField;
        let mut fields = self.elements.iter().filter(is_one);
        fields.next().filter(|_| fields.next().is_none())
    }

    /// Whether this is a part of a list, narrower than the screen, that goes on above it or
    /// below it, while the button is all on the screen.
    fn is_cut_off(&self, part: Frame, button: Frame) -> bool {
        let (Some(width), Some(height)) = (self.screen.width, self.screen.height) else {
            return false;
        };
        let goes_on_above = part.y <= -CUT_OFF;
        let goes_on_below = part.y + part.height >= height + CUT_OFF;
        let is_on_screen = button.y >= 0.0 && button.y + button.height <= height;
        is_on_screen && part.width < width && goes_on_above != goes_on_below
    }

    /// Whether this has no text of its own, and is around all keys and nothing else but
    /// a few buttons.
    fn is_keyboard(&self, group: &Element, frame: Frame) -> bool {
        let is_empty = |text: &Option<String>| text.as_deref().is_none_or(str::is_empty);
        let is_nameless = is_empty(&group.name) && is_empty(&group.value);
        if !is_nameless || !group.withheld.is_empty() || group.value_status != ValueStatus::Absent {
            return false;
        }
        let mut keys = 0;
        let mut top = f64::INFINITY;
        for key in self.elements.iter().filter(|e| e.kind == Kind::Key) {
            let Some(key) = key.frame.filter(|key| frame.holds(*key)) else {
                return false;
            };
            keys += 1;
            top = top.min(key.y);
        }
        // Something larger is not only for the keys. There can be a row of suggestions above
        // them.
        keys >= KEYBOARD && top - frame.y <= SUGGESTIONS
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
            Some(Orientation::LandscapeLeft) => "landscape_left",
            Some(Orientation::LandscapeRight) => "landscape_right",
            Some(Orientation::UpsideDown) => "upside_down",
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
    fn geometry(&self) -> impl std::hash::Hash {
        let frame = self
            .frame
            .map(|f| [f.x, f.y, f.width, f.height].map(f64::to_bits));
        let tap = self.tap.map(|p| [p.x, p.y].map(f64::to_bits));
        (self.enabled, self.focused, frame, tap)
    }

    /// All of its text, but for a time or a percentage that goes on by itself.
    fn shown(&self) -> (u64, Option<&str>) {
        let says = sealed(self.kind, self.name.as_deref(), self.value.as_deref());
        (says, self.identifier.as_deref())
    }

    /// Whether a finger can move its value, as with a slider.
    pub(crate) fn is_adjustable(&self) -> bool {
        self.raw.bits.contains(&ADJUSTABLE.trailing_zeros())
    }

    /// A different handle can rule out continuity, but a match alone cannot prove it.
    /// Keep the handle itself here and scope the comparison to this grant.
    pub(crate) fn unique_focus(&self, tree: &Tree) -> bool {
        self.handle.as_ref().is_some_and(|h| {
            !h.is_empty()
                && tree
                    .elements
                    .iter()
                    .filter(|e| e.handle.as_ref() == Some(h))
                    .count()
                    == 1
        })
    }

    pub(crate) fn focus_mark(&self, grant: [u8; 16]) -> Option<u64> {
        self.handle
            .as_ref()
            .filter(|h| !h.is_empty())
            .map(|h| KEY.hash_one((grant, h)))
    }

    /// Whether this is the same as in an earlier reading, in the same place.
    pub(super) fn is_still(&self, old: &Self) -> bool {
        (self.kind, &self.name, &self.identifier) == (old.kind, &old.name, &old.identifier)
            && (self.frame, self.tap) == (old.frame, old.tap)
            && (self.on, self.enabled) == (old.on, old.enabled)
    }

    /// Whether it is of the same type and in the same place, whatever it is called.
    pub(super) fn is_placed_like(&self, old: &Self) -> bool {
        (self.kind, self.frame, self.tap, self.enabled)
            == (old.kind, old.frame, old.tap, old.enabled)
    }

    /// Also give the withheld value and whether it names a password or code.
    /// The value must not leave this module.
    fn new(
        number: usize,
        raw: RawElement,
        size: Option<(f64, f64)>,
        has_ids: bool,
    ) -> (Self, Option<(String, bool)>) {
        let traits = raw.traits.unwrap_or_default();
        let kind = Kind::of(traits);
        let is_web = traits & WEB != 0;
        let says = || [&raw.name, &raw.identifier].into_iter().flatten();
        // An unclear name is enough to withhold this value. The identifier
        // can still tell us to hide copies of it elsewhere on the screen.
        let mut is_password = kind == Kind::PasswordField;
        let mut is_unclear = raw.is_odd;
        // Only fields keep a mark of an absent value. Other elements without a
        // value still have their labels checked for copies of secrets below.
        let needs_check = raw.value.is_some() || kind.is_field();
        for text in says() {
            if is_password || !needs_check {
                break;
            }
            match names_a_secret(text) {
                Some(true) => is_password = true,
                None => is_unclear = true,
                Some(false) => {}
            }
        }
        let is_named_secret = is_password || is_unclear;
        let is_nameless =
            || says().all(|text| comparable(text).is_some_and(|text| text.is_empty()));
        let is_private = match kind {
            Kind::Unknown | Kind::PasswordField => true,
            // In an app, no password field was seen yet that says it is one.
            Kind::TextField => !is_web || !has_ids || is_named_secret || is_nameless(),
            Kind::SearchField => is_web && !has_ids || is_named_secret,
            _ => false,
        };
        let says = sealed(kind, raw.name.as_deref(), raw.value.as_deref());
        let held = raw.value.as_deref().unwrap_or_default();
        let may_be_secret =
            || is_named_secret || has_dots(kind, held) || names_a_secret(held) == Some(true);
        let holds = (kind.is_field() && !may_be_secret()).then(|| KEY.hash_one(held));
        let is_slider = kind == Kind::Unknown && traits & ADJUSTABLE != 0 && !is_named_secret;
        let percent = raw.value.as_deref().filter(|_| is_slider);
        let percent = percent.and_then(percent_of);
        let (value, value_status, secret) = shown(kind, is_private, raw.value);
        let mut element = Self {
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
            withheld: Vec::new(),
            raw: Bits {
                bits: (0..u64::BITS).filter(|b| traits >> b & 1 != 0).collect(),
            },
            percent,
            says,
            holds,
            handle: raw.handle,
        };
        let secret = secret.filter(|secret| {
            // One character is on keys, switches and badges too. Whatever lost it would
            // tell what was typed.
            let is_nothing =
                || is_one_character(secret) || is_hint(secret, element.name.as_deref());
            !is_only_dots(secret) && !(is_password && is_nothing())
        });
        if let Some(secret) = &secret {
            // Without the name, a person does not know what the field is.
            let name = element
                .name
                .take_if(|name| !is_password && !takes_name(name, secret));
            element.leave_out(|_, text| repeats(text, secret));
            element.name = name.or(element.name);
        }
        (element, secret.map(|value| (value, is_password)))
    }

    /// Leaves out the texts that contain something secret. `is_secret` hears which
    /// text it is, and the text.
    fn leave_out(&mut self, is_secret: impl Fn(&str, &str) -> bool) {
        for (what, text) in [
            ("name", &mut self.name),
            ("identifier", &mut self.identifier),
        ] {
            if text.take_if(|text| is_secret(what, text)).is_some() {
                self.withheld.push(what);
            }
        }
        if self
            .value
            .take_if(|value| is_secret("value", value))
            .is_some()
        {
            self.value_status = ValueStatus::Withheld;
        }
    }

    fn line(&self) -> String {
        let name = self.name.as_deref().unwrap_or_default();
        let kind = self.kind;
        let mut line = format!("[{}] {kind} {}", self.id, quoted(name));
        if self.withheld.contains(&"name") {
            line += " name=withheld";
        }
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

/// Languages put the sign before or after the number, some with a space between.
fn percent_of(text: &str) -> Option<f64> {
    let is_left_out = |c: &char| c.is_whitespace() || is_hidden(*c);
    let text: String = text.nfkc().filter(|c| !is_left_out(c)).collect();
    let signs = ['%', '٪'];
    let number = text
        .strip_prefix(signs)
        .or_else(|| text.strip_suffix(signs))?;
    let is_part = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
    // With three digits after it, the sign may stand between thousands.
    let mut parts = number.splitn(2, ['.', ',']);
    if !parts.next().is_some_and(is_part)
        || parts.next().is_some_and(|p| !is_part(p) || p.len() > 2)
    {
        return None;
    }
    let number: f64 = number.replace(',', ".").parse().ok()?;
    (0.0..=100.0).contains(&number).then_some(number)
}

/// Everything on a screen had this trait, whatever it was.
const PLAIN: u32 = 33;
const DISABLED: u64 = 1 << 8;
const ADJUSTABLE: u64 = 1 << 12;
const FOCUSED: u64 = 1 << 21;
const WEB: u64 = 1 << 17;
const CARD: u64 = 1 << 62;

/// As in the JSON.
impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.serialize(f)
    }
}

impl Kind {
    pub(crate) fn is_field(self) -> bool {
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

/// Whether a text of an element contains the value that is withheld there.
fn repeats(text: &str, secret: &str) -> bool {
    let (Some(same), Some(secret)) = (comparable(text), comparable(secret)) else {
        // Too long to look closer.
        let secret = secret.trim();
        return !secret.is_empty() && text.contains(secret);
    };
    let has_number = number(&secret).is_some_and(|number| match number.chars().count() {
        4..LONG_NUMBER => evenly_divided(text).contains(&number),
        LONG_NUMBER.. => without_signs(&same).contains(&number),
        _ => false,
    });
    has_number || !secret.is_empty() && !is_short_number(&secret) && same.contains(&secret)
}

fn is_same(text: &str, secret: &str) -> bool {
    match (comparable(text), comparable(secret)) {
        (Some(text), Some(secret)) => text == secret,
        _ => text == secret,
    }
}

/// Whether a value that is only withheld to be careful has to be left out of the
/// name of its element. One letter in it does not matter, and an empty field may
/// give its name as the value.
fn takes_name(name: &str, value: &str) -> bool {
    if is_same(name, value) {
        return value.contains(char::is_numeric);
    }
    comparable(value).is_none_or(|value| is_long(&value))
}

/// Whether the value of a password field only says what to type there, as an empty
/// one may do. Then the same words elsewhere are no secret.
fn is_hint(value: &str, name: Option<&str>) -> bool {
    let Some(same) = comparable(value) else {
        return false;
    };
    let word = same.trim_end_matches([':', '…']);
    if PARTS.contains(&word) || WORDS.contains(&word) || HINTS.contains(&word) {
        return true;
    }
    // An app can also put a typed password into the name. So the name has to speak
    // of one, and a digit is more likely typed.
    name.is_some_and(|name| is_same(name, value))
        && names_a_secret(value) == Some(true)
        && !value.contains(char::is_numeric)
}

/// Other whole texts that an empty field for a secret may show.
const HINTS: [&str; 6] = ["required", "optional", "code", "필수", "선택", "코드"];

/// A shorter password is only looked for as a whole text, or as a whole word with
/// three characters. That one letter of it is inside of a name tells nobody anything,
/// and would take most names away.
const FOUND_INSIDE: usize = 4;
const FOUND_AS_WORD: usize = 3;
/// A shorter number is not looked for across all signs. Otherwise the code 1234 would
/// take `12:34` and `₩1,234` away.
const LONG_NUMBER: usize = 6;

/// What a key of the keyboard is called when it is not one character.
const KEYS: [&str; 6] = ["123", "abc", "space", "shift", "return", "delete"];

fn is_name_of_a_key(text: &str) -> bool {
    comparable(text).is_some_and(|text| KEYS.contains(&&*text))
}

fn is_one_character(text: &str) -> bool {
    comparable(text).is_some_and(|text| text.chars().count() == 1)
}

fn is_long(text: &str) -> bool {
    text.chars().count() >= FOUND_INSIDE
}

fn without_signs(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// The digits of a text that has nothing else but signs, like the number of a card.
fn number(text: &str) -> Option<String> {
    let digits = without_signs(text);
    (!digits.is_empty() && digits.chars().all(char::is_numeric)).then_some(digits)
}

/// Only digits, and too few to look for them across all signs.
fn is_short_number(same: &str) -> bool {
    let count = same.chars().count();
    (FOUND_INSIDE..LONG_NUMBER).contains(&count) && same.chars().all(char::is_numeric)
}

fn without_hidden(text: &str) -> String {
    text.chars().filter(|c| !is_hidden(*c)).nfkc().collect()
}

/// The digits of a text that have nothing or the same signs between each two of them,
/// one such row per line. `1-2-3-4` gives `1234`, and `12:34` gives `12`, `23` and `34`.
fn evenly_divided(text: &str) -> String {
    let mut rows = String::new();
    // The digit before, and what is between it and the next one.
    let mut last: Option<char> = None;
    let (mut gap, mut gap_before) = (String::new(), None);
    for c in without_hidden(text).chars() {
        if !c.is_numeric() {
            if c.is_alphanumeric() {
                (last, gap_before) = (None, None);
            }
            gap.push(c);
            continue;
        }
        let gap = std::mem::take(&mut gap);
        match last {
            None => rows.push('\n'),
            Some(last) => {
                if gap_before.as_ref().is_some_and(|before| *before != gap) {
                    rows.extend(['\n', last]);
                }
                gap_before = Some(gap);
            }
        }
        rows.push(c);
        last = Some(c);
    }
    rows
}

/// Whether one word of a text is one of these. `CVC737` has the word `737` too.
fn has_word(text: &str, wanted: &HashSet<String>) -> bool {
    let text = without_hidden(text);
    let text = text.to_lowercase();
    text.split(|c: char| !c.is_alphanumeric()).any(|word| {
        wanted.contains(word)
            || word
                .split(|c: char| !c.is_numeric())
                .any(|digits| wanted.contains(digits))
    })
}

/// The passwords and codes on one screen. An app can repeat them in the texts of
/// other elements.
struct Secrets {
    whole: HashSet<String>,
    words: HashSet<String>,
    inside: Option<AhoCorasick>,
    /// Compared without signs, because an app can divide a number in its own way.
    numbers: Option<AhoCorasick>,
    /// Those that are too short for that, see [`evenly_divided`].
    short_numbers: Option<AhoCorasick>,
}

impl Secrets {
    /// `None` when there is nothing to look for.
    fn of(passwords: &[String]) -> Option<Self> {
        let same: Vec<_> = passwords
            .iter()
            .map(|password| comparable(password))
            .filter(|password| password.as_deref() != Some(""))
            .collect();
        if same.is_empty() {
            return None;
        }
        // One that is too long to compare can only be in a text that is too.
        let mut whole: HashSet<_> = same.into_iter().flatten().collect();
        let numbers: HashSet<_> = whole.iter().filter_map(|text| number(text)).collect();
        let (short, long): (Vec<_>, Vec<_>) = (numbers.iter().filter(|text| is_long(text)))
            .partition(|number| is_short_number(number));
        whole.retain(|text| !is_short_number(text));
        let as_word = |text: &&String| text.chars().count() == FOUND_AS_WORD;
        Some(Self {
            words: (whole.iter().chain(&numbers).filter(as_word).cloned()).collect(),
            numbers: AhoCorasick::new(long).ok(),
            short_numbers: AhoCorasick::new(short).ok(),
            inside: AhoCorasick::new(whole.iter().filter(|text| is_long(text))).ok(),
            whole,
        })
    }

    /// Also when nobody can tell.
    fn are_in(&self, text: &str) -> bool {
        let (Some(inside), Some(numbers), Some(short_numbers), Some(same)) = (
            &self.inside,
            &self.numbers,
            &self.short_numbers,
            comparable(text),
        ) else {
            return true;
        };
        self.whole.contains(&same)
            || inside.is_match(&same)
            || numbers.is_match(&without_signs(&same))
            || short_numbers.is_match(&evenly_divided(text))
            || !self.words.is_empty() && has_word(text, &self.words)
    }
}

/// Whether a field with this name or identifier takes a password or a code, or
/// something else that should not be passed on. `None` if it is too long to tell.
pub(crate) fn names_a_secret(text: &str) -> Option<bool> {
    let same = comparable(text)?;
    let letters = without_signs(&same);
    let field = without_field(&letters);
    let is_whole = |text: &str| WHOLE.contains(&text) || WORDS.contains(&text);
    let is_named = PARTS.iter().any(|part| letters.contains(part))
        || is_whole(&letters)
        || field.is_some_and(is_whole)
        || words(text).any(|word| {
            // `2fa` is a word, but the 1 in `otp1pin` is not part of one.
            let bare = word.trim_start_matches(|c: char| c.is_ascii_digit());
            WORDS.contains(&word.as_str()) || WORDS.contains(&bare) || ends_like_a_secret(bare)
        })
        || ends_like_a_secret(&letters)
        || is_one_of_a_code(&letters);
    Some(is_named)
}

/// Whether the name of a field says what to type there, and not only that it is one.
fn says_a_purpose(name: &str) -> bool {
    let Some(same) = comparable(name) else {
        return true;
    };
    let mut rest = without_signs(&same).replace(char::is_numeric, "");
    // `Enter text here` is made of nothing else.
    let longest = |rest: &str| {
        let begins = NO_PURPOSE.iter().filter(|word| rest.starts_with(**word));
        begins.map(|word| word.len()).max()
    };
    while let Some(length) = longest(&rest) {
        rest.drain(..length);
    }
    let mut rest = rest.chars();
    match (rest.next(), rest.next()) {
        // `성` asks for a family name.
        (Some(only), None) => ('가'..='힣').contains(&only),
        (first, _) => first.is_some(),
    }
}

/// The longest one that fits counts, so their order does not matter.
const NO_PURPOSE: [&str; 52] = [
    "uitextfield",
    "uitextview",
    "toedit",
    "totype",
    "toenter",
    "something",
    "write",
    "add",
    "unnamed",
    "noname",
    "빈칸",
    "편집",
    "해주십시오",
    "하십시오",
    "란",
    "칸",
    "창",
    "를",
    "을",
    "textfield",
    "textbox",
    "textarea",
    "textinput",
    "textview",
    "text",
    "field",
    "inputfield",
    "input",
    "edittext",
    "edit",
    "editbox",
    "entry",
    "enter",
    "typehere",
    "type",
    "tap",
    "here",
    "placeholder",
    "required",
    "optional",
    "value",
    "label",
    "untitled",
    "텍스트",
    "필드",
    "입력",
    "하세요",
    "해주세요",
    "여기에",
    "필수",
    "선택",
    "값",
];

fn without_field(letters: &str) -> Option<&str> {
    let mut ends = ["field", "input", "text", "box"].iter();
    ends.find_map(|end| letters.strip_suffix(end))
}

fn ends_like_a_secret(word: &str) -> bool {
    let is_pin = |word: &str| BEFORE_PIN.contains(&word);
    LAST.iter().any(|last| word.ends_with(last)) || word.strip_suffix("pin").is_some_and(is_pin)
}

/// Whether a field takes one character of a code, like `Digit 1` or `First digit`.
fn is_one_of_a_code(letters: &str) -> bool {
    let rest = letters.replace(char::is_numeric, "");
    let rest = without_field(&rest).unwrap_or(&rest);
    letters.contains(char::is_numeric) && BOXES.contains(&rest)
        || ORDINALS.iter().any(|ordinal| {
            let what = rest.strip_prefix(ordinal);
            what.is_some_and(|what| ["digit", "번째숫자", "번째자리"].contains(&what))
        })
}

/// With a number.
const BOXES: [&str; 9] = [
    "digit",
    "digitof",
    "enterdigit",
    "code",
    "codeof",
    "characterof",
    "숫자",
    "번째숫자",
    "번째자리",
];

/// Before `digit` or its Korean words. The first four follow a number, like `1st`.
const ORDINALS: [&str; 20] = [
    "st", "nd", "rd", "th", "first", "second", "third", "fourth", "fifth", "sixth", "seventh",
    "eighth", "첫", "두", "세", "네", "다섯", "여섯", "일곱", "여덟",
];

/// Without spaces, and compared without signs like `-` and `_`.
const PARTS: [&str; 105] = [
    "암호",
    "비밀번호",
    "비번",
    "패스워드",
    "패스코드",
    "인증번호",
    "인증코드",
    "확인코드",
    "보안코드",
    "보안번호",
    "보안문자",
    "승인번호",
    "일회용",
    "핀번호",
    "핀코드",
    "카드번호",
    "계좌번호",
    "주민등록번호",
    "주민번호",
    "외국인등록번호",
    "여권번호",
    "면허번호",
    "토큰",
    "비밀키",
    "개인키",
    "복구코드",
    "복구키",
    "api키",
    "password",
    "passcode",
    "passphrase",
    "passwd",
    "secure",
    "secret",
    "securitycode",
    "verificationcode",
    "verifycode",
    "authcode",
    "authenticationcode",
    "confirmationcode",
    "approvalcode",
    "accesscode",
    "recoverycode",
    "onetimecode",
    "onetimepass",
    "otpcode",
    "pincode",
    "pinnumber",
    "cardnumber",
    "ccnumber",
    "creditcard",
    "accountnumber",
    "socialsecurity",
    "residentregistration",
    "token",
    "apikey",
    "accesskey",
    "privatekey",
    "credential",
    "확인번호",
    "인증키",
    "복구문구",
    "니모닉",
    "pwd",
    "mnemonic",
    "seedphrase",
    "recoveryphrase",
    "backupcode",
    "smscode",
    "보안답변",
    "비밀문구",
    "시드문구",
    "securityanswer",
    "digitcode",
    "logincode",
    "licensekey",
    "authkey",
    "유효기간",
    "유효기한",
    "만료일",
    "인증문자",
    "expirationdate",
    "expirydate",
    "expirymonth",
    "expiryyear",
    "expirationmonth",
    "expirationyear",
    "cardexpir",
    "mmyy",
    "パスワード",
    "暗証番号",
    "認証番号",
    "認証コード",
    "確認コード",
    "ワンタイム",
    "密码",
    "密碼",
    "口令",
    "验证码",
    "驗證碼",
    "contraseña",
    "contrasena",
    "passwort",
    "kennwort",
    "motdepasse",
];

/// Only as whole words, because they are also inside of others, like `shipping`.
const WORDS: [&str; 22] = [
    "clave",
    "pin",
    "pins",
    "cvc",
    "cvv",
    "cvn",
    "csc",
    "otp",
    "totp",
    "pw",
    "pwd",
    "pass",
    "passkey",
    "ssn",
    "rrn",
    "2fa",
    "mfa",
    "iban",
    "expiry",
    "expiration",
    "senha",
    "senhas",
];

/// At the end of a word that is written in one, like `loginpw`.
const LAST: [&str; 9] = [
    "pw",
    "otp",
    "cvc",
    "cvv",
    "cardno",
    "accountno",
    "juminno",
    "sessionid",
    "보안키",
];

/// `pin` is also at the end of others, like `spin`. So only after these.
const BEFORE_PIN: [&str; 12] = [
    "user", "login", "new", "old", "my", "your", "card", "sms", "enter", "current", "confirm",
    "reset",
];

/// Only when nothing else is said, because of others like `Postal code`.
const WHOLE: [&str; 11] = [
    "mmjj",
    "mmaa",
    "code",
    "vcode",
    "entercode",
    "enterthecode",
    "enteryourcode",
    "inputcode",
    "코드",
    "코드입력",
    "코드를입력하세요",
];

/// What names of fields often end with, also without a sign or upper case between.
const ENDINGS: [&str; 9] = [
    "field", "input", "entry", "text", "box", "view", "code", "number", "value",
];

/// The words of a name, also of one like `cardPin2`, `PINEntry` or `PIN번호`.
fn words(text: &str) -> impl Iterator<Item = String> {
    let text: Vec<char> = text.chars().filter(|c| !is_hidden(*c)).nfkc().collect();
    let mut words = vec![String::new()];
    let mut last = ' ';
    for (i, &c) in text.iter().enumerate() {
        let ends_capitals = || text.get(i + 1).is_some_and(|next| next.is_lowercase());
        let starts = !c.is_alphanumeric()
            || c.is_uppercase() && last.is_lowercase()
            || c.is_uppercase() && last.is_uppercase() && ends_capitals()
            || c.is_numeric() && last.is_alphabetic()
            || last.is_ascii() != c.is_ascii();
        if starts {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut()
            && c.is_alphanumeric()
        {
            word.extend(c.to_lowercase());
        }
        last = c;
    }
    words.into_iter().map(|word| {
        let mut word = word.as_str();
        loop {
            let digits = word.trim_end_matches(|c: char| c.is_ascii_digit());
            let shorter = ENDINGS.iter().find_map(|end| digits.strip_suffix(end));
            word = match shorter {
                Some(shorter) => shorter,
                None => return digits.to_owned(),
            };
        }
    })
}

/// What stands in for the characters of a password.
const DOTS: &str = "•●*∙⋅·・･⦁⬤⚫⏺◦○◯‧﹡＊∗✱✻";

fn is_only_dots(value: &str) -> bool {
    let mut seen = value
        .chars()
        .filter(|c| !c.is_whitespace() && !is_hidden(*c));
    let is_empty = seen.clone().next().is_none();
    !is_empty && seen.all(|c| DOTS.contains(c))
}

/// A password that is partly hidden, like when its last character still shows.
fn has_dots(kind: Kind, value: &str) -> bool {
    let is_dot = |c: &char| DOTS.contains(*c);
    if kind.is_field() {
        return value.chars().any(|c| is_dot(&c));
    }
    // Elsewhere, a single one may separate words.
    let seen: Vec<char> = value.chars().filter(|c| !is_hidden(*c)).collect();
    seen.windows(2).any(|two| two.iter().all(is_dot))
}

/// Four to eight digits and nothing else, like a code from a message.
fn may_be_code(value: &str) -> bool {
    let Some(same) = comparable(value) else {
        return false;
    };
    let mut rest = same.chars().filter(|c| c.is_alphanumeric());
    let digits = rest.clone().count();
    (4..=8).contains(&digits) && rest.all(char::is_numeric)
}

/// The only place that decides whether a value may be passed on. The last part is
/// the value if it may not.
fn shown(
    kind: Kind,
    is_private: bool,
    value: Option<String>,
) -> (Option<String>, ValueStatus, Option<String>) {
    let Some(value) = value else {
        return (None, ValueStatus::Absent, None);
    };
    if is_private
        || is_only_dots(&value)
        || has_dots(kind, &value)
        || kind.is_field() && may_be_code(&value)
    {
        return (None, ValueStatus::Withheld, Some(value));
    }
    let status = if kind == Kind::SearchField {
        ValueStatus::MaybePlaceholder
    } else {
        ValueStatus::Read
    };
    (Some(value), status, None)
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

    const BUTTON: u32 = 0;
    const KEY: u32 = 5;
    const FIELD: u32 = 18;

    fn perf_t1_raw(n: usize, dense: bool, boards: usize) -> RawTree {
        let mut seed = 42u32;
        let mut nodes = Vec::with_capacity(n);
        for i in 0..n {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let label = [
                "Open",
                "열기",
                "Delete",
                "결제",
                "Continue?",
                "취소",
                "Open",
                "삭제할까요?",
            ][(seed >> 29) as usize];
            let mut e = element(&[if i % 4 == 0 { 6 } else { BUTTON }], Some(label), None);
            let j = if dense { i % 8 } else { i };
            e.frame = Some([
                10. + (j % 50) as f64 * 40.,
                400. + (j / 50) as f64 * 40.,
                30.,
                30.,
            ]);
            nodes.push(e);
        }
        nodes[0] = element(&[FIELD, 21], Some("Search"), None);
        nodes[1] = element(&[BUTTON], Some("PIN ９８７６"), None);
        nodes[2] = element(&[BUTTON], Some("7"), None);
        nodes[3] = element(&[BUTTON], Some("suggest"), None);
        nodes[3].frame = Some([0., 2950., 100., 50.]);
        for e in &mut nodes[4..4 + boards] {
            *e = element(&[], None, None);
            e.frame = Some([0., 3000., 1999., 199.]);
        }
        for (i, e) in nodes[6..36].iter_mut().enumerate() {
            *e = element(&[KEY], Some("a"), None);
            e.frame = Some([i as f64 * 40., 2999., 30., 30.]);
        }
        nodes[n - 1] = element(&[24], Some("PIN"), Some("9876"));
        RawTree {
            size: Some((2000., 3200.)),
            orientation: Some(Orientation::Portrait),
            ..raw(nodes)
        }
    }

    #[test]
    fn perf_t1_order_and_secrets() {
        for boards in 0..=2 {
            let raw = perf_t1_raw(500, false, boards);
            let keys = raw.places_of_keyboard();
            if boards == 1 {
                assert_eq!(keys, [3, 4].into_iter().chain(6..36).collect::<Vec<_>>());
            } else {
                assert!(keys.is_empty());
            }
            assert!(raw.whole_rest().is_ok());
        }
        let overflow = Tree::new(perf_t1_raw(3001, false, 1), false, None);
        assert!(!overflow.complete);
        assert!(overflow.elements[1].name.is_none());
        for dense in [true, false] {
            let mut raw = perf_t1_raw(500, dense, 1);
            for wide in [0, 2, 100] {
                for e in &mut raw.elements[36..36 + wide] {
                    e.frame = Some([-1., -1., 2001., 3201.]);
                }
                let tree = Tree::new(raw.clone(), false, None);
                let indexed = tree.batch_points();
                for e in &tree.elements {
                    assert_eq!(
                        format!("{:?}", indexed(e)),
                        format!("{:?}", tree.point_of(e))
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "release timings, one test thread"]
    fn perf_t1_suite() {
        use crate::elements::{Named, choices, find};
        use std::{hint::black_box, time::Instant};
        fn measure<A, B>(name: &str, setup: impl Fn() -> A, run: impl Fn(A) -> B) {
            let mut samples = Vec::new();
            for i in 0..110 {
                let input = black_box(setup());
                let start = Instant::now();
                let result = black_box(run(input));
                let elapsed = start.elapsed().as_secs_f64() * 1e6;
                drop(result);
                if i >= 10 {
                    samples.push(elapsed);
                }
            }
            samples.sort_by(f64::total_cmp);
            println!("{name} {:.3} {:.3}", samples[49], samples[94]);
        }
        for (n, boards) in [(500, 0), (1000, 2), (2000, 1), (3001, 1)] {
            for dense in [false, true] {
                let raw = perf_t1_raw(n, dense, boards);
                let mut tree = Tree::new(raw.clone(), false, None);
                tree.screen_id = "fixed".into();
                tree.captured_at.clear();
                let other = tree.clone();
                let queries = [
                    Named::only("Open".into(), None),
                    Named {
                        number: Some(2),
                        ..Named::only("열기".into(), None)
                    },
                    Named::only("Search".into(), None),
                    Named {
                        number: Some(n),
                        ..Named::only("Open".into(), None)
                    },
                ];
                let lookup =
                    |t: &Tree| queries.each_ref().map(|q| find(t, q).map(|e| e.id.clone()));
                let points = |t: &Tree| {
                    let point = t.batch_points();
                    t.elements.iter().map(point).collect::<Vec<_>>()
                };
                let rank = |t: &Tree| choices(t, "Open 열기");
                let snapshot = format!(
                    "{} {:?} {:?} {:?} {:?} {:?}",
                    tree.json(),
                    raw.places_of_keyboard(),
                    points(&tree),
                    lookup(&tree),
                    rank(&tree),
                    tree.says_the_same(&other)
                );
                let hash = snapshot
                    .bytes()
                    .fold(42u64, |h, b| h.wrapping_mul(1099511628211) ^ u64::from(b));
                println!("case {n} {dense} {boards} {hash:016x}");
                if let Some(dir) = std::env::var_os("T1_SNAPSHOTS") {
                    let file = std::path::PathBuf::from(dir).join(format!("{n}-{dense}.txt"));
                    if file.exists() {
                        assert!(std::fs::read(file).unwrap() == snapshot.as_bytes());
                    } else {
                        std::fs::write(file, snapshot).unwrap();
                    }
                }
                measure("places_of_keyboard", || &raw, RawTree::places_of_keyboard);
                measure("choices_overlap", || &tree, points);
                measure("find_elements", || &tree, lookup);
                measure("risk_and_ranking", || &tree, rank);
                measure(
                    "tree_says_eq",
                    || &tree,
                    |t| t.says_the_same(black_box(&other)),
                );
                measure(
                    "pipeline",
                    || raw.clone(),
                    |r| {
                        let k = r.places_of_keyboard();
                        let t = Tree::new(r, false, None);
                        (k, lookup(&t), rank(&t), t.says_the_same(&other))
                    },
                );
            }
        }
    }

    #[test]
    fn only_explicit_system_signs_name_a_cover() {
        let heading = |name| element(&[16], Some(name), None);
        let button = |name| element(&[BUTTON], Some(name), None);
        let container = |id: &str| RawElement {
            identifier: Some(id.into()),
            ..element(&[PLAIN], None, None)
        };
        let check = |raw: RawTree, expected| {
            let surface = raw.surface().unwrap();
            let tree = Tree::new(raw, false, None);
            assert_eq!(surface.overlay, expected);
            assert_eq!(tree.surface().unwrap(), surface);
        };
        use Overlay::*;
        for (elements, expected) in [
            (vec![heading("제어 센터")], ControlCenter),
            (vec![container("ControlCenter")], ControlCenter),
            (vec![heading("Notification Center")], NotificationCenter),
            (vec![container("NotificationCenter")], NotificationCenter),
            (vec![heading("Siri")], Siri),
            (vec![container("Siri")], Siri),
            (vec![container("SystemAlert")], Alert),
            (vec![button("Allow Once"), button("Don’t Allow")], Alert),
            (vec![button("허용 안 함"), button("허용")], Alert),
            (vec![element(&[62], Some("Private"), None)], AppSwitcher),
            (vec![button("Siri"), button("Allow")], System),
            (vec![element(&[6], Some("Control Center"), None)], System),
            (vec![container("SiriSuggestions")], System),
            (
                vec![heading("알림 센터"), container("ControlCenter")],
                System,
            ),
            (
                vec![heading("Siri"), button("Allow"), button("Don't Allow")],
                System,
            ),
        ] {
            let mut dump = raw(elements);
            check(dump.clone(), None);
            dump.app_name = Some(" ".into());
            check(dump, Some(expected));
        }
        let mut partial = raw(vec![heading("Siri")]);
        partial.app_name = None;
        check(partial.clone(), Some(System));
        partial.app_name = Some(String::new());
        partial.has_gaps = true;
        check(partial, Some(System));
    }

    /// Whether the last of these can be tapped on the screen of an iPhone 13 Pro Max.
    fn taps_last(elements: Vec<RawElement>) -> Result<(), Reason> {
        let tree = Tree::new(
            RawTree {
                size: Some((428.0, 926.0)),
                orientation: Some(Orientation::Portrait),
                ..raw(elements)
            },
            false,
            None,
        );
        tree.point_of(tree.elements.last().unwrap()).map(|_| ())
    }

    fn placed(bits: &[u32], name: Option<&str>, frame: [f64; 4]) -> RawElement {
        RawElement {
            frame: Some(frame),
            ..element(bits, name, None)
        }
    }

    fn keyboard(top: f64) -> Vec<RawElement> {
        let key = |i: u32| {
            let (x, y) = (f64::from(i % 10) * 42.0, f64::from(i / 10) * 54.0);
            placed(&[KEY], Some("a"), [x, top + y, 40.0, 50.0])
        };
        (0..30).map(key).collect()
    }

    #[test]
    fn what_is_different_is_told_in_kinds_and_numbers_only() {
        const TEXT: u32 = 6;
        let screen = |names: &[&str], value: &str, focused: usize| {
            let mut all: Vec<_> = names
                .iter()
                .map(|n| element(&[TEXT], Some(n), None))
                .collect();
            for (i, name) in ["To", "Message"].into_iter().enumerate() {
                let bits: &[u32] = if i == focused { &[FIELD, 21] } else { &[FIELD] };
                all.push(element(bits, Some(name), Some(value)));
            }
            raw(all).whole_rest().unwrap()
        };
        let before = screen(&["One", "Two"], "", 1);
        let differs = |now: Rest| now.differs_from(&before);
        assert_eq!(differs(screen(&["One", "Two"], "", 1)), "");
        assert_eq!(differs(screen(&["One"], "", 1)), "text +0 -1");
        assert_eq!(differs(screen(&["One", "Two", "Two"], "", 1)), "text +1 -0");
        assert_eq!(differs(screen(&["One", "Secret"], "", 1)), "text +1 -1");
        assert_eq!(differs(screen(&["Two", "One"], "", 1)), "another order");
        let elsewhere = "the cursor is in something else";
        assert_eq!(differs(screen(&["One", "Two"], "", 0)), elsewhere);
        let filled = format!("text_field +2 -2, {elsewhere}");
        assert_eq!(differs(screen(&["One", "Two"], "Secret", 1)), filled);
        // Why it cannot be compared.
        let part = RawTree {
            has_gaps: true,
            ..raw(vec![element(&[TEXT], None, None)])
        };
        assert_eq!(part.whole_rest().err(), Some("a part could not be read"));
        let nothing = raw(Vec::new()).whole_rest();
        assert_eq!(nothing.err(), Some("nothing was on the screen"));
    }

    /// The page of a browser with its address below, as a real iPhone gave it, with the
    /// keyboard on the screen and without.
    fn browser(has_keyboard: bool) -> RawTree {
        let address = if has_keyboard { 556.0 } else { 850.0 };
        let mut elements = vec![
            placed(&[FIELD, 21], Some("주소"), [20.0, address, 300.0, 36.0]),
            placed(&[BUTTON], Some("닫기"), [380.0, address, 36.0, 36.0]),
            placed(&[6], Some("즐겨찾기"), [20.0, 479.0, 81.0, 24.0]),
        ];
        if has_keyboard {
            elements.extend(keyboard(630.0));
            elements.push(placed(&[], None, [0.0, 623.0, 428.0, 303.0]));
        } else {
            elements.push(placed(&[6], Some("하나"), [20.0, 548.0, 81.0, 24.0]));
            elements.push(placed(&[BUTTON], Some("둘"), [117.0, 718.0, 92.0, 34.0]));
        }
        RawTree {
            size: Some((428.0, 926.0)),
            app_name: Some("Safari".into()),
            elements,
            has_ids: true,
            ..RawTree::default()
        }
    }

    #[test]
    fn what_the_keyboard_covered_does_not_make_it_another_screen() {
        let rest = |tree: &RawTree| tree.rest().unwrap();
        let before = rest(&browser(true));
        assert!(rest(&browser(false)) != before);
        assert!(rest(&browser(false)).only_lost_the_keyboard(&before));
        // The keyboard is still there, or its place was not known before.
        assert!(!rest(&browser(true)).only_lost_the_keyboard(&before));
        assert!(!rest(&browser(false)).only_lost_the_keyboard(&rest(&browser(false))));
        let mut no_board = browser(true);
        no_board.elements.pop();
        assert!(!rest(&browser(false)).only_lost_the_keyboard(&rest(&no_board)));
        let mut unplaced = browser(true);
        unplaced.elements[0].frame = None;
        assert!(!rest(&browser(false)).only_lost_the_keyboard(&rest(&unplaced)));

        let new = |bits: &[u32], name: &str, frame| placed(bits, Some(name), frame);
        let low = [20.0, 760.0, 81.0, 24.0];
        let accepts = |change: &dyn Fn(&mut RawTree)| {
            let mut tree = browser(false);
            change(&mut tree);
            rest(&tree).only_lost_the_keyboard(&before)
        };
        assert!(accepts(&|t| t.elements.push(new(&[6], "셋", low))));
        type Change<'a> = &'a dyn Fn(&mut RawTree);
        let refused: [(&str, Change); 18] = [
            ("a text in the open part", &|t| {
                t.elements.push(new(&[6], "셋", [20.0, 300.0, 81.0, 24.0]));
            }),
            ("a place that is not known", &|t| {
                t.elements.push(element(&[6], Some("셋"), None));
            }),
            ("a kept one has no place", &|t| t.elements[2].frame = None),
            ("another field", &|t| {
                t.elements.push(new(&[FIELD], "셋", low))
            }),
            ("a password", &|t| t.elements.push(new(&[24], "셋", low))),
            ("a key", &|t| t.elements.push(new(&[KEY], "a", low))),
            ("a switch", &|t| {
                t.elements.push(new(&[53, BUTTON], "셋", low))
            }),
            ("a frame around a window", &|t| {
                t.elements
                    .push(placed(&[], None, [0.0, 600.0, 428.0, 326.0]));
            }),
            ("a window over the field", &|t| {
                t.elements.push(new(&[6], "셋", [0.0, 700.0, 428.0, 226.0]));
            }),
            ("a window over the page and the free part", &|t| {
                t.elements
                    .push(new(&[6], "셋", [10.0, 490.0, 300.0, 300.0]));
            }),
            ("an answer", &|t| {
                t.elements.push(new(&[BUTTON], "취소", low))
            }),
            ("an answer as iOS writes it", &|t| {
                t.elements.push(new(&[BUTTON], "Don\u{2019}t Allow", low));
            }),
            ("something of the system", &|t| {
                t.app_name = Some(" ".into())
            }),
            ("another app", &|t| t.app_name = Some("Web".into())),
            ("one is gone", &|t| drop(t.elements.remove(2))),
            ("one says something else", &|t| {
                t.elements[2].name = Some("셋".into());
            }),
            ("another order", &|t| t.elements.swap(1, 2)),
            ("the text of the field", &|t| {
                t.elements[0].value = Some("a".into());
            }),
        ];
        for (name, change) in refused {
            assert!(!accepts(change), "{name}");
        }
        // The cursor went from one of two equal fields to the other one.
        let twins = |has_keyboard, focused: usize| {
            let mut tree = browser(has_keyboard);
            tree.elements[0].traits = Some(1 << FIELD);
            let twin = placed(&[FIELD], Some("주소"), [20.0, 200.0, 300.0, 36.0]);
            tree.elements.insert(0, twin);
            tree.elements[focused].traits = Some(1 << FIELD | FOCUSED);
            rest(&tree)
        };
        assert!(twins(false, 1).only_lost_the_keyboard(&twins(true, 1)));
        assert!(!twins(false, 0).only_lost_the_keyboard(&twins(true, 1)));
        // The app and the system in front had no name before either.
        let nameless = |has_keyboard| {
            let mut tree = browser(has_keyboard);
            tree.app_name = Some(" ".into());
            rest(&tree)
        };
        assert!(!nameless(false).only_lost_the_keyboard(&nameless(true)));
    }

    /// As a real iPhone gave a note, with the keyboard on the screen and without.
    fn note(has_keyboard: bool) -> RawTree {
        let below = if has_keyboard { 528.0 } else { 855.0 };
        let mut elements = vec![
            placed(&[BUTTON], Some("완료"), [368.0, 51.0, 36.0, 36.0]),
            placed(&[FIELD, 21], Some("메모"), [0.0, 0.0, 428.0, below + 51.0]),
            placed(&[BUTTON], Some("포맷"), [13.0, below, 48.0, 38.0]),
        ];
        if has_keyboard {
            elements.push(placed(&[BUTTON], Some("I"), [0.0, 579.0, 143.0, 44.0]));
            elements.push(placed(&[BUTTON], Some("The"), [143.0, 579.0, 143.0, 44.0]));
            elements.extend(keyboard(630.0));
            elements.push(placed(&[], None, [0.0, 623.0, 428.0, 303.0]));
            elements.push(placed(&[KEY], Some("받아쓰기"), [346.0, 858.0, 80.0, 68.0]));
        }
        RawTree {
            size: Some((428.0, 926.0)),
            app_name: Some("메모".into()),
            elements,
            has_ids: true,
            ..RawTree::default()
        }
    }

    #[test]
    fn a_screen_is_the_same_without_its_keyboard() {
        let rest = |tree: &RawTree| tree.rest().unwrap();
        assert!(rest(&note(true)) == rest(&note(false)));
        let changed = |change: &dyn Fn(&mut RawTree)| {
            let mut tree = note(false);
            change(&mut tree);
            rest(&note(true)) != rest(&tree)
        };
        let new = |name: &str| placed(&[BUTTON], Some(name), [0.0, 579.0, 143.0, 44.0]);
        assert!(changed(&|tree| tree.elements.push(new("I"))));
        assert!(changed(&|tree| tree.elements.swap(0, 2)));
        assert!(changed(&|tree| tree.elements[1].value = Some("a".into())));
        assert!(changed(&|tree| tree.elements[2].traits = Some(1 << 6)));
        assert!(changed(&|tree| tree.app_name = Some("전화".into())));
        // The keys of an app stay, and so does what a finger-wide gap divides from the rest.
        let mut keypad = note(false);
        keypad.elements.extend(keyboard(300.0));
        assert!(rest(&keypad) != rest(&note(false)));
        let mut apart = note(true);
        apart.elements[2].frame = Some([13.0, 541.0, 48.0, 38.0]);
        assert!(rest(&apart) == rest(&note(false)));
        for change in [
            (|tree| tree.has_gaps = true) as fn(&mut RawTree),
            |tree| tree.has_ids = false,
            |tree| tree.elements[1].traits = Some(1 << FIELD),
            |tree| tree.elements[2].traits = Some(1 << FIELD | FOCUSED),
        ] {
            let mut tree = note(false);
            change(&mut tree);
            assert!(tree.rest().is_none());
        }
    }

    #[test]
    fn what_is_surely_on_top_can_be_tapped() {
        let back = || placed(&[BUTTON], Some("뒤로"), [20.0, 51.0, 44.0, 36.0]);
        let note = |bits: &[u32]| placed(bits, None, [0.0, 0.0, 428.0, 926.0]);
        // A note goes on below the bar at the top.
        assert_eq!(taps_last(vec![note(&[FIELD]), back()]), Ok(()));
        // Anything else of that size may be in front of everything.
        for bits in [&[][..], &[BUTTON], &[6]] {
            let what = taps_last(vec![note(bits), back()]).unwrap_err();
            let Reason::Overlapped(what) = what else {
                panic!("{what:?}")
            };
            assert_eq!(what.frame, [0, 0, 428, 926]);
        }
        // A field that is hardly larger may lie over the button.
        let small = placed(&[FIELD], None, [16.0, 47.0, 52.0, 44.0]);
        assert!(taps_last(vec![small, back()]).is_err());
        // A text is not tapped for what is under it.
        let text = placed(&[6], Some("뒤로"), [20.0, 51.0, 44.0, 36.0]);
        assert!(taps_last(vec![note(&[FIELD]), text]).is_err());
    }

    #[test]
    fn a_key_can_be_tapped_in_the_group_around_the_keyboard() {
        let enter = || placed(&[BUTTON], Some("Return"), [320.0, 801.0, 106.0, 50.0]);
        let with = |group: RawElement| {
            let mut all = keyboard(640.0);
            all.extend([group, enter()]);
            taps_last(all)
        };
        let around = [0.0, 622.0, 428.0, 304.0];
        assert_eq!(with(placed(&[], None, around)), Ok(()));
        // As on an iPhone, where the key for the next keyboard ended a little below it.
        let next = |height| {
            let mut all = keyboard(630.0);
            all.push(placed(&[], None, [0.0, 623.0, 428.0, 303.0]));
            all.push(placed(&[KEY], Some("Next"), [2.4, 857.9, 79.8, height]));
            all.push(enter());
            taps_last(all)
        };
        assert_eq!(next(68.4), Ok(()));
        assert!(next(72.0).is_err());
        // Not something with a name, or that covers the app too, or only some keys.
        for (name, frame) in [
            (Some("닫기"), around),
            (None, [0.0, 0.0, 428.0, 926.0]),
            (None, [0.0, 700.0, 428.0, 226.0]),
        ] {
            assert!(with(placed(&[], name, frame)).is_err(), "{frame:?}");
        }
        assert!(taps_last(vec![placed(&[], None, around), enter()]).is_err());
    }

    /// As measured on a page that goes on below the bar at the bottom.
    #[test]
    fn a_web_page_is_below_the_bars_of_safari_and_nowhere_else() {
        const WEB: u32 = 17;
        let page = || placed(&[BUTTON, WEB], Some("Ask"), [16.0, 854.0, 396.0, 64.0]);
        let bar = |bits: &[u32]| placed(bits, Some("Address"), [168.0, 858.0, 92.0, 20.3]);
        let taps = |app: Option<&str>, elements: Vec<RawElement>| {
            let raw = RawTree {
                size: Some((428.0, 926.0)),
                orientation: Some(Orientation::Portrait),
                ..raw(elements)
            };
            let front = app.map(|app| Front::App(app.into()));
            let tree = Tree::new(raw, false, front.as_ref());
            tree.point_of(tree.elements.last().unwrap()).is_ok()
        };
        for bits in [[FIELD], [BUTTON]] {
            assert!(taps(Some(SAFARI), vec![page(), bar(&bits)]));
            assert!(!taps(Some("com.example.browser"), vec![page(), bar(&bits)]));
        }
        // Not what is on the page itself, also when it looks like a bar, and nothing else of
        // Safari.
        assert!(!taps(Some(SAFARI), vec![page(), bar(&[BUTTON, WEB])]));
        assert!(!taps(Some(SAFARI), vec![page(), bar(&[FIELD, WEB])]));
        // Only the iPhone says that it is Safari, and here it did not.
        assert!(!taps(None, vec![page(), bar(&[FIELD])]));
        let below = placed(&[BUTTON, WEB], Some("Ask"), [16.0, 836.0, 396.0, 64.0]);
        assert!(!taps(Some(SAFARI), vec![bar(&[BUTTON]), below]));
        let own = placed(&[BUTTON], Some("Ask"), [16.0, 854.0, 396.0, 64.0]);
        assert!(!taps(Some(SAFARI), vec![own, bar(&[FIELD])]));
    }

    /// As measured after a search in Maps.
    #[test]
    fn the_search_field_of_maps_lies_over_the_list_of_results() {
        const LIST: [f64; 4] = [8.0, 472.0, 412.0, 446.0];
        let bar = || {
            [
                placed(&[10, 18, 33, 37], None, [23.0, 488.0, 331.0, 42.0]),
                placed(&[BUTTON, 33], Some("Close"), [358.0, 488.0, 42.0, 42.0]),
                placed(&[BUTTON, 33], Some("Share"), [358.0, 600.0, 42.0, 42.0]),
            ]
        };
        let taps = |app: &str, over: Vec<RawElement>| {
            let raw = RawTree {
                size: Some((428.0, 926.0)),
                orientation: Some(Orientation::Portrait),
                ..raw(bar().into_iter().chain(over).collect())
            };
            let tree = Tree::new(raw, false, Some(&Front::App(app.into())));
            [0, 1, 2].map(|i| tree.point_of(&tree.elements[i]).is_ok())
        };
        let list = |frame| placed(&[33], Some("Results"), frame);
        assert_eq!(taps(MAPS, vec![]), [true; 3]);
        // What is further down in the list may be under something.
        assert_eq!(taps(MAPS, vec![list(LIST)]), [true, true, false]);
        assert_eq!(taps("com.example.maps", vec![list(LIST)]), [false; 3]);
        for over in [
            // It begins far above the field, or does not go on to the bottom.
            list([8.0, 400.0, 412.0, 518.0]),
            list([8.0, 472.0, 412.0, 200.0]),
            // Something that can take the tap, or another kind of thing.
            placed(&[BUTTON, 33], Some("Results"), LIST),
            placed(&[6, 33], Some("Results"), LIST),
            placed(&[33, 40], Some("Results"), LIST),
        ] {
            assert_eq!(taps(MAPS, vec![over]), [false; 3]);
        }
        // Something else over it as well, or a second field.
        let both = vec![list(LIST), list([0.0, 480.0, 428.0, 60.0])];
        assert_eq!(taps(MAPS, both), [false, false, false]);
        let second = placed(&[10, 18, 33], None, [23.0, 700.0, 331.0, 42.0]);
        assert_eq!(taps(MAPS, vec![list(LIST), second])[..2], [false; 2]);
    }

    #[test]
    fn only_close_in_the_title_of_a_maps_card_is_above_the_heading() {
        const BAR: [f64; 4] = [10.0, 300.0, 370.0, 60.0];
        let card = || {
            vec![
                placed(&[BUTTON, PLAIN], Some("More"), [240.0, 310.0, 40.0, 40.0]),
                placed(&[BUTTON, PLAIN], Some("Close"), [320.0, 310.0, 40.0, 40.0]),
                placed(&[16, PLAIN], Some("Title"), BAR),
            ]
        };
        let tap = |app: &str, elements: Vec<RawElement>, index: usize| {
            let raw = RawTree {
                orientation: Some(Orientation::Portrait),
                ..raw(elements)
            };
            let tree = Tree::new(raw, false, Some(&Front::App(app.into())));
            tree.point_of(&tree.elements[index])
        };
        let refused = |app, elements, i| {
            assert!(matches!(tap(app, elements, i), Err(Reason::Overlapped(_))));
        };
        assert!(tap(MAPS, card(), 1).is_ok());
        let mut localized = card();
        localized[1].name = Some("닫기".into());
        assert!(tap(MAPS, localized, 1).is_ok());
        refused("com.example.maps", card(), 1);
        refused(MAPS, card(), 0);
        let mut other = card();
        other[1].name = Some("Done".into());
        refused(MAPS, other, 1);
        let mut moved = card();
        moved.swap(0, 2);
        refused(MAPS, moved, 1);
        let mut alone = card();
        alone.remove(0);
        refused(MAPS, alone, 0);
        let mut pointed = card();
        pointed[2].point = Some([340.0, 330.0]);
        refused(MAPS, pointed, 1);
        for cover in [
            placed(&[16, PLAIN], Some("Dialog"), [10.0, 300.0, 370.0, 240.0]),
            placed(&[16, PLAIN], Some("Title"), [220.0, 300.0, 160.0, 60.0]),
            placed(&[16, PLAIN, 40], Some("Title"), BAR),
            placed(&[BUTTON, 16, PLAIN], Some("Title"), BAR),
            placed(&[PLAIN], Some("Other"), BAR),
        ] {
            let mut elements = card();
            elements[2] = cover;
            refused(MAPS, elements, 1);
        }
        // Even when the title matches, an additional element over Close still counts.
        let mut covered = card();
        covered.push(placed(
            &[6, PLAIN],
            Some("Message"),
            [315.0, 310.0, 50.0, 40.0],
        ));
        refused(MAPS, covered, 1);
    }

    #[test]
    fn a_field_can_be_tapped_under_a_text_that_lies_in_it() {
        const TEXT: u32 = 6;
        const WEB: u32 = 17;
        let around = [60.0, 860.0, 300.0, 40.0];
        let taps = |over: RawElement, field: RawElement| taps_last(vec![over, field]);
        let field = || placed(&[FIELD], None, around);
        let text = |frame| placed(&[TEXT], Some("Message"), frame);
        let inside = [72.0, 868.0, 230.0, 24.0];
        assert_eq!(taps(text(inside), field()), Ok(()));
        assert_eq!(taps(text(around), field()), Ok(()));
        // Not a text that goes on outside of the field.
        for frame in [[72.0, 868.0, 340.0, 24.0], [72.0, 800.0, 230.0, 92.0]] {
            assert!(taps(text(frame), field()).is_err(), "{frame:?}");
        }
        // Not what can take the tap, or what nobody knows, or a page over the app.
        for bits in [
            &[BUTTON][..],
            &[BUTTON, TEXT],
            &[1],
            &[FIELD],
            &[],
            &[TEXT, WEB],
        ] {
            let over = placed(bits, Some("Message"), inside);
            assert!(taps(over, field()).is_err(), "{bits:?}");
        }
        // A question of an app fits into a high field, and its text says nothing about what
        // else is there.
        let high = placed(&[FIELD], None, [0.0, 100.0, 428.0, 700.0]);
        assert!(taps(text([100.0, 430.0, 228.0, 40.0]), high).is_err());
        // Only for a field.
        assert!(taps(text(inside), placed(&[BUTTON], None, around)).is_err());
    }

    /// As measured in the list of tabs in Safari.
    #[test]
    fn a_button_of_a_bar_can_be_tapped_over_a_list_that_goes_on_off_the_screen() {
        let search = || placed(&[BUTTON], Some("검색"), [24.0, 51.0, 36.0, 36.0]);
        let tab = |frame| taps_last(vec![placed(&[], Some("탭"), frame), search()]);
        assert_eq!(tab([16.0, -76.0, 190.0, 291.0]), Ok(()));
        for frame in [
            // All on the screen, or as wide as it, or larger than it.
            [16.0, 40.0, 190.0, 291.0],
            [0.0, -76.0, 428.0, 291.0],
            [16.0, -76.0, 190.0, 1100.0],
        ] {
            assert!(tab(frame).is_err(), "{frame:?}");
        }
        let two = placed(&[BUTTON], Some("완료"), [26.0, 51.0, 36.0, 36.0]);
        assert!(taps_last(vec![two, search()]).is_err());
    }

    #[test]
    fn only_the_point_of_the_tap_has_to_be_free() {
        let two = |point: Option<[f64; 2]>| {
            let below = RawElement {
                point,
                ..placed(&[BUTTON], Some("Tab"), [16.0, 40.0, 190.0, 200.0])
            };
            taps_last(vec![
                placed(&[BUTTON], Some("Bar"), [0.0, 100.0, 428.0, 80.0]),
                below,
            ])
        };
        // Away from the bar, although their frames overlap.
        assert_eq!(two(Some([111.0, 220.0])), Ok(()));
        for (point, aim) in [
            (Some([111.0, 110.0]), Aim::Own),
            (Some([111.0, 140.4]), Aim::Middle),
            (Some([0.0, 0.0]), Aim::Missing),
            (None, Aim::Missing),
        ] {
            let Err(Reason::Overlapped(what)) = two(point) else {
                panic!("{point:?}")
            };
            assert_eq!((what.frame, what.aim), ([0, 100, 428, 80], aim));
        }
    }

    /// The part of the document's first example that has to come out the same.
    #[test]
    fn a_percentage_is_read_as_languages_write_it() {
        for (text, percent) in [
            ("40%", 40.0),
            ("40 %", 40.0),
            ("40\u{a0}%", 40.0),
            ("%40", 40.0),
            ("% 40", 40.0),
            ("\u{200f}40\u{66a}", 40.0),
            ("40％", 40.0),
            ("0%", 0.0),
            ("100%", 100.0),
            ("37.5%", 37.5),
            ("37,5 %", 37.5),
        ] {
            assert_eq!(percent_of(text), Some(percent), "{text}");
        }
        for text in [
            "",
            "%",
            "40",
            "%40%",
            "101%",
            "-1%",
            "1,000%",
            "1.2.3%",
            ".5%",
            "5.%",
            "about 40%",
            "40% of 3",
            "NaN%",
            "1e1%",
        ] {
            assert_eq!(percent_of(text), None, "{text}");
        }
    }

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
    fn a_reading_names_each_direction_without_guessing() {
        for (orientation, json, short) in [
            (Some(Orientation::Portrait), "\"portrait\"", "portrait"),
            (
                Some(Orientation::LandscapeLeft),
                "\"landscape_left\"",
                "landscape_left",
            ),
            (
                Some(Orientation::LandscapeRight),
                "\"landscape_right\"",
                "landscape_right",
            ),
            (
                Some(Orientation::UpsideDown),
                "\"upside_down\"",
                "upside_down",
            ),
            (None, "null", "orientation=?"),
        ] {
            let mut tree = tree(vec![element(&[0], Some("OK"), None)]);
            tree.screen.orientation = orientation;
            let said = tree.json();
            assert!(said.contains(&format!("\"orientation\":{json}")), "{said}");
            let said = tree.short();
            assert!(said.contains(&format!(" | {short} | ")), "{said}");
        }
    }

    #[test]
    fn fields_are_told_apart_as_a_phone_marks_them() {
        let tree = tree(vec![
            element(&[17, 18, 21, 33, 37], Some("City"), Some("abc")),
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
                .contains("text_field \"City\" focused value=\"abc\"")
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
        for name in [
            "비밀 번호",
            "비\u{200b}밀번호",
            "\u{1107}\u{1175}번",
            "ＰＩＮ",
            "PIN번호",
            "인증 번호 입력",
            "카드 번호",
            "계좌번호",
            "주민등록번호 앞자리",
            "승인번호",
            "Security-Code",
            "one time code",
            "API Key",
        ] {
            assert_eq!(field(&web, name, None), ValueStatus::Withheld, "{name}");
            assert_eq!(field(&[10], name, None), ValueStatus::Withheld, "{name}");
        }
        for id in [
            "login-pin",
            "userPassword",
            "cardPin2",
            "otp_1",
            "api_key",
            "accessToken",
            "cc-number",
            "MyOTPField",
            "PINEntryView",
            "CVVInput",
            "otpinput",
            "pinTextField",
            "OTP1Field",
            "PINs",
            "use2FA",
            "2FACode",
            "row1PIN",
            "2fa",
        ] {
            assert_eq!(field(&web, "", Some(id)), ValueStatus::Withheld, "{id}");
        }
        for name in [
            "Spinner",
            "Shopping",
            "도시",
            "PINEAPPLE",
            "Passenger",
            "text field",
        ] {
            assert_eq!(field(&web, name, None), ValueStatus::Read, "{name}");
        }
        // Nobody says what it is.
        assert_eq!(field(&web, " ", None), ValueStatus::Withheld);
        // Not on a web page.
        assert_eq!(field(&[18, 33], "메모", None), ValueStatus::Withheld);
        assert_eq!(field(&[10, 33], "", None), ValueStatus::MaybePlaceholder);
    }

    #[test]
    fn only_an_ordinary_field_keeps_a_mark_of_an_absent_value() {
        let mut secret = element(&[FIELD], Some("City"), None);
        secret.identifier = Some("password".into());
        let mut label = element(&[6], Some("orchard"), None);
        label.identifier = Some("copy-orchard".into());
        let tree = tree(vec![
            element(&[FIELD], Some("City"), None),
            secret,
            label,
            element(&[24], Some("Password"), Some("orchard")),
        ]);
        assert!(tree.elements[0].holds.is_some());
        assert!(tree.elements[1].holds.is_none());
        let label = &tree.elements[2];
        assert!(label.holds.is_none());
        assert!(label.name.is_none() && label.identifier.is_none());
        assert_eq!(label.withheld, ["name", "identifier"]);
    }

    #[test]
    fn both_the_name_and_the_identifier_matter_when_one_is_unclear() {
        let long = "long ".repeat(300);
        for (other, is_password) in [("City", false), ("Password", true)] {
            for (name, id) in [(long.as_str(), other), (other, long.as_str())] {
                let mut field = element(&[17, FIELD], Some(name), Some("orchard"));
                field.identifier = Some(id.into());
                let tree = tree(vec![field, element(&[6], Some("orchard"), None)]);
                let field = &tree.elements[0];
                assert_eq!(field.value_status, ValueStatus::Withheld);
                assert_eq!(field.holds, None);
                assert_eq!(tree.elements[1].name.is_none(), is_password);
            }
        }
    }

    #[test]
    fn a_web_field_is_only_shown_when_its_identifier_could_be_read() {
        let status = |bits: &[u32], has_ids, is_odd| {
            let mut raw = raw(vec![element(bits, Some("City"), Some("Seoul"))]);
            raw.has_ids = has_ids;
            raw.elements[0].is_odd = is_odd;
            Tree::new(raw, !has_ids, None).elements[0].value_status
        };
        let (web, web_search) = ([17, 18], [10, 17, 18]);
        assert_eq!(status(&web, true, false), ValueStatus::Read);
        for (has_ids, is_odd) in [(false, false), (true, true)] {
            assert_eq!(status(&web, has_ids, is_odd), ValueStatus::Withheld);
            assert_eq!(status(&web_search, has_ids, is_odd), ValueStatus::Withheld);
        }
        // In an app, a search field says what it is.
        assert_eq!(status(&[10], false, false), ValueStatus::MaybePlaceholder);
    }

    #[test]
    fn a_name_of_a_secret_is_known_in_several_languages() {
        for name in [
            "유효 기간",
            "카드 유효기간",
            "MM/YY",
            "MM / YYYY",
            "Expiry date",
            "Expiration",
            "인증 문자",
            "パスワード",
            "ﾊﾟｽﾜｰﾄﾞ",
            "暗証番号",
            "密码",
            "請輸入密碼",
            "Contraseña",
            "Clave",
            "Passwort",
            "Kennwort eingeben",
            "Mot de passe",
            "Senha",
        ] {
            assert_eq!(names_a_secret(name), Some(true), "{name}");
        }
        for name in [
            "기간",
            "Expired orders",
            "Enclave",
            "名前",
            "Dirección",
            "Desenhar",
            "Passt",
            "Comma",
        ] {
            assert_eq!(names_a_secret(name), Some(false), "{name}");
        }
    }

    #[test]
    fn only_a_name_with_a_purpose_says_what_a_field_is_for() {
        for name in [
            "Text field",
            "텍스트 필드",
            "입력",
            "입력란",
            "텍스트를 입력하세요",
            "Enter text here",
            "*",
            "-",
            "1",
            "",
            " ",
            "Field 2",
            "Type something",
            "Tap to edit",
            "Edit box",
            "Write here",
            "Add text",
            "UITextField",
            "입력해 주십시오",
            "빈 칸",
            "편집",
            "Unnamed",
        ] {
            assert!(!says_a_purpose(name), "{name}");
        }
        for name in [
            "메시지",
            "제목",
            "Enterprise",
            "Editor",
            "Typeface",
            "To",
            "성",
            "Address",
            "Something else",
            "이름 입력",
            "검색",
        ] {
            assert!(says_a_purpose(name), "{name}");
        }
    }

    #[test]
    fn a_value_that_looks_like_a_code_or_is_partly_hidden_is_not_shown() {
        let status = |bits: &[u32], value| {
            let tree = tree(vec![element(bits, Some("City"), Some(value))]);
            tree.elements[0].value_status
        };
        let web = [17, 18];
        for value in ["1234", "123 456", "123-456", "１２３４５６", "12345678"] {
            assert_eq!(status(&web, value), ValueStatus::Withheld, "{value}");
            assert_eq!(status(&[10], value), ValueStatus::Withheld, "{value}");
            assert_eq!(status(&[6], value), ValueStatus::Read, "{value}");
        }
        for value in ["123", "123456789", "1234 A"] {
            assert_eq!(status(&web, value), ValueStatus::Read, "{value}");
        }
        for value in ["••••••a", "∙∙∙7", "⬤⬤⬤⬤", "a*"] {
            assert_eq!(status(&web, value), ValueStatus::Withheld, "{value}");
        }
        for value in ["••••••a", "**** 4242", "◦◦◦"] {
            assert_eq!(status(&[6], value), ValueStatus::Withheld, "{value}");
        }
        assert_eq!(status(&[6], "뉴스 • 3시간 전"), ValueStatus::Read);
    }

    /// The name, the identifier and the value of every element.
    fn texts(tree: &Tree) -> Vec<[Option<&str>; 3]> {
        let texts = |e| {
            let e: &Element = e;
            [&e.name, &e.identifier, &e.value].map(|text| text.as_deref())
        };
        tree.elements.iter().map(texts).collect()
    }

    #[test]
    fn what_is_shown_tells_a_withheld_name_from_none() {
        let shows = |password, name| {
            let password = element(&[17, 18, 24], Some("Password"), password);
            let tree = tree(vec![password, element(&[6], name, None)]);
            (tree.elements[1].name.clone(), tree.shows())
        };
        let withheld = shows(Some("hunter22"), Some("hunter22"));
        assert!(withheld == shows(Some("other words"), Some("other words")));
        let none = shows(Some("hunter22"), None);
        assert_eq!((&withheld.0, &none.0), (&None, &None));
        assert!(withheld.1 != none.1);
    }

    #[test]
    fn a_password_is_left_out_of_every_other_text() {
        for (bits, name) in [(&[17, 18, 24][..], "hunter22"), (&[17, 18], "Password")] {
            let mut elements = vec![
                element(bits, Some(name), Some("hunter22")),
                element(&[6], Some("You typed H\u{200b}UNTER 22!"), Some("ok")),
                element(&[6], Some("Hint"), Some("not hunter22")),
                element(&[0], Some("Sign in"), Some("again")),
            ];
            elements[3].identifier = Some("button-hunter22".into());
            let tree = tree(elements);
            assert_eq!(
                texts(&tree)[1..],
                [
                    [None, None, Some("ok")],
                    [Some("Hint"), None, None],
                    [Some("Sign in"), None, Some("again")],
                ]
            );
            assert_eq!(tree.elements[1].withheld, ["name"]);
            assert_eq!(tree.elements[2].value_status, ValueStatus::Withheld);
            assert_eq!(tree.elements[3].withheld, ["identifier"]);
            for text in [tree.json(), tree.short(), format!("{tree:?}")] {
                assert!(!text.to_lowercase().contains("hunter"), "{text}");
            }
            assert!(tree.short().contains("[e2] text \"\" name=withheld"));
        }
    }

    #[test]
    fn a_value_that_is_withheld_to_be_careful_only_takes_texts_of_its_own_element() {
        let mut display = element(&[33], Some("Total"), Some("56"));
        display.identifier = Some("StandardInputView;value:56".into());
        let mut elements = vec![display, element(&[33], Some("Row 7007"), Some("7007"))];
        let others: Vec<_> = (0..10)
            .map(|n| element(&[5], Some(&format!("{n}56")), None))
            .collect();
        elements.extend(others);
        let tree = tree(elements);
        assert_eq!(texts(&tree)[0], [Some("Total"), None, None]);
        assert_eq!(tree.elements[0].withheld, ["identifier"]);
        assert_eq!(texts(&tree)[1], [None, None, None]);
        assert!(tree.elements[2..].iter().all(|e| e.name.is_some()));
    }

    #[test]
    fn a_few_typed_letters_do_not_take_the_name_of_their_own_field() {
        let of = |bits: &[u32], name, value| {
            let mut field = element(bits, Some(name), Some(value));
            field.identifier = Some(format!("field-{value}"));
            let tree = tree(vec![field]);
            let e = &tree.elements[0];
            assert_eq!(
                (&e.identifier, e.value_status),
                (&None, ValueStatus::Withheld)
            );
            e.name.is_some()
        };
        assert!(of(&[18], "Name", "a") && of(&[18], "이름", "이") && of(&[33], "Name", "nam"));
        assert!(!of(&[18], "Names", "Name") && !of(&[33], "Row 7007", "7007"));
        // An empty field may give its name. With a digit, it was more likely typed.
        assert!(of(&[18], "City name", "City name") && of(&[18], "메모", "메모"));
        assert!(!of(&[18], "Room 12", "Room 12") && !of(&[33], "7", "7"));
    }

    #[test]
    fn names_of_fields_for_codes_are_known() {
        let field = |name: &str, id: Option<&str>| {
            let mut field = element(&[17, 18], Some(name), Some("ab12cd"));
            field.identifier = id.map(Into::into);
            tree(vec![field]).elements[0].value_status
        };
        for id in [
            "userpwd",
            "loginpwd",
            "newpwd",
            "userpw",
            "loginpw",
            "userpin",
            "newpin",
            "smsotp",
            "cardcvc",
            "backupcode",
            "smscode",
            "cardno",
            "juminno",
            "newpin2",
            "codeField",
            "code-1",
            "codeInput1",
            "digit_1_input",
            "digitInput1",
            "logincode",
            "vcode",
            "vcodeInput",
            "sessionid",
            "sessionId",
            "authkey",
        ] {
            assert_eq!(field("", Some(id)), ValueStatus::Withheld, "{id}");
        }
        for name in [
            "Code",
            "Enter code",
            "Enter the code",
            "코드",
            "코드 입력",
            "확인번호",
            "SMS code",
            "Backup code",
            "인증키",
            "복구 문구",
            "니모닉",
            "Digit 1",
            "Digit 2 of 6",
            "숫자 1",
            "1번째 숫자",
            "Login code",
            "6-digit code",
            "Code 1",
            "Character 1 of 6",
            "1번째 자리",
            "첫 번째 숫자",
            "두 번째 자리",
            "First digit",
            "Second digit",
            "1st digit",
            "Enter digit 1",
            "보안 답변",
            "Security answer",
            "비밀 문구",
            "시드 문구",
            "보안키",
            "License key",
        ] {
            assert_eq!(field(name, None), ValueStatus::Withheld, "{name}");
        }
        for name in [
            "Country code",
            "Postal code",
            "Discard notes",
            "Spin",
            "Topping",
            "Digital",
            "숫자",
            "First name",
            "Session ideas",
            "Dev code",
            "보안 키보드",
            "1번째 항목",
        ] {
            assert_eq!(field(name, None), ValueStatus::Read, "{name}");
        }
    }

    /// Whatever lost a text would say what was typed.
    #[test]
    fn one_character_is_not_looked_for_anywhere() {
        let screen = |fields: Vec<RawElement>, texts: &[&str]| {
            let mut all: Vec<_> = texts
                .iter()
                .flat_map(|text| {
                    [(5, None), (0, None), (6, Some(*text)), (5, Some(*text))].map(
                        |(bit, value)| {
                            let mut e = element(&[bit], Some(text), value);
                            e.identifier = Some((*text).to_owned());
                            e
                        },
                    )
                })
                .collect();
            all.push(element(&[53], Some("Wi-Fi"), Some("1")));
            let count = all.len();
            all.extend(fields);
            let tree = tree(all);
            assert!(tree.elements[count..].iter().all(|e| {
                (e.value.as_ref(), e.value_status) == (None, ValueStatus::Withheld)
                    && e.name.is_some()
                    && e.identifier.is_some()
            }));
            let lines: Vec<_> = tree.elements.iter().map(Element::line).collect();
            (serde_json::to_string(&tree.elements).unwrap(), lines)
        };
        let texts = ["1", "2", "a", "ㅎ", "0", "123", "ABC"];
        let field = |bits: &[u32], name: &str, typed: &str| {
            let mut field = element(bits, Some(name), Some(typed));
            field.identifier = Some(format!("{name}-input"));
            field
        };
        let password = |typed| screen(vec![field(&[17, 18, 24], "PIN 1a", typed)], &texts);
        let boxes = |typed: &str| {
            let boxes = (1..=6).map(|n| field(&[17, 18], &format!("Digit {n}"), typed));
            screen(boxes.collect(), &texts)
        };
        for typed in ["2", "a", "A", "ㅎ", "１", "0"] {
            assert_eq!(password(typed), password("1"), "{typed}");
            assert_eq!(boxes(typed), boxes("1"), "{typed}");
        }
        assert!(!password("1").0.contains("withheld\":[\""));
    }

    #[test]
    fn only_known_names_of_keys_stay_when_they_are_the_password() {
        let left = |bit, name: &str| {
            let mut e = element(&[bit], Some(name), Some(name));
            e.identifier = Some(name.into());
            let tree = tree(vec![element(&[24], None, Some(name)), e]);
            let e = &tree.elements[1];
            [&e.name, &e.identifier, &e.value].map(Option::is_some)
        };
        for name in ["123", "ABC", "space", "Shift", "return", "delete"] {
            assert_eq!(left(5, name), [true, true, false], "{name}");
            assert_eq!(left(0, name), [false; 3], "{name}");
        }
        for name in ["12", "hunter22", "456"] {
            assert_eq!(left(5, name), [false; 3], "{name}");
        }
    }

    #[test]
    fn a_number_is_found_however_it_is_divided() {
        let is_left = |bits: &[u32], secret, text| {
            let field = element(bits, None, Some(secret));
            let tree = tree(vec![field, element(&[6], Some(text), None)]);
            tree.elements[1].name.is_some()
        };
        for (secret, text) in [
            ("4242424242424242", "Pay with 4242-4242-4242-4242"),
            ("4242-4242-4242-4242", "4242 4242 4242 4242"),
            ("4242 4242 4242 4242", "4242.4242.4242.4242!"),
            ("900101-1234567", "9001011234567"),
            ("9001011234567", "주민번호 900101-1234567"),
            ("737", "CVC 737"),
            ("737", "(737)"),
            ("737", "CVC737"),
            ("a1b", "Code: A1B."),
            ("1234", "Code 1234"),
            ("1234", "code:1234."),
            ("1234", "1 2 3 4"),
            ("1234", "Code 1-2-3-4"),
            ("1-2-3-4", "1234"),
            ("12:34", "At 12:34"),
            ("12345", "1 - 2 - 3 - 4 - 5"),
            ("１２３４", "1234"),
            ("123456", "12:34:56"),
            ("123456", "₩123,456"),
        ] {
            assert!(!is_left(&[24], secret, text), "{secret}: {text}");
        }
        for (secret, text) in [
            ("4242424242424242", "Card that ends in 4242"),
            ("737", "1737"),
            ("737", "Boeing 7370"),
            ("73", "Row 73"),
            ("7", "Item 7"),
            ("a1b", "a1b2"),
            ("1234", "12:34"),
            ("1234", "₩1,234"),
            ("1234", "12 34"),
            ("1234", "1-2 3-4"),
            ("1234", "1a2a3a4"),
            ("12345", "₩12,345"),
            ("12345", "1:23:45"),
        ] {
            assert!(is_left(&[24], secret, text), "{secret}: {text}");
        }
        // Withheld to be careful, it only takes the texts of its own element.
        let own = |name: &str, secret| {
            let tree = tree(vec![element(&[18], Some(name), Some(secret))]);
            tree.elements[0].name.is_some()
        };
        assert!(!own("Card 4242 4242 4242 4242", "4242-4242-4242-4242"));
        assert!(is_left(&[18], "4242-4242-4242-4242", "4242 4242 4242 4242"));
        assert!(!own("Row 1234", "1234") && own("At 12:34", "1234"));
    }

    #[test]
    fn the_hint_of_a_password_field_takes_no_other_text() {
        let left = |name, value| {
            let password = element(&[17, 18, 24], Some(name), Some(value));
            let text = format!("Forgot? {value}");
            let tree = tree(vec![password, element(&[0], Some(&text), None)]);
            let [field, button] = &tree.elements[..] else {
                unreachable!()
            };
            assert_eq!(
                (&field.value, field.value_status),
                (&None, ValueStatus::Withheld)
            );
            assert!(!tree.short().contains("value=\""));
            (field.name.is_some(), button.name.is_some())
        };
        for (name, value) in [
            ("Password", "Password"),
            ("Sign in", "passcode"),
            ("암호", "암호"),
            ("비밀번호", "비밀 번호"),
            ("", "인증번호"),
            ("Password", "Required"),
            ("Enter your password", "Enter your password"),
            ("비밀번호를 입력하세요", "비밀번호를 입력하세요"),
            ("Password", "••••••••"),
        ] {
            assert_eq!(left(name, value), (true, true), "{value}");
        }
        // These may have been typed, also where the app repeats them as the name.
        for value in ["hunter22", "Password123", "mypassword!7"] {
            assert_eq!(left(value, value), (false, false), "{value}");
            assert_eq!(left("Password", value), (true, false), "{value}");
        }
    }

    #[test]
    fn one_typed_letter_takes_no_name_from_another_element() {
        let names = ["Save", "Cancel", "Search", "이름", "이", "a", "취소"];
        let left = |bits: &[u32], name, value, has_ids| {
            let mut all = vec![element(bits, name, Some(value))];
            all.extend(names.map(|name| element(&[0], Some(name), Some("a이"))));
            let mut raw = raw(all);
            raw.has_ids = has_ids;
            let tree = Tree::new(raw, !has_ids, None);
            let left = tree.elements[1..].iter();
            left.filter(|e| e.name.is_some() && e.value.is_some())
                .count()
        };
        for value in ["a", "이"] {
            // A search field, one on a web page, and text fields in both.
            for bits in [&[10][..], &[10, 17, 18], &[18], &[17, 18]] {
                for has_ids in [true, false] {
                    for name in [None, Some("Search")] {
                        assert_eq!(left(bits, name, value, has_ids), names.len(), "{bits:?}");
                    }
                }
            }
            // Nor when it is a password.
            for (bits, name) in [(&[24][..], None), (&[18], Some("PIN"))] {
                assert_eq!(left(bits, name, value, true), names.len(), "{bits:?}");
            }
        }
    }

    #[test]
    fn a_password_is_looked_for_inside_of_texts_from_four_characters_on() {
        let name = |password| {
            let field = element(&[24], None, Some(password));
            let tree = tree(vec![field, element(&[0], Some("Row 1234 가나다라"), None)]);
            tree.elements[1].name.is_some()
        };
        for password in ["", " ", "\u{200b}", "••••", "123", "가나다", "9999"] {
            assert!(name(password), "{password:?}");
        }
        for password in ["1234", "가나다라", "1 2 3 4"] {
            assert!(!name(password), "{password:?}");
        }
    }

    #[test]
    fn a_text_that_is_too_long_to_compare_is_only_left_out_next_to_a_password() {
        let long = "long ".repeat(300);
        let name = |bits: &[u32], value| {
            let field = element(bits, None, value);
            let tree = tree(vec![field, element(&[0], Some(&long), None)]);
            tree.elements[1].name.is_some()
        };
        assert!(name(&[24], None) && name(&[24], Some("•••")));
        assert!(name(&[18], Some("hunter22")) && name(&[33], Some("1")));
        assert!(!name(&[24], Some("hunter22")) && !name(&[24], Some(&long)));
        // In the element itself, a long text is left out when it has the value.
        let own = |value: &str| {
            let tree = tree(vec![element(&[18], Some(&long), Some(value))]);
            tree.elements[0].name.is_some()
        };
        assert!(own("hunter22") && !own("long") && own(&long));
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
