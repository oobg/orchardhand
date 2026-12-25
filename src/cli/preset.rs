//! Presets: a few presses in one app under a name, with blanks to fill.
//!
//! These press saved positions. Those that the owner makes are in [`super::own`] and use
//! the names of buttons. The positions are measured once on an iPhone, and used only while every place still
//! looks the way it did then. That tells large digits apart, but not small words
//! such as Save and Delete. So there are only built-in presets.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    alias::{check_name, plain},
    answer::{Move, Press},
    links,
    picture::{self, Look},
    saved::{self, Address},
};
use crate::{
    control::Limits,
    phone::{Error, Point, Result},
};

const VERSION: u32 = 1;
const BUILT_IN: [(&str, &str); 1] = [("calc", include_str!("presets/calc.json"))];

/// What a saved position depends on and nobody can ask the iPhone for yet.
pub const UNCHECKED: [&str; 3] = ["text size", "iOS version", "app version"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    version: u32,
    pub about: String,
    /// A bundle ID.
    pub app: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<Blank>,
    /// `press PLACE`, `press-each {VALUE}` for a place per character, and
    /// `wait SECONDS`.
    pub steps: Vec<String>,
    /// Where to look for each place when measuring, as fractions of the screen.
    pub places: BTreeMap<String, (f64, f64)>,
    /// Places whose look changes. The others have to stand for them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blank {
    pub name: String,
    /// The characters it may have.
    pub letters: String,
}

enum Step {
    Press(String),
    PressEach(usize),
    Wait(f64),
}

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(why.into()))
}

impl Preset {
    fn read(text: &str) -> Result<Self> {
        let preset: Self = serde_json::from_str(text)
            .map_err(|e| Error::Invalid(format!("this is not a preset: {e}")))?;
        preset.check()?;
        Ok(preset)
    }

    fn check(&self) -> Result<()> {
        if self.version != VERSION {
            return invalid("this preset is for another version of ohand");
        }
        if !self.app.contains('.') || self.app.contains(char::is_whitespace) {
            return invalid("give the app as a bundle ID from `ohand apps`");
        }
        for (x, y) in self.places.values() {
            Point::new(*x, *y)?;
        }
        if let Some(name) = self.changing.iter().find(|n| !self.places.contains_key(*n)) {
            return invalid(format!("there is no place {name}"));
        }
        if self.places.len() <= self.changing.len() {
            return invalid("at least one place has to look the same every time");
        }
        for blank in &self.values {
            check_name(&blank.name)?;
        }
        let steps = self.parsed()?;
        if !steps.iter().any(|step| !matches!(step, Step::Wait(_))) {
            return invalid("a preset has to press something");
        }
        for step in &steps {
            let missing = match step {
                Step::Press(place) => (!self.places.contains_key(place)).then(|| place.clone()),
                Step::PressEach(value) => {
                    let mut letters = self.values[*value].letters.chars().map(String::from);
                    letters.find(|letter| !self.places.contains_key(letter))
                }
                Step::Wait(_) => None,
            };
            if let Some(place) = missing {
                return invalid(format!("there is no place {place}"));
            }
        }
        Ok(())
    }

    fn parsed(&self) -> Result<Vec<Step>> {
        let parse = |line: &String| {
            let step = match line.split_once(' ') {
                Some(("press", place)) => Some(Step::Press(place.into())),
                Some(("press-each", value)) => {
                    let name = value.strip_prefix('{').and_then(|v| v.strip_suffix('}'));
                    let at = self.values.iter().position(|v| Some(&*v.name) == name);
                    at.map(Step::PressEach)
                }
                Some(("wait", seconds)) => seconds
                    .parse()
                    .ok()
                    .filter(|s| (0.0..=60.0).contains(s))
                    .map(Step::Wait),
                _ => None,
            };
            step.ok_or_else(|| Error::Invalid(format!("this step is not known: {line}")))
        };
        self.steps.iter().map(parse).collect()
    }

    /// The presses for these values. Errors leave the values out, because they
    /// may be private.
    pub fn moves(&self, values: &[String], measured: &Measured) -> Result<Vec<Move>> {
        if values.len() != self.values.len() {
            let names: Vec<_> = self.values.iter().map(|v| v.name.as_str()).collect();
            return invalid(match names.is_empty() {
                true => "this preset takes no values".into(),
                false => format!("this preset needs: {}", names.join(", ")),
            });
        }
        for (blank, value) in self.values.iter().zip(values) {
            if value.is_empty() || !value.chars().all(|c| blank.letters.contains(c)) {
                return invalid(format!("{} can only have {}", blank.name, blank.letters));
            }
        }
        let press = |place: &str| -> Result<Move> {
            let at = measured.places.get(place).ok_or_else(|| not_measured(""))?;
            Ok(Move::Tap {
                x: at.x,
                y: at.y,
                press: Press::Once,
            })
        };
        let mut moves = Vec::new();
        for step in self.parsed()? {
            match step {
                Step::Press(place) => moves.push(press(&place)?),
                Step::PressEach(value) => {
                    for letter in values[value].chars() {
                        moves.push(press(&letter.to_string())?);
                    }
                }
                Step::Wait(seconds) => moves.push(Move::Wait { seconds }),
            }
        }
        let most = Limits::default().batch_steps;
        if moves.len() > most {
            return invalid(format!(
                "this makes {} steps, and at most {most} are possible",
                moves.len()
            ));
        }
        Ok(moves)
    }

    /// For people, before they run what someone else wrote.
    pub fn describe(&self) -> String {
        let mut text = format!("{}\napp: {}\n", self.about, self.app);
        for blank in &self.values {
            text += &format!("value {}: any of {}\n", blank.name, blank.letters);
        }
        text += "steps:\n";
        for step in &self.steps {
            text += &format!("  {step}\n");
        }
        text.trim_end().into()
    }
}

// --- The list ---

pub fn load(name: &str) -> Result<Preset> {
    let (_, text) = BUILT_IN
        .iter()
        .find(|(known, _)| *known == name)
        .ok_or_else(|| {
            Error::Invalid("only built-in presets have places to measure, and this is none".into())
        })?;
    Preset::read(text)
}

pub fn is_built_in(name: &str) -> bool {
    links::find(name).is_some() || {
        let name = plain(name);
        BUILT_IN.iter().any(|(known, _)| *known == name)
    }
}

/// Name and what it is for, of those that press places.
pub fn list() -> Result<Vec<(&'static str, String)>> {
    let each = BUILT_IN.iter();
    each.map(|(name, text)| Ok((*name, Preset::read(text)?.about)))
        .collect()
}

// --- Positions on one iPhone ---

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Place {
    x: f64,
    y: f64,
    look: Look,
}

/// Where the places of a preset are on one iPhone.
#[derive(Clone, Serialize, Deserialize)]
pub struct Measured {
    version: u32,
    address: Address,
    /// It was made for this one, so a changed preset is measured again.
    preset: Preset,
    /// Pixels. A turned screen has them the other way around.
    size: (u32, u32),
    places: BTreeMap<String, Place>,
    /// Tells its marked picture from others, so that nobody accepts places that
    /// another program measured after they looked.
    number: String,
    /// Someone looked at the marked picture.
    accepted: bool,
}

fn not_measured(name: &str) -> Error {
    Error::Invalid(format!(
        "nothing was pressed: the positions were not measured on this iPhone. Run `ohand preset \
         measure {name} --image marked.png`, look at the picture, then run what it says"
    ))
}

/// Four digits.
fn number() -> String {
    let random = uuid::Uuid::new_v4().as_u128() % 9000;
    (1000 + random).to_string()
}

impl Measured {
    fn file(dir: &Path, name: &str) -> PathBuf {
        dir.join("measured").join(format!("{name}.json"))
    }

    /// `moved` replaces positions of the preset. Also gives the picture with a
    /// mark on every place.
    pub fn new(
        preset: &Preset,
        address: &Address,
        png: &[u8],
        moved: &[(String, (f64, f64))],
    ) -> Result<(Self, Vec<u8>)> {
        let mut at = preset.places.clone();
        for (name, point) in moved {
            match at.get_mut(name) {
                Some(place) => *place = *point,
                None => return invalid(format!("there is no place {name}")),
            }
        }
        let points: Vec<Point> = at
            .values()
            .map(|(x, y)| Point::new(*x, *y))
            .collect::<Result<_>>()?;
        let unreadable = || Error::Invalid("the picture cannot be read".into());
        let (size, looks) = picture::looks(png, &points).ok_or_else(unreadable)?;
        if size.0 > size.1 {
            return invalid("turn the iPhone upright first");
        }
        let marked = picture::mark(png, &points).ok_or_else(unreadable)?;
        let places = at
            .into_iter()
            .zip(looks)
            .map(|((name, (x, y)), look)| (name, Place { x, y, look }));
        let measured = Self {
            version: VERSION,
            address: address.clone(),
            preset: preset.clone(),
            size,
            places: places.collect(),
            number: number(),
            accepted: false,
        };
        Ok((measured, marked))
    }

    pub fn save(&self, dir: &Path, name: &str) -> Result<()> {
        saved::replace(&Self::file(dir, name), self)
    }

    pub fn number(&self) -> &str {
        &self.number
    }

    pub fn accept(
        dir: &Path,
        name: &str,
        preset: &Preset,
        address: &Address,
        number: &str,
    ) -> Result<()> {
        let mut measured = Self::find(dir, name, preset, address)?;
        if measured.number != number {
            return invalid(
                "that is not the number of the newest picture, so nothing was accepted. Measure \
                 again and look at the new picture",
            );
        }
        measured.accepted = true;
        measured.save(dir, name)
    }

    /// Only one that fits this iPhone and this version of the preset, and that
    /// someone has looked at.
    pub fn load(dir: &Path, name: &str, preset: &Preset, address: &Address) -> Result<Self> {
        let measured = Self::find(dir, name, preset, address)?;
        if !measured.accepted {
            return Err(not_measured(name));
        }
        Ok(measured)
    }

    fn find(dir: &Path, name: &str, preset: &Preset, address: &Address) -> Result<Self> {
        let data = fs::read(Self::file(dir, name)).map_err(|_| not_measured(name))?;
        serde_json::from_slice::<Self>(&data)
            .ok()
            .filter(|m| m.version == VERSION && m.preset == *preset && m.address == *address)
            .ok_or_else(|| not_measured(name))
    }

    /// Why the positions do not fit this picture, if they do not.
    pub fn differs(&self, png: &[u8]) -> Option<String> {
        let (points, saved): (Vec<_>, Vec<_>) = self
            .places
            .iter()
            .filter(|(name, _)| !self.preset.changing.contains(name))
            .filter_map(|(name, p)| Some((Point::new(p.x, p.y).ok()?, (name, &p.look))))
            .unzip();
        let Some((size, looks)) = picture::looks(png, &points) else {
            return Some("the picture cannot be read".into());
        };
        if size != self.size {
            return Some("the screen has another size or is turned".into());
        }
        let other: Vec<_> = saved
            .iter()
            .zip(&looks)
            .filter(|((_, saved), look)| !saved.is_like(look))
            .map(|((name, _), _)| name.as_str())
            .collect();
        (!other.is_empty()).then(|| format!("these places look different: {}", other.join(" ")))
    }
}
