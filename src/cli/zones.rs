//! Parts of a screen with a name, such as the list in the middle of an app. The owner or an
//! agent names them by the cells of a grid, and each belongs to one app on one iPhone.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    alias::check_name,
    answer::Way,
    saved::{self, Address},
};
use crate::{
    control::{Expect, Front, Reason},
    elements::Bounds,
    phone::{Error, Point, Result},
};

const FILE: &str = "zones.json";
const VERSION: u32 = 1;
/// This close to the edges, iOS may take the finger for itself, for example to go home.
/// It is wide enough for the smallest iPhone.
const EDGE: f64 = 0.08;
/// As far as `ohand swipe up` goes.
const LONGEST: f64 = 0.35;
/// Shorter ones could be taken for a tap.
const SHORTEST: f64 = 0.05;
/// Between the ends of the way and those of the zone, as a part of its height.
const INSIDE: f64 = 0.1;

/// From one corner to the other, as fractions of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    /// No finger may touch it.
    #[serde(default)]
    pub is_off_limits: bool,
}

/// A zone and the app that it belongs to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    pub app: String,
    pub area: Area,
}

impl Area {
    fn is_sound(&self) -> bool {
        let is_inside = |from: f64, to: f64| 0.0 <= from && from < to && to <= 1.0;
        is_inside(self.left, self.right) && is_inside(self.top, self.bottom)
    }

    /// Whether a finger on this way is in it at any time, also between two points.
    fn is_touched(&self, way: &[Point]) -> bool {
        let is_in = |at: &Point| {
            (self.left..=self.right).contains(&at.x()) && (self.top..=self.bottom).contains(&at.y())
        };
        way.iter().any(is_in) || way.windows(2).any(|ends| self.is_crossed(ends[0], ends[1]))
    }

    /// Cuts off what is left of it, right of it, above it and below it. If something of the
    /// line is left, that is inside.
    fn is_crossed(&self, from: Point, to: Point) -> bool {
        let (mut enters, mut leaves) = (0.0_f64, 1.0_f64);
        for (from, to, least, most) in [
            (from.x(), to.x(), self.left, self.right),
            (from.y(), to.y(), self.top, self.bottom),
        ] {
            let way = to - from;
            if way == 0.0 {
                if !(least..=most).contains(&from) {
                    return false;
                }
                continue;
            }
            let (one, other) = ((least - from) / way, (most - from) / way);
            enters = enters.max(one.min(other));
            leaves = leaves.min(one.max(other));
        }
        enters <= leaves
    }

    /// Where a finger goes that stays in it and away from the edges of the screen. `None`
    /// when there is not enough room.
    pub fn swipe(&self, way: Way) -> Option<((f64, f64), (f64, f64))> {
        let within = |at: f64| at.clamp(EDGE, 1.0 - EDGE);
        let (left, right) = (within(self.left), within(self.right));
        let (top, bottom) = (within(self.top), within(self.bottom));
        if left >= right {
            return None;
        }
        let length = ((bottom - top) * (1.0 - 2.0 * INSIDE)).min(LONGEST);
        if length < SHORTEST {
            return None;
        }
        let (x, y) = ((left + right) / 2.0, (top + bottom) / 2.0);
        let (upper, lower) = ((x, y - length / 2.0), (x, y + length / 2.0));
        Some(match way {
            Way::Up => (lower, upper),
            Way::Down => (upper, lower),
        })
    }
}

/// By app, and then by name.
type OfPhone = BTreeMap<String, BTreeMap<String, Area>>;

#[derive(Serialize, Deserialize)]
pub struct Zones {
    version: u32,
    /// By the address of the iPhone, which stays when it is paired again.
    phones: BTreeMap<String, OfPhone>,
}

impl Zones {
    /// Nobody else can change them in between.
    pub fn change<T>(dir: &Path, change: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let _lock = saved::lock(dir, FILE)?;
        saved::sweep(&dir.join(FILE));
        let mut zones = Self::load(dir)?;
        let changed = change(&mut zones)?;
        saved::replace(&dir.join(FILE), &zones)?;
        Ok(changed)
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let file = dir.join(FILE);
        let damaged = |why: String| {
            Error::Invalid(format!(
                "the file with your zones cannot be used: {why}. Delete {} to begin without zones",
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
        // It can be changed by hand.
        let mut areas = saved
            .phones
            .values()
            .flat_map(|apps| apps.values())
            .flatten();
        if areas.any(|(_, area)| !area.is_sound()) {
            return Err(damaged("a zone in it is not on the screen".into()));
        }
        Ok(saved)
    }

    /// Whether one of these may not be touched, so that only the owner removes it.
    pub fn is_off_limits(&self, address: &Address, name: &str, app: Option<&str>) -> bool {
        let is_meant = |id: &str, known: &str| known == name && app.is_none_or(|app| app == id);
        let mut zones = self.list(address);
        zones.any(|(id, known, area)| is_meant(id, known) && area.is_off_limits)
    }

    /// Replaces the one that this app had under this name.
    pub fn add(&mut self, address: &Address, name: &str, zone: Zone) -> Result<()> {
        check_name(name)?;
        let apps = self.phones.entry(address.host.to_string()).or_default();
        let zones = apps.entry(zone.app).or_default();
        if zones.get(name).is_some_and(|area| area.is_off_limits) {
            return Err(Error::Invalid(
                "this name belongs to a part that nothing may touch. Choose another name, or \
                 let the owner remove it first with `ohand zone remove`"
                    .into(),
            ));
        }
        zones.insert(name.into(), zone.area);
        Ok(())
    }

    /// Of this app, or of all. What nothing may touch stays, unless the owner has agreed.
    pub fn remove(
        &mut self,
        address: &Address,
        name: &str,
        app: Option<&str>,
        has_agreed: bool,
    ) -> Result<()> {
        if !has_agreed && self.is_off_limits(address, name, app) {
            return Err(only_the_owner());
        }
        let mut found = false;
        if let Some(apps) = self.phones.get_mut(&address.host.to_string()) {
            for (_, zones) in apps
                .iter_mut()
                .filter(|(id, _)| app.is_none_or(|app| app == *id))
            {
                found |= zones.remove(name).is_some();
            }
            apps.retain(|_, zones| !zones.is_empty());
        }
        if found { Ok(()) } else { Err(unknown(name)) }
    }

    /// The app, the name and where it is.
    pub fn list(&self, address: &Address) -> impl Iterator<Item = (&str, &str, &Area)> {
        let apps = self.phones.get(&address.host.to_string());
        let apps = apps.into_iter().flatten();
        apps.flat_map(|(app, zones)| {
            let zones = zones.iter();
            zones.map(|(name, area)| (app.as_str(), name.as_str(), area))
        })
    }

    fn excluded<'a>(
        &'a self,
        address: &'a Address,
        front: Option<&'a Expect>,
    ) -> impl Iterator<Item = &'a Area> {
        let is_there = move |id: &str| match front {
            Some(Expect::App(app)) => id.eq_ignore_ascii_case(app),
            Some(Expect::Home) => false,
            None => true,
        };
        self.list(address)
            .filter(move |(id, _, area)| area.is_off_limits && is_there(id))
            .map(|(_, _, area)| area)
    }

    /// The same, for a tap that has to be in one of them.
    pub fn bounds(&self, address: &Address, name: &str) -> Result<Vec<Bounds>> {
        let zones = self.named(address, name)?.into_iter();
        let bounds = zones.map(|Zone { app, area }| Bounds {
            app,
            from: (area.left, area.top),
            to: (area.right, area.bottom),
        });
        Ok(bounds.collect())
    }

    /// In every app that has one of this name.
    pub fn named(&self, address: &Address, name: &str) -> Result<Vec<Zone>> {
        let named = self.list(address).filter(|(_, known, _)| *known == name);
        let zones: Vec<_> = named
            .map(|(app, _, area)| Zone {
                app: app.into(),
                area: *area,
            })
            .collect();
        if zones.is_empty() {
            return Err(unknown(name));
        }
        Ok(zones)
    }
}

/// What is off limits on the iPhone at `before` and not at `now`, by name and app. It may be
/// the same iPhone with a new address, and zones stay with the address.
pub fn left_behind(dir: &Path, before: &Address, now: &Address) -> Vec<String> {
    // While they cannot be read, nothing is touched anyway.
    let Ok(zones) = Zones::load(dir) else {
        return Vec::new();
    };
    let of = |address| zones.list(address).filter(|(.., area)| area.is_off_limits);
    let is_there = |app: &str, name: &str| of(now).any(|(a, n, _)| (a, n) == (app, name));
    of(before)
        .filter(|(app, name, _)| !is_there(app, name))
        .map(|(app, name, _)| format!("{name} in {app}"))
        .collect()
}

fn for_input(dir: &Path) -> std::result::Result<Zones, Reason> {
    // Agents of the server hear this too, so it does not say where the file is.
    Zones::load(dir).map_err(|_| {
        Reason::Refused(
            "the owner's zones cannot be read, so nothing is touched. `ohand zone list` says why"
                .into(),
        )
    })
}

/// Read the owner's zones once for the whole list. Every down checks them again.
pub(crate) fn for_choices(
    phone: Option<(&Path, &Address)>,
    front: Option<&Front>,
) -> std::result::Result<impl Fn(Point) -> bool + use<>, Reason> {
    let front = match front {
        Some(Front::App(id)) => Some(Expect::App(id.clone())),
        Some(Front::Home) => Some(Expect::Home),
        _ => None,
    };
    let areas = match phone {
        Some((dir, address)) => for_input(dir)?
            .excluded(address, front.as_ref())
            .copied()
            .collect(),
        None => Vec::new(),
    };
    Ok(move |point| !areas.iter().any(|area| area.is_touched(&[point])))
}

/// For [`crate::control::Control::avoiding`]. Reads the zones again every time, so that a new
/// one counts at once. Nothing is touched while they cannot be read.
pub fn off_limits(
    dir: PathBuf,
    address: &Address,
) -> impl Fn(Option<&Expect>, &[Point]) -> std::result::Result<(), Reason> + Send + Sync + 'static {
    let address = address.clone();
    move |front, way| {
        let zones = for_input(&dir)?;
        match zones
            .excluded(&address, front)
            .any(|area| area.is_touched(way))
        {
            true => Err(Reason::OffLimits),
            false => Ok(()),
        }
    }
}

pub fn only_the_owner() -> Error {
    Error::Invalid(
        "only the owner removes a part that nothing may touch, at a terminal, because this asks a \
         question"
            .into(),
    )
}

fn unknown(name: &str) -> Error {
    Error::Invalid(format!(
        "there is no zone `{}` on this iPhone; `ohand zone list` shows all",
        name.escape_debug()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(left: f64, top: f64, right: f64, bottom: f64) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
            is_off_limits: false,
        }
    }

    #[test]
    fn a_way_through_an_area_touches_it() {
        let area = area(0.4, 0.4, 0.6, 0.5);
        let way = |points: &[(f64, f64)]| -> Vec<Point> {
            let points = points.iter();
            points.map(|(x, y)| Point::new(*x, *y).unwrap()).collect()
        };
        for touching in [
            &[(0.5, 0.45)][..],
            &[(0.4, 0.4)],
            &[(0.5, 0.9), (0.5, 0.1)],
            &[(0.1, 0.45), (0.9, 0.45)],
            &[(0.3, 0.35), (0.5, 0.55)],
            &[(0.5, 0.9), (0.5, 0.5)],
        ] {
            assert!(area.is_touched(&way(touching)), "{touching:?}");
        }
        for beside in [
            &[(0.5, 0.51)][..],
            &[(0.39, 0.1), (0.39, 0.9)],
            &[(0.5, 0.9), (0.5, 0.6)],
            &[(0.3, 0.5), (0.45, 0.7)],
        ] {
            assert!(!area.is_touched(&way(beside)), "{beside:?}");
        }
    }

    #[test]
    fn a_swipe_stays_in_its_zone_and_away_from_the_edges() {
        let zones = [
            area(0.0, 0.0, 1.0, 1.0),
            area(0.0, 0.0, 0.2, 0.3),
            area(0.7, 0.8, 1.0, 1.0),
            area(0.3, 0.4, 0.6, 0.55),
        ];
        for zone in zones {
            for way in [Way::Up, Way::Down] {
                let (from, to) = zone.swipe(way).unwrap();
                for (x, y) in [from, to] {
                    assert!(zone.left < x && x < zone.right, "{zone:?}");
                    assert!(zone.top < y && y < zone.bottom, "{zone:?}");
                    assert!((EDGE..=1.0 - EDGE).contains(&x), "{zone:?}");
                    assert!((EDGE..=1.0 - EDGE).contains(&y), "{zone:?}");
                }
                assert_eq!(from.1 > to.1, way == Way::Up);
                assert!((from.1 - to.1).abs() <= LONGEST + 1e-9);
            }
        }
        for small in [
            area(0.3, 0.4, 0.6, 0.44),
            area(0.0, 0.0, 0.05, 1.0),
            area(0.0, 0.95, 1.0, 1.0),
        ] {
            assert_eq!(small.swipe(Way::Up), None, "{small:?}");
        }
    }

    #[test]
    fn a_name_can_be_in_several_apps() {
        let address = |host: &str| Address {
            host: host.parse().unwrap(),
            port: 1,
            pairing_file: "/x".into(),
            proxy: None,
        };
        let (mine, other) = (address("127.0.0.1"), address("127.0.0.2"));
        let mut zones = Zones {
            version: VERSION,
            phones: BTreeMap::new(),
        };
        let half = area(0.0, 0.0, 1.0, 0.5);
        for app in ["a.b", "a.c"] {
            let zone = Zone {
                app: app.into(),
                area: half,
            };
            zones.add(&mine, "feed", zone.clone()).unwrap();
            assert!(zones.add(&mine, "a b", zone).is_err());
        }
        assert_eq!(zones.named(&mine, "feed").unwrap().len(), 2);
        assert!(zones.named(&other, "feed").is_err());
        zones.remove(&mine, "feed", Some("a.b"), false).unwrap();
        assert!(zones.remove(&mine, "feed", Some("a.b"), false).is_err());
        assert_eq!(zones.named(&mine, "feed").unwrap()[0].app, "a.c");
        zones.remove(&mine, "feed", None, false).unwrap();
        assert_eq!(zones.list(&mine).count(), 0);
        // Only when the owner has agreed.
        let area = Area {
            is_off_limits: true,
            ..half
        };
        let app = "a.b".into();
        zones.add(&mine, "buy", Zone { app, area }).unwrap();
        assert!(zones.remove(&mine, "buy", None, false).is_err());
        assert_eq!(zones.list(&mine).count(), 1);
        zones.remove(&mine, "buy", None, true).unwrap();
        assert_eq!(zones.list(&mine).count(), 0);
    }
}
