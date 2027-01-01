//! Finds the one element that a caller means on a screen that was just read.
//!
//! Only looks at the reading. Whether the app may be used and is still in front is
//! up to whoever presses.

use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, PoisonError},
};

use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};

use super::{choices, written};
use crate::{
    control::{
        Picker, Unpicked,
        tree::{self, Element, Orientation, Tree, ValueStatus},
    },
    risk,
};

/// More would only fill the answer.
const MOST_CHOICES: usize = 20;

/// The same kinds as in a reading.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, clap::ValueEnum, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[value(rename_all = "snake_case")]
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

impl From<tree::Kind> for Kind {
    fn from(kind: tree::Kind) -> Self {
        match kind {
            tree::Kind::Switch => Self::Switch,
            tree::Kind::PasswordField => Self::PasswordField,
            tree::Kind::SearchField => Self::SearchField,
            tree::Kind::TextField => Self::TextField,
            tree::Kind::Link => Self::Link,
            tree::Kind::Key => Self::Key,
            tree::Kind::Button => Self::Button,
            tree::Kind::Heading => Self::Heading,
            tree::Kind::Text => Self::Text,
            tree::Kind::Unknown => Self::Unknown,
        }
    }
}

/// Which element is meant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Named {
    /// Exactly like on the screen. Empty for the only field of its type, see
    /// [`Self::by_type`].
    pub name: String,
    pub kind: Option<Kind>,
    /// Which one of several, from the top of the list, beginning with 1.
    pub number: Option<usize>,
    /// The number of the screen that the caller chose from. If it says something else
    /// by now, nothing is tapped.
    #[serde(default)]
    pub screen: Option<String>,
}

impl Named {
    /// What finds this element on this screen.
    pub(super) fn of(tree: &Tree, element: &Element) -> Self {
        let mut named = Self {
            name: choices::name_of(element).into(),
            kind: Some(element.kind.into()),
            number: None,
            screen: Some(tree.screen_id.clone()),
        };
        let mut total = 0;
        let mut position = None;
        for e in tree.elements.iter().filter(|e| named.fits(e)) {
            total += 1;
            if position.is_none() && e.id == element.id {
                position = Some(total);
            }
        }
        if total > 1 {
            named.number = position;
        }
        named
    }

    /// Count only the requested names, but count them over the entire reading.
    /// An escaped label can match both its literal and its written spelling.
    pub(super) fn for_choices(tree: &Tree, selected: &[&Element]) -> Vec<Self> {
        if selected.is_empty() {
            return Vec::new();
        }
        let mut groups = HashMap::new();
        let mut escaped = false;
        for e in selected {
            let name = choices::name_of(e);
            escaped |= name.contains('\\');
            let (_, ids) = groups
                .entry(Kind::from(e.kind))
                .or_insert_with(HashMap::new)
                .entry(name)
                .or_insert_with(|| (0, HashMap::new()));
            ids.insert(e.id.as_str(), 0);
        }
        for e in &tree.elements {
            let kind = Kind::from(e.kind);
            let Some(names) = groups.get_mut(&kind) else {
                continue;
            };
            let mut count = |name: &str| {
                if let Some((total, ids)) = names.get_mut(name) {
                    *total += 1;
                    if let Some(position) = ids.get_mut(e.id.as_str())
                        && *position == 0
                    {
                        *position = *total;
                    }
                }
            };
            let field = matches!(kind, Kind::TextField | Kind::SearchField);
            if field {
                count("");
            }
            if let Some(name) = e.name.as_deref() {
                if !field || !name.is_empty() {
                    count(name);
                }
                if escaped {
                    let shown = written(name);
                    if shown != name {
                        count(&shown);
                    }
                }
            }
        }
        selected
            .iter()
            .map(|e| {
                let kind = Kind::from(e.kind);
                let name = choices::name_of(e);
                let (total, ids) = &groups[&kind][name];
                let position = ids[e.id.as_str()];
                Self {
                    name: name.into(),
                    kind: Some(kind),
                    number: (*total > 1 && position != 0).then_some(position),
                    screen: Some(tree.screen_id.clone()),
                }
            })
            .collect()
    }

    /// The only field of this type on the screen, whatever it is called. Some iPhones give a
    /// search field no name, and what is in it may be what somebody typed. `None` for
    /// something that is no field for a text.
    pub fn by_type(kind: Kind) -> Option<Self> {
        let named = Self::only(String::new(), Some(kind));
        named.is_by_type().then_some(named)
    }

    /// Something by its name, or a field by its type alone.
    pub fn chosen(name: Option<String>, kind: Option<Kind>) -> Result<Self, &'static str> {
        match (name, kind) {
            (Some(name), kind) => Ok(Self::only(name, kind)),
            (None, Some(kind)) => Self::by_type(kind).ok_or(
                "only a search_field or a text_field can be chosen by its type alone. Give the name too",
            ),
            (None, None) => Err("give the name of something on the screen"),
        }
    }

    pub(super) fn is_by_type(&self) -> bool {
        let is_field = matches!(self.kind, Some(Kind::SearchField | Kind::TextField));
        self.name.is_empty() && is_field && self.number.is_none()
    }

    pub(super) fn fits(&self, element: &Element) -> bool {
        if self.is_by_type() {
            return self.kind == Some(element.kind.into());
        }
        // Someone could copy it from the text of the screen.
        let is_called = |name: &str| {
            name == self.name || self.name.contains('\\') && written(name) == self.name
        };
        element.name.as_deref().is_some_and(is_called)
            && self.kind.is_none_or(|kind| kind == element.kind.into())
    }

    /// The only one with this name, on whatever screen is there.
    pub fn only(name: String, kind: Option<Kind>) -> Self {
        Self {
            name,
            kind,
            number: None,
            screen: None,
        }
    }
}

/// Something in one app that was chosen once, to be found again later.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    /// A bundle ID.
    pub app: String,
    #[serde(flatten)]
    primary: Placement,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    other: Vec<Placement>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Placement {
    // Earlier versions saved upright places only.
    #[serde(default = "portrait")]
    orientation: Orientation,
    kind: Kind,
    name: String,
    /// The size of the screen in points.
    pub screen: (f64, f64),
    /// Where its middle was, as fractions of the screen.
    pub at: (f64, f64),
}

fn portrait() -> Orientation {
    Orientation::Portrait
}

impl Spot {
    fn placements(&self) -> impl Iterator<Item = &Placement> {
        std::iter::once(&self.primary).chain(&self.other)
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.placements().map(|p| p.name.as_str())
    }

    pub(crate) fn update(&mut self, newer: Spot) {
        let placement = newer.primary;
        if self.primary.orientation == placement.orientation {
            self.primary = placement;
        } else {
            self.other
                .retain(|p| p.orientation != placement.orientation);
            self.other.push(placement);
        }
    }

    fn placement(&self, tree: &Tree) -> Result<&Placement, Unclear> {
        let way = tree
            .screen
            .direction()
            .map_err(|_| Unclear::OtherDirection)?;
        self.placements()
            .find(|p| p.orientation == way)
            .ok_or(Unclear::OtherDirection)
    }

    fn find<'a>(&self, tree: &'a Tree) -> Result<&'a Element, Unclear> {
        self.placement(tree)?.find(tree)
    }

    /// The point this far to the right of its middle and below it, all as fractions of the
    /// screen. It can be outside of the screen.
    pub fn beside(&self, tree: &Tree, by: (f64, f64)) -> Result<(f64, f64), Unclear> {
        let at = self.find(tree)?.tap;
        let (Some(at), Some((width, height))) = (at, size_of(tree)) else {
            return Err(Unclear::NotTappable);
        };
        Ok((at.x / width + by.0, at.y / height + by.1))
    }
}

impl Placement {
    /// Its name and type have to be there. Only when several have them, the one that is
    /// where this was is meant.
    fn find<'a>(&self, tree: &'a Tree) -> Result<&'a Element, Unclear> {
        let mut named = Named {
            name: self.name.clone(),
            kind: Some(self.kind),
            number: None,
            screen: None,
        };
        let unclear = match find(tree, &named) {
            Err(unclear @ Unclear::Ambiguous(_)) => unclear,
            found => return found,
        };
        if size_of(tree) != Some(self.screen) {
            return Err(unclear);
        }
        let (x, y) = (self.at.0 * self.screen.0, self.at.1 * self.screen.1);
        let is_there = |e: &&Element| {
            e.frame.as_ref().is_some_and(|f| {
                (f.x..f.x + f.width).contains(&x) && (f.y..f.y + f.height).contains(&y)
            })
        };
        let same = tree.elements.iter().filter(|e| named.fits(e));
        let there: Vec<usize> = same
            .zip(1..)
            .filter(|(e, _)| is_there(e))
            .map(|(_, number)| number)
            .collect();
        let [number] = there[..] else {
            return Err(unclear);
        };
        named.number = Some(number);
        find(tree, &named)
    }
}

fn size_of(tree: &Tree) -> Option<(f64, f64)> {
    tree.screen.width.zip(tree.screen.height)
}

/// What finds this one again.
pub fn spot(tree: &Tree, app: &str, wanted: &Named) -> Result<Spot, Unclear> {
    let element = find(tree, wanted)?;
    let (Some(at), Some(screen)) = (element.tap, size_of(tree)) else {
        return Err(Unclear::NotTappable);
    };
    let spot = Spot {
        app: app.into(),
        primary: Placement {
            orientation: tree
                .screen
                .direction()
                .map_err(|_| Unclear::OtherDirection)?,
            kind: element.kind.into(),
            name: element.name.clone().unwrap_or_default(),
            screen,
            at: (at.x / screen.0, at.y / screen.1),
        },
        other: Vec::new(),
    };
    // Two in the same place could not be told apart later.
    match spot.find(tree)?.id == element.id {
        true => Ok(spot),
        false => Err(Unclear::NotTappable),
    }
}

/// A part of one app, from its top left to its bottom right corner, as fractions of the
/// screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    /// A bundle ID.
    pub app: String,
    pub from: (f64, f64),
    pub to: (f64, f64),
}

/// What a tap is for.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wanted {
    Named(Named),
    Spot(Spot),
    /// Only when the tap goes to the one of these that belongs to the app.
    Inside(Box<Wanted>, Vec<Bounds>),
}

impl Wanted {
    /// Without the part that it has to be in.
    pub fn what(&self) -> &Self {
        match self {
            Self::Inside(wanted, _) => wanted.what(),
            wanted => wanted,
        }
    }

    fn find<'a>(&self, tree: &'a Tree) -> Result<&'a Element, Unclear> {
        let (wanted, bounds) = match self {
            Self::Named(named) => return find(tree, named),
            Self::Spot(spot) => return spot.find(tree),
            Self::Inside(wanted, bounds) => (wanted, bounds),
        };
        let mut bounds = bounds.iter();
        let here = bounds.find(|part| tree.app.bundle_id.as_ref() == Some(&part.app));
        let here = here.ok_or(Unclear::NoZone)?;
        let element = wanted.find(tree)?;
        let (Some(at), Some((width, height))) = (element.tap, size_of(tree)) else {
            return Err(Unclear::NotTappable);
        };
        let is_inside = (here.from.0..=here.to.0).contains(&(at.x / width))
            && (here.from.1..=here.to.1).contains(&(at.y / height));
        is_inside.then_some(element).ok_or(Unclear::Outside)
    }
}

/// One of several that fit. The name is the one that was asked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub number: usize,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// The middle in points.
    pub at: Option<(f64, f64)>,
}

/// Why nothing is pressed. These can say what is on the screen, so they are only for
/// those who may see it.
#[derive(Debug, Clone, PartialEq)]
pub enum Unclear {
    NoName,
    /// The Home Screen, or something of the system such as Control Center. The iPhone
    /// does not say which, also when it says that the Home Screen is in front.
    NoApp,
    /// Something on the screen did not arrive, so nobody knows if there is another.
    Incomplete,
    NotFound,
    Ambiguous(Vec<Choice>),
    /// Nothing or more than one thing of a type that was given without a name.
    NoField,
    SeveralFields,
    /// There are not that many.
    NoSuchNumber(usize),
    /// It is disabled, or nowhere on the screen.
    NotTappable,
    /// Only in a batch, where nobody looks before it.
    Risky,
    /// The same for a key with one digit, except in Calculator.
    OfACode,
    /// Only for a [`Spot`]: this is another app.
    OtherApp,
    OtherDirection,
    /// Only for [`Wanted::Inside`]: this app has no such part, or it is not in there.
    NoZone,
    Outside,
}

impl Unclear {
    /// Where nothing is chosen by its number.
    pub fn in_batch(&self) -> String {
        match self {
            Self::Ambiguous(_) => "several things on the screen have this name, and a batch cannot choose one by its number. Give the type if only one is of that type, or tap it in a request of its own".into(),
            unclear => unclear.to_string(),
        }
    }
}

impl fmt::Display for Unclear {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoName => write!(f, "give the name of something on the screen"),
            Self::NoApp => write!(
                f,
                "this may be the Home Screen or something like Control Center, where nothing is tapped by its name"
            ),
            Self::Incomplete => write!(
                f,
                "a part of the screen did not arrive, so there may be another one with this name"
            ),
            Self::NotFound => write!(f, "nothing on the screen has exactly this name"),
            Self::NoField => write!(f, "no field of this type is on the screen"),
            Self::SeveralFields => write!(
                f,
                "several fields of this type are on the screen, so give the name of one"
            ),
            Self::NoSuchNumber(count) => write!(f, "only {count} on the screen have this name"),
            Self::NotTappable => write!(f, "it is turned off or not on the screen"),
            Self::OtherApp => write!(
                f,
                "the app in front is not the one that this place was saved for"
            ),
            Self::OtherDirection => {
                f.write_str("this place was not saved for this screen direction")
            }
            Self::NoZone => write!(f, "the app in front has no zone with this name"),
            Self::Outside => write!(f, "it is on the screen, but not in this zone"),
            Self::Risky => write!(
                f,
                "it may send something, or may not be undone, so a batch stops before it. Look at the screen first, and tap it in a request of its own"
            ),
            Self::OfACode => f.write_str(choices::OF_A_CODE),
            Self::Ambiguous(choices) => {
                write!(f, "several have this name, so choose one by its number:")?;
                for choice in choices.iter().take(MOST_CHOICES) {
                    let kind = serde_json::to_value(choice.kind).unwrap_or_default();
                    let kind = kind.as_str().unwrap_or("unknown");
                    write!(f, " {}: {kind}", choice.number)?;
                    match choice.at {
                        Some((x, y)) => write!(f, " at {x:.0},{y:.0};")?,
                        None => write!(f, " not on the screen;")?,
                    }
                }
                match choices.len().checked_sub(MOST_CHOICES) {
                    Some(more @ 1..) => write!(f, " and {more} more"),
                    _ => Ok(()),
                }
            }
        }
    }
}

/// For [`Control::tap_read`], which only passes on a text. The second part says why
/// nothing was chosen.
///
/// [`Control::tap_read`]: crate::control::Control::tap_read
pub fn picker(
    wanted: Wanted,
) -> (
    impl FnMut(&Tree) -> Result<String, String> + Send + 'static,
    impl FnOnce() -> Option<Unclear>,
) {
    let (_, pick, why) = with_hint(wanted);
    (move |tree| pick.choose(tree, None), move || why.take())
}

pub(crate) struct Lookup {
    wanted: Wanted,
    why: WhyNot,
    may_use_index: bool,
}

/// Only a unique, unescaped name may use a learned index. An escaped
/// spelling can also refer to a different label. Zones and numbered choices
/// always go through the ordinary selector.
pub(crate) fn with_hint(wanted: Wanted) -> (Option<u64>, Lookup, WhyNot) {
    use std::{
        hash::{BuildHasher, RandomState},
        sync::LazyLock,
    };
    static KEY: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    let key = match &wanted {
        Wanted::Named(n)
            if n.number.is_none()
                && !n.name.trim().is_empty()
                && !n.name.contains('\\')
                && matches!(n.kind, None | Some(Kind::Button)) =>
        {
            Some(KEY.hash_one((&n.name, n.kind.is_some())))
        }
        _ => None,
    };
    let why = WhyNot::default();
    let lookup = Lookup {
        wanted,
        why: why.clone(),
        may_use_index: key.is_some(),
    };
    (key, lookup, why)
}

impl Lookup {
    pub(crate) fn choose(&self, tree: &Tree, hint: Option<usize>) -> Result<String, String> {
        if self.may_use_index
            && let (Some(index), Wanted::Named(named)) = (hint, &self.wanted)
            && let Some(button) = at_index(tree, named, index)
        {
            return Ok(button.id.clone());
        }
        self.wanted.find(tree).map(|e| e.id.clone()).map_err(|why| {
            *self.why.lock() = Some(why);
            "it is not clear what to tap".into()
        })
    }
}

/// An index is only a shortcut for finding the unique current element. A
/// different label can only acquire a different written spelling by escaping
/// a character, which would put a backslash in the requested name.
fn at_index<'a>(tree: &'a Tree, named: &Named, index: usize) -> Option<&'a Element> {
    check(tree).ok()?;
    let button = tree.elements.get(index)?;
    if button.kind != tree::Kind::Button
        || button.tap.is_none()
        || button.enabled == Some(false)
        || button.name.as_ref() != Some(&named.name)
    {
        return None;
    }
    let duplicate = tree.elements.iter().enumerate().any(|(i, e)| {
        i != index && e.name == button.name && (named.kind.is_none() || e.kind == button.kind)
    });
    (!duplicate).then_some(button)
}

/// Why the last look of a [`picker_for_batch`] chose nothing.
#[derive(Clone, Default)]
pub struct WhyNot(Arc<Mutex<Option<Unclear>>>);

impl WhyNot {
    pub fn take(&self) -> Option<Unclear> {
        self.lock().take()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Unclear>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The same for a step of a batch. Nobody looks at the screen before that, so it
/// refuses what a person would have to agree to in a preset.
pub fn picker_for_batch(wanted: Wanted) -> (Picker, WhyNot) {
    batch_picker(wanted, false)
}

pub(crate) fn picker_for_cli(wanted: Wanted) -> (Picker, WhyNot) {
    batch_picker(wanted, true)
}

fn batch_picker(wanted: Wanted, operators: bool) -> (Picker, WhyNot) {
    let why = WhyNot::default();
    let kept = why.clone();
    let plain = operators && matches!(&wanted, Wanted::Named(n) if n.kind.is_none());
    let tap_name = match &wanted {
        Wanted::Named(n) if !n.name.is_empty() && n.number.is_none() && n.screen.is_none() => {
            Some(Arc::from(n.name.as_str()))
        }
        _ => None,
    };
    let pick = Picker::new(move |tree| {
        let is_other = |spot: &Spot| tree.app.bundle_id.as_ref() != Some(&spot.app);
        let (name, found) = match wanted.what() {
            Wanted::Spot(spot) if is_other(spot) => (&spot.primary.name, Err(Unclear::OtherApp)),
            Wanted::Spot(spot) => match spot.placement(tree) {
                Ok(place) => (&place.name, wanted.find(tree)),
                Err(reason) => (&spot.primary.name, Err(reason)),
            },
            Wanted::Named(named) => (&named.name, wanted.find(tree)),
            Wanted::Inside(..) => unreachable!("what() goes through these"),
        };
        let found = match (&wanted, found) {
            (Wanted::Named(n), Err(Unclear::NotFound))
                if operators && n.kind.is_none() && n.number.is_none() && n.screen.is_none() =>
            {
                super::row::operator(tree, name)
                    .and_then(|e| e.name.clone())
                    .ok_or(Unclear::NotFound)
                    .and_then(|name| find(tree, &Named::only(name, None)))
            }
            (_, found) => found,
        };
        let found = found.and_then(|element| {
            let app = tree.app.bundle_id.as_deref();
            if choices::may_be_of_a_code(app, choices::name_of(element)) {
                return Err(Unclear::OfACode);
            }
            // It can be written in another way on the screen.
            let mut names = std::iter::once(&**name).chain(choices::labels_of(element));
            // A field that was chosen by its type may have a name that is not told.
            let is_withheld = element.withheld.contains(&"name");
            match is_withheld || names.any(|name| is_risky(tree, element, name)) {
                true => Err(Unclear::Risky),
                false => Ok(element.id.clone()),
            }
        });
        found.map_err(|unclear| {
            let is_final = matches!(
                unclear,
                Unclear::Risky
                    | Unclear::OfACode
                    | Unclear::NoName
                    | Unclear::OtherApp
                    | Unclear::OtherDirection
                    | Unclear::NoZone
            );
            *kept.lock() = Some(unclear);
            match is_final {
                true => Unpicked::Never,
                false => Unpicked::NotYet,
            }
        })
    });
    (pick.with_tap_name(tap_name, plain), why)
}

/// Only looks whether something like this is on the screen. There may be several, and it
/// need not be something to tap.
pub fn shown_for_batch(wanted: Named) -> (Picker, WhyNot) {
    let why = WhyNot::default();
    let kept = why.clone();
    let pick = Picker::new(move |tree| {
        shown(tree, &wanted).map(|e| e.id.clone()).map_err(|why| {
            let is_final = matches!(why, Unclear::NoName | Unclear::NoApp);
            *kept.lock() = Some(why);
            match is_final {
                true => Unpicked::Never,
                false => Unpicked::NotYet,
            }
        })
    });
    (pick, why)
}

fn shown<'a>(tree: &'a Tree, wanted: &Named) -> Result<&'a Element, Unclear> {
    let by_type = wanted.is_by_type();
    if wanted.name.trim().is_empty() && !by_type {
        return Err(Unclear::NoName);
    }
    check(tree)?;
    let is_shown = |e: &&Element| e.tap.is_some() && wanted.fits(e);
    let found = tree.elements.iter().find(is_shown);
    found.ok_or(match by_type {
        true => Unclear::NoField,
        false => Unclear::NotFound,
    })
}

/// Whether a batch leaves this to a request of its own.
fn is_risky(tree: &Tree, element: &Element, name: &str) -> bool {
    let is_key = |e: &Element| e.kind == tree::Kind::Key;
    let submits = match is_key(element) {
        // Localized operators such as "Add" are not keyboard submit
        // keys. All other risk checks, including prompts, still apply.
        true => risk::key_submits(name) && !super::calculator_key(tree, element),
        false => risk::is_like_submit(name) && tree.elements.iter().any(is_key),
    };
    let texts: Vec<_> = choices::texts(tree).collect();
    let plain = tree.elements.iter().filter(|e| choices::is_plain(e));
    let plain: Vec<_> = plain.flat_map(choices::texts_of).collect();
    submits
        || risk::asks(name) == risk::Asks::NearRisk && choices::has_risk(tree)
        || risk::asks_on(name, &texts, &plain)
        || risk::ends_what_is_asked(name, &texts, &plain).is_some()
}

/// Whether this has to be read again right before the tap, even when the picture stayed
/// still. A small change, such as another number, does not always show there.
pub(crate) fn is_read_twice(tree: &Tree, element: &Element, monitored: bool) -> bool {
    let has_number = |text: &str| text.contains(char::is_numeric);
    let (plain, dangerous) = choices::dangers(tree);
    let around = [&plain[..], &dangerous].concat();
    element.withheld.contains(&"name")
        || element.value_status == ValueStatus::Withheld && !element.kind.is_field()
        || choices::texts_of(element).any(has_number)
            && !(monitored && super::calculator_key(tree, element))
        || !dangerous.is_empty() && !risk::only_leaves(choices::name_of(element), &around)
        || choices::labels_of(element)
            .any(|label| risk::is_vague(label) || is_risky(tree, element, label))
}

/// The field that a text of a batch is for.
pub fn field_for_batch(wanted: Named) -> Picker {
    Picker::new(move |tree| {
        let found = find(tree, &wanted).map(|field| field.id.clone());
        found.map_err(|_| Unpicked::NotYet)
    })
}

/// What finds the element with this number on this screen again.
pub(crate) fn named(tree: &Tree, id: &str) -> Option<Named> {
    let element = tree.elements.iter().find(|e| e.id == id)?;
    Some(Named::of(tree, element))
}

/// Whether something on this screen may be chosen by its name.
pub(super) fn check(tree: &Tree) -> Result<(), Unclear> {
    if !tree.is_of_an_app() {
        return Err(Unclear::NoApp);
    }
    if !tree.complete {
        return Err(Unclear::Incomplete);
    }
    Ok(())
}

/// The element, only when there is no doubt which one it is.
pub fn find<'a>(tree: &'a Tree, wanted: &Named) -> Result<&'a Element, Unclear> {
    find_among(tree, wanted, |_| true)
}

/// Like [`find`], but only what `counts` has this name.
pub(super) fn find_among<'a>(
    tree: &'a Tree,
    wanted: &Named,
    counts: impl Fn(&Element) -> bool,
) -> Result<&'a Element, Unclear> {
    let element = only(tree, wanted, counts)?;
    if element.tap.is_none() || element.enabled == Some(false) {
        return Err(Unclear::NotTappable);
    }
    Ok(element)
}

/// The same, also when it cannot be tapped.
fn only<'a>(
    tree: &'a Tree,
    wanted: &Named,
    counts: impl Fn(&Element) -> bool,
) -> Result<&'a Element, Unclear> {
    let by_type = wanted.is_by_type();
    if wanted.name.trim().is_empty() && !by_type {
        return Err(Unclear::NoName);
    }
    check(tree)?;
    let fits = |e: &&Element| wanted.fits(e) && counts(e);
    let mut found = tree.elements.iter().filter(fits);
    let Some(first) = found.next() else {
        return Err(if by_type {
            Unclear::NoField
        } else {
            Unclear::NotFound
        });
    };
    if let Some(number) = wanted.number {
        if number == 1 {
            return Ok(first);
        }
        let mut total = 1;
        for e in found {
            total += 1;
            if total == number {
                return Ok(e);
            }
        }
        return Err(Unclear::NoSuchNumber(total));
    }
    let Some(second) = found.next() else {
        return Ok(first);
    };
    if by_type {
        return Err(Unclear::SeveralFields);
    }
    let choices = [first, second]
        .into_iter()
        .chain(found)
        .zip(1..)
        .map(|(e, number)| Choice {
            number,
            kind: e.kind.into(),
            at: e.tap.map(|p| (p.x, p.y)),
        });
    Err(Unclear::Ambiguous(choices.collect()))
}

/// What an element says, only as far as anybody may see it.
#[derive(Debug, Clone, PartialEq)]
pub struct Says {
    pub kind: Kind,
    pub value: Option<String>,
    pub on: Option<bool>,
    pub enabled: Option<bool>,
}

/// What this one says now. It need not be something to tap. `None` when its value is
/// withheld, because then nobody hears whether it changes either.
pub fn says(tree: &Tree, wanted: &Named) -> Result<Option<Says>, Unclear> {
    let element = only(tree, wanted, |_| true)?;
    let is_withheld = element.kind == tree::Kind::PasswordField
        || element.value_status == tree::ValueStatus::Withheld;
    Ok((!is_withheld).then(|| Says {
        kind: element.kind.into(),
        value: element.value.clone(),
        on: element.on,
        enabled: element.enabled,
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::control::{
        Control, Limits,
        tree::{RawElement, RawTree, Read},
    };

    fn element(name: &str, traits: u64, y: f64) -> RawElement {
        RawElement {
            name: Some(name.into()),
            frame: Some([20.0, y, 350.0, 40.0]),
            traits: Some(traits),
            ..RawElement::default()
        }
    }

    /// Read like from an iPhone.
    async fn tree(elements: Vec<RawElement>, has_gaps: bool) -> Tree {
        let phone = crate::fake::Fake::default();
        phone.shows(RawTree {
            size: Some((390.0, 844.0)),
            app_name: Some("Notes".into()),
            elements,
            has_gaps,
            has_ids: true,
            has_ended: true,
            ..RawTree::default()
        });
        let control = Control::start(phone, Limits::default());
        control.read_tree(Read::default()).await.unwrap()
    }

    #[tokio::test]
    async fn element_selection_and_suggestions_agree_on_confirmation() {
        for (name, value) in [
            ("결제 금액 49,000원", "49,000원"),
            ("Total", "$49.99"),
            ("결제 금액", ""),
        ] {
            let about = RawElement {
                value: Some(value.into()).filter(|v: &String| !v.is_empty()),
                ..element(name, 0, 100.)
            };
            let tree = tree(vec![about, element("다음", BUTTON, 300.)], false).await;
            let next = find(&tree, &named("다음")).unwrap();
            let (plain, dangers) = choices::dangers(&tree);
            assert!(
                choices::care(&tree, &plain, &dangers)(next).is_some(),
                "{name}"
            );
            assert!(is_risky(&tree, next, "다음"), "{name}");
        }
    }

    fn named(name: &str) -> Named {
        Named {
            name: name.into(),
            kind: None,
            number: None,
            screen: None,
        }
    }

    const BUTTON: u64 = 1;
    const TEXT: u64 = 1 << 6;
    const DISABLED: u64 = 1 << 8;

    #[tokio::test]
    async fn perf_t1_written_and_literal_ordinals() {
        let screen = tree(
            vec![
                element("Pay\u{200b}", BUTTON, 100.),
                element(r"Pay\u200b", TEXT, 150.),
                element(r"Pay\u200b", BUTTON, 200.),
                element(r"Pay\u200b", BUTTON, 250.),
                element("", 1 << 18, 300.),
                element("Field", 1 << 18, 350.),
            ],
            false,
        )
        .await;
        let all: Vec<_> = screen.elements.iter().collect();
        let names = Named::for_choices(&screen, &all);
        for (e, mut name) in all.iter().zip(names) {
            let actual = name.number.take();
            let matches: Vec<_> = all.iter().filter(|other| name.fits(other)).collect();
            let expected = matches
                .iter()
                .position(|other| other.id == e.id)
                .filter(|_| matches.len() > 1)
                .map(|i| i + 1);
            assert_eq!(actual, expected);
        }
    }

    #[tokio::test]
    async fn a_name_can_be_copied_from_the_text_of_the_screen() {
        let names = ["Pay\u{200b}", "Say \"hi\"", "Pay"];
        let elements = names.iter().zip([100.0, 200.0, 300.0]);
        let elements = elements.map(|(name, y)| element(name, BUTTON, y)).collect();
        let screen = tree(elements, false).await;
        for (name, id) in [
            (names[0], "e1"),
            (r"Pay\u200b", "e1"),
            (names[1], "e2"),
            (r#"Say \"hi\""#, "e2"),
            // It looks the same, but is another one.
            ("Pay", "e3"),
        ] {
            assert_eq!(find(&screen, &named(name)).unwrap().id, id, "{name}");
        }
    }

    #[tokio::test]
    async fn a_hint_cannot_resolve_ambiguity_or_skip_a_disabled_button() {
        let screen = tree(
            vec![
                element("Fruit", BUTTON, 100.0),
                element("Fruit", TEXT, 200.0),
                element("Plum", BUTTON | DISABLED, 300.0),
                element("Pear", BUTTON, 400.0),
            ],
            false,
        )
        .await;
        for (name, index) in [
            ("Fruit", 0),
            ("Plum", 2),
            ("Pear", 1),
            ("Pear", 3),
            ("Pear", 99),
        ] {
            let wanted = named(name);
            let expected = find(&screen, &wanted).map(|e| e.id.clone());
            let (_, pick, why) = with_hint(Wanted::Named(wanted));
            assert_eq!(
                pick.choose(&screen, Some(index))
                    .map_err(|_| why.take().unwrap()),
                expected
            );
        }
        let mut numbered = named("Fruit");
        numbered.number = Some(1);
        assert!(with_hint(Wanted::Named(numbered)).0.is_none());
        assert!(with_hint(Wanted::Named(named(r"Pay\u200b"))).0.is_none());
    }

    #[tokio::test]
    async fn only_the_one_that_is_certainly_meant_is_found() {
        let screen = tree(
            vec![
                element("7", BUTTON, 100.0),
                element("17", BUTTON, 200.0),
                element("Save", TEXT, 300.0),
                element("Save", BUTTON, 400.0),
                element("Save", BUTTON, 500.0),
                element("Send", BUTTON | DISABLED, 600.0),
                element("Below", BUTTON, 2000.0),
            ],
            false,
        )
        .await;
        let id = |wanted: &Named| find(&screen, wanted).map(|e| e.id.clone());
        assert_eq!(id(&named("7")).unwrap(), "e1");
        for name in ["save", "Sav", "Save ", "8"] {
            assert_eq!(id(&named(name)), Err(Unclear::NotFound), "{name}");
        }
        for name in ["Send", "Below"] {
            assert_eq!(id(&named(name)), Err(Unclear::NotTappable), "{name}");
        }
        assert_eq!(id(&named(" ")), Err(Unclear::NoName));
        // Waiting only asks whether it is there.
        let shown = |name: &str| shown(&screen, &named(name)).map(|e| e.id.clone());
        assert_eq!(shown("Save").unwrap(), "e3");
        assert_eq!(shown("Send").unwrap(), "e6");
        for name in ["Below", "save"] {
            assert_eq!(shown(name), Err(Unclear::NotFound), "{name}");
        }
        assert_eq!(shown(" "), Err(Unclear::NoName));

        let several = id(&named("Save")).unwrap_err();
        assert!(
            several
                .to_string()
                .contains("1: text at 195,320; 2: button at 195,420;")
        );
        let second = Named {
            number: Some(2),
            ..named("Save")
        };
        assert_eq!(id(&second).unwrap(), "e4");
        let text = Named {
            kind: Some(Kind::Text),
            ..named("Save")
        };
        assert_eq!(id(&text).unwrap(), "e3");
        // The numbers count only what fits.
        let button = Named {
            kind: Some(Kind::Button),
            number: Some(2),
            ..named("Save")
        };
        assert_eq!(id(&button).unwrap(), "e5");
        for number in [0, 4] {
            let none = Named {
                number: Some(number),
                ..named("Save")
            };
            assert_eq!(id(&none), Err(Unclear::NoSuchNumber(3)));
        }
    }

    #[tokio::test]
    async fn a_field_without_a_name_is_found_by_its_type_when_it_is_the_only_one() {
        const SEARCH: u64 = 1 << 10;
        const FIELD: u64 = 1 << 18;
        let search = |name: &str, value: &str| RawElement {
            value: Some(value.into()),
            ..element(name, SEARCH, 100.0)
        };
        let others = [
            element("New", BUTTON, 300.0),
            element("Title", FIELD, 400.0),
        ];
        let screen = |mut fields: Vec<RawElement>| {
            fields.extend(others.clone());
            tree(fields, false)
        };
        let by_type = |kind| Named::by_type(kind).unwrap();
        let one = screen(vec![search("", "검색")]).await;
        assert_eq!(find(&one, &by_type(Kind::SearchField)).unwrap().id, "e1");
        assert_eq!(find(&one, &by_type(Kind::TextField)).unwrap().id, "e3");
        // What is in it is no name.
        assert_eq!(find(&one, &named("검색")).err(), Some(Unclear::NotFound));
        assert_eq!(find(&one, &named("")).err(), Some(Unclear::NoName));
        let numbered = Named {
            number: Some(1),
            ..by_type(Kind::SearchField)
        };
        assert_eq!(find(&one, &numbered).err(), Some(Unclear::NoName));
        for kind in [Kind::Button, Kind::PasswordField, Kind::Key] {
            assert_eq!(Named::by_type(kind), None);
        }

        let two = screen(vec![search("", "검색"), search("Contacts", "")]).await;
        let search = by_type(Kind::SearchField);
        assert_eq!(find(&two, &search).err(), Some(Unclear::SeveralFields));
        let none = screen(vec![]).await;
        assert_eq!(find(&none, &search).err(), Some(Unclear::NoField));
    }

    #[tokio::test]
    async fn nothing_is_certain_when_a_part_did_not_arrive() {
        let screen = tree(vec![element("7", BUTTON, 100.0)], true).await;
        assert_eq!(find(&screen, &named("7")).err(), Some(Unclear::Incomplete));
    }

    #[test]
    fn the_kinds_have_the_names_of_the_format() {
        for (ours, theirs) in [
            (Kind::PasswordField, tree::Kind::PasswordField),
            (Kind::Key, tree::Kind::Key),
        ] {
            assert_eq!(json!(ours), json!(theirs));
            assert_eq!(ours, theirs.into());
        }
    }
}
