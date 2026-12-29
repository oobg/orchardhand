//! Places with a name, such as `@calc.7`. Each stands for one element of one app, which
//! is looked for by its type and name before every tap. Where it was only decides when
//! several have that name.

use std::{collections::BTreeMap, fs, io, path::Path, str::FromStr};

use serde::{Deserialize, Serialize};

use super::{
    alias::check_name,
    saved::{self, Address},
};
use crate::{
    elements::{OF_A_CODE, Spot, may_be_of_a_code},
    phone::{Error, Result},
};

const FILE: &str = "points.json";
const VERSION: u32 = 1;

fn invalid<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(why.into()))
}

/// The first word after `tap`.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// How far from the left. How far from the top is the next word.
    Across(f64),
    Center,
    Place(String),
    /// Beside a place, by these fractions of the screen to the right and down.
    Beside(String, (f64, f64)),
}

/// `@calc.7 + (0, 0.05)`, also without the spaces. The sign of a place can be a `+` itself.
fn beside(text: &str) -> Option<(&str, (f64, f64))> {
    let (place, by) = text.strip_suffix(')')?.rsplit_once('(')?;
    let place = place.trim_end().strip_suffix('+')?.trim_end();
    let (right, down) = by.split_once(',')?;
    let part = |text: &str| -> Option<f64> {
        let part = text.trim().parse().ok()?;
        (-1.0..=1.0).contains(&part).then_some(part)
    };
    Some((place, (part(right)?, part(down)?)))
}

impl FromStr for Target {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        match text.strip_prefix('@') {
            Some("screen.center") => Ok(Self::Center),
            Some(text) if text.ends_with(')') => {
                let Some((name, by)) = beside(text) else {
                    return invalid(
                        "write a point beside a place like \"@calc.7 + (0, 0.05)\": how far to the \
                         right and down, as fractions of the screen",
                    );
                };
                check_place(name)?;
                if name.starts_with("screen.") {
                    return invalid("beside the center, give the point itself, such as 0.5 0.6");
                }
                Ok(Self::Beside(name.into(), by))
            }
            Some(name) => {
                check_place(name)?;
                Ok(Self::Place(name.into()))
            }
            None => text.parse().map(Self::Across).map_err(|_| {
                Error::Invalid("give a number from 0 to 1, or a place such as @calc.7".into())
            }),
        }
    }
}

/// `GROUP.PLACE`. A place can also be one sign, such as the + of a calculator.
fn check_place(name: &str) -> Result<()> {
    let Some((group, place)) = name.split_once('.') else {
        return invalid("a place is written as GROUP.PLACE, such as calc.7");
    };
    check_name(group)?;
    if group == "screen" || group == "safe" {
        return invalid("of the groups screen and safe, only @screen.center is known");
    }
    let mut signs = place.chars();
    match (signs.next(), signs.next()) {
        (Some(sign), None) if sign.is_ascii_graphic() => Ok(()),
        _ => check_name(place),
    }
}

#[derive(Serialize, Deserialize)]
pub struct Points {
    version: u32,
    /// By the address of the iPhone, which stays when it is paired again.
    phones: BTreeMap<String, BTreeMap<String, Spot>>,
}

impl Points {
    /// Nobody else can change them in between.
    pub fn change(dir: &Path, change: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let _lock = saved::lock(dir, FILE)?;
        saved::sweep(&dir.join(FILE));
        let mut points = Self::load(dir)?;
        change(&mut points)?;
        saved::replace(&dir.join(FILE), &points)
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let file = dir.join(FILE);
        let damaged = |why: String| {
            Error::Invalid(format!(
                "the file with your places cannot be used: {why}. Delete {} to begin without places",
                file.display()
            ))
        };
        let saved: Self = match fs::read(&file) {
            Ok(data) => serde_json::from_slice(&data).map_err(|e| damaged(e.to_string()))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self {
                version: VERSION,
                phones: BTreeMap::new(),
            },
            Err(e) => return Err(damaged(e.to_string())),
        };
        if saved.version != VERSION {
            return Err(damaged("it is from another version of ohand".into()));
        }
        Ok(saved)
    }

    pub fn add(&mut self, address: &Address, name: &str, spot: Spot) -> Result<()> {
        check(name, &spot)?;
        let places = self.phones.entry(address.host.to_string()).or_default();
        if let Some(other) = places.get(name).filter(|other| other.app != spot.app) {
            return invalid(format!(
                "this name belongs to {} already; choose another one, or remove it first",
                other.app
            ));
        }
        match places.get_mut(name) {
            Some(saved) => saved.update(spot),
            None => {
                places.insert(name.into(), spot);
            }
        }
        Ok(())
    }

    pub fn remove(&mut self, address: &Address, name: &str) -> Result<()> {
        let places = self.phones.get_mut(&address.host.to_string());
        match places.and_then(|places| places.remove(name)) {
            Some(_) => Ok(()),
            None => Err(unknown(name)),
        }
    }

    pub fn list(&self, address: &Address) -> impl Iterator<Item = (&str, &Spot)> {
        let places = self.phones.get(&address.host.to_string());
        let places = places.into_iter().flatten();
        places.map(|(name, spot)| (name.as_str(), spot))
    }

    pub fn get(&self, address: &Address, name: &str) -> Result<Spot> {
        let mut places = self.list(address);
        let (_, spot) = places
            .find(|(known, _)| *known == name)
            .ok_or_else(|| unknown(name))?;
        // The file can be changed by hand.
        check(name, spot)?;
        Ok(spot.clone())
    }
}

fn unknown(name: &str) -> Error {
    Error::Invalid(format!(
        "there is no place @{name} on this iPhone; `ohand point list` shows all"
    ))
}

fn check(name: &str, spot: &Spot) -> Result<()> {
    check_place(name)?;
    if spot
        .names()
        .any(|name| may_be_of_a_code(Some(&spot.app), name))
    {
        return invalid(format!("nothing was saved or tapped: {OF_A_CODE}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elements::Kind;

    #[test]
    fn a_place_has_a_group_and_a_name() {
        for (text, wanted) in [
            ("@calc.7", Target::Place("calc.7".into())),
            ("@calc.+", Target::Place("calc.+".into())),
            ("@계산기.더하기", Target::Place("계산기.더하기".into())),
            ("@screen.center", Target::Center),
            (
                "@calc.7 + (0, 0.05)",
                Target::Beside("calc.7".into(), (0.0, 0.05)),
            ),
            (
                "@calc.++(-0.1,0)",
                Target::Beside("calc.+".into(), (-0.1, 0.0)),
            ),
            ("0.25", Target::Across(0.25)),
        ] {
            assert_eq!(text.parse::<Target>().unwrap(), wanted, "{text}");
        }
        for bad in [
            "",
            "x",
            "@",
            "@calc",
            "@.7",
            "@calc.",
            "@calc.7+0,1",
            "@calc.7(0,0.1)",
            "@calc.7+(0)",
            "@calc.7+(0,2)",
            "@calc.7+(0,NaN)",
            "@calc.+(0,0.1)",
            "@calc+(0,0.1)",
            "@screen.center+(0,0.1)",
            "@safe.top+(0,0.1)",
            "@../x.y",
            "@calc.a b",
            "@calc.\u{200b}",
            "@safe.top",
            "@screen.left",
        ] {
            assert!(bad.parse::<Target>().is_err(), "{bad}");
        }
    }

    #[test]
    fn a_digit_is_only_saved_in_calculator_and_a_name_belongs_to_one_app() {
        let spot = |app: &str, name: &str| -> Spot {
            // On disk before directions were recorded.
            serde_json::from_value(serde_json::json!({
                "app": app, "kind": Kind::Button, "name": name,
                "screen": [390.0,844.0], "at": [0.5,0.5]
            }))
            .unwrap()
        };
        let address = Address {
            host: "127.0.0.1".parse().unwrap(),
            port: 1,
            pairing_file: "/x".into(),
            proxy: None,
        };
        let mut points = Points {
            version: VERSION,
            phones: BTreeMap::new(),
        };
        for digit in [" 7 ", "7\u{200b}", "７", "7\u{20e3}", "7\u{fe0f}\u{20e3}"] {
            let error = points.add(&address, "pin.a", spot("a.b", digit));
            assert!(error.unwrap_err().to_string().contains("passcode"));
        }
        points
            .add(&address, "calc.7", spot("com.apple.calculator", "7"))
            .unwrap();
        points.add(&address, "notes.a", spot("a.b", "Add")).unwrap();
        points.add(&address, "notes.a", spot("a.b", "New")).unwrap();
        assert_eq!(
            points.get(&address, "notes.a").unwrap().names().next(),
            Some("New")
        );
        assert!(points.add(&address, "notes.a", spot("a.c", "Add")).is_err());
        assert_eq!(points.list(&address).count(), 2);
        // On another iPhone they are not known.
        let other = Address {
            host: "127.0.0.2".parse().unwrap(),
            ..address.clone()
        };
        assert!(points.get(&other, "calc.7").is_err());
        // Also when someone wrote it into the file.
        let phone = points.phones.get_mut("127.0.0.1").unwrap();
        phone.insert("pin.a".into(), spot("a.b", "7"));
        assert!(points.get(&address, "pin.a").is_err());
        points.remove(&address, "calc.7").unwrap();
        assert!(points.remove(&address, "calc.7").is_err());
    }
}
