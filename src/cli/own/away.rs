//! Keeps the list of the owner's presets short. One that nobody used for 90 days is put
//! away: it leaves the list, and agents do not see it. Its file stays where it is, so this
//! is only a look at the time and nothing has to be moved, also not back.

use std::path::Path;

use super::{Own, Person, about_with_uses, by_owner, invalid, list, saved_at};
use crate::{
    cli::{
        revealed,
        room::{self, Listed, Room},
        uses,
    },
    phone::Result,
};

/// Without the ones that were put away.
const ROOM: Room = Room {
    what: "preset",
    most_for_app: 10,
    most: 40,
};

/// For how many seconds nobody used or changed it. `None` if nobody knows.
fn unused(dir: &Path, name: &str, own: &Own) -> Option<u64> {
    uses::unused(dir, name, &own.lines, saved_at(dir, name))
}

pub fn is_away(dir: &Path, name: &str, own: &Own) -> bool {
    room::is_away(unused(dir, name, own))
}

/// The list without what was put away, or only that. A damaged one stays in the list.
fn split(dir: &Path, away: bool) -> Vec<(String, String)> {
    let is_wanted =
        |name: &str| Own::load(dir, name).is_ok_and(|own| is_away(dir, name, &own)) == away;
    let all = list(dir).into_iter();
    all.filter(|(name, _)| is_wanted(name)).collect()
}

/// Name and what it is for.
pub fn in_use(dir: &Path) -> Vec<(String, String)> {
    split(dir, false)
}

/// The same with how they went.
pub fn list_with_uses(dir: &Path) -> Vec<(String, String)> {
    let all = split(dir, false).into_iter();
    all.map(|one| about_with_uses(dir, one)).collect()
}

/// What was put away.
pub fn list_away(dir: &Path) -> Vec<(String, String)> {
    let all = split(dir, true).into_iter();
    all.map(|one| about_with_uses(dir, one)).collect()
}

/// Says that there is more than the list shows.
pub fn hint(dir: &Path) -> Option<String> {
    room::hint("preset", split(dir, true).len())
}

/// Puts it back into the list. `true` if agents see it again too.
pub fn restore(dir: &Path, name: &str) -> Result<bool> {
    let own = Own::load(dir, name)?;
    if !is_away(dir, name, &own) {
        return invalid(format!("{name} was not put away"));
    }
    check_room(dir, name, &own)?;
    // Written again, it counts from now.
    own.save(dir, name)?;
    Ok(revealed::is_revealed(dir, name, &own))
}

/// Whether one more fits in the list. Nothing is removed for it, because the owner decides.
pub(in crate::cli) fn check_room(dir: &Path, name: &str, new: &Own) -> Result<()> {
    let old = Own::load(dir, name).ok();
    let old = old.filter(|old| !is_away(dir, name, old));
    if old.is_some_and(|old| old.app == new.app) {
        return Ok(());
    }
    let others = in_use(dir).into_iter().map(|(name, _)| name);
    let others = others.filter(|other| other != name).map(|name| {
        let own = Own::load(dir, &name).ok();
        Listed {
            unused: own.as_ref().and_then(|own| unused(dir, &name, own)),
            app: own.map(|own| own.app),
            name,
        }
    });
    ROOM.check(dir, &new.app, others.collect())
}

/// For the owner, before the first question of a new preset.
pub(super) fn owner_with_room<'a>(
    dir: &Path,
    name: &str,
    new: &Own,
    person: Option<&'a Person>,
) -> Result<&'a Person> {
    let person = by_owner(person)?;
    check_room(dir, name, new)?;
    Ok(person)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{Duration, SystemTime},
    };

    use super::*;
    use crate::{
        cli::{
            history,
            own::{exists, file, show},
        },
        serve::state::temporary,
    };

    const DAY: u64 = 24 * 60 * 60;
    const APP: &str = "com.example.notes";

    fn made(app: &str) -> Own {
        Own::read(app, "tap --type button --name New").unwrap()
    }

    /// Saved so many days ago.
    fn saved(dir: &Path, name: &str, app: &str, days: u64) {
        made(app).save(dir, name).unwrap();
        let at = SystemTime::now() - Duration::from_secs(days * DAY + 60);
        let file = fs::File::options().write(true).open(file(dir, name));
        file.unwrap().set_modified(at).unwrap();
    }

    fn names(list: Vec<(String, String)>) -> Vec<String> {
        list.into_iter().map(|(name, _)| name).collect()
    }

    #[test]
    fn what_nobody_used_for_90_days_is_put_away_and_can_come_back() {
        let store = temporary();
        let dir = store.dir();
        saved(dir, "old", APP, 90);
        saved(dir, "used", APP, 300);
        saved(dir, "newer", APP, 89);
        uses::note(
            dir,
            "used",
            &made(APP).lines,
            uses::Went::Tried,
            None,
            || true,
        )
        .unwrap();
        let before = fs::read(file(dir, "old")).unwrap();
        assert_eq!(names(in_use(dir)), ["newer", "used"]);
        assert_eq!(names(list_away(dir)), ["old"]);
        assert!(hint(dir).unwrap().contains("1 preset was"));
        assert!(
            show(dir, "old")
                .unwrap()
                .contains("ohand preset restore old")
        );
        assert!(!show(dir, "newer").unwrap().contains("put away"));
        assert!(restore(dir, "newer").is_err());

        // Only the time changes.
        assert!(!restore(dir, "old").unwrap());
        assert_eq!(names(in_use(dir)), ["newer", "old", "used"]);
        assert_eq!(fs::read(file(dir, "old")).unwrap(), before);
        assert!(hint(dir).is_none());
    }

    #[test]
    fn nothing_is_put_away_because_the_history_is_gone() {
        let store = temporary();
        let dir = store.dir();
        saved(dir, "daily", APP, 300);
        assert_eq!(names(list_away(dir)), ["daily"]);
        uses::note(
            dir,
            "daily",
            &made(APP).lines,
            uses::Went::Worked,
            None,
            || true,
        )
        .unwrap();
        assert!(list_away(dir).is_empty());
        history::clear(dir).unwrap();
        assert!(list_away(dir).is_empty());
        history::switch(dir, false).unwrap();
        assert!(list_away(dir).is_empty());
        history::switch(dir, true).unwrap();
        assert!(list_away(dir).is_empty());
    }

    #[test]
    fn a_full_list_names_the_least_used_and_removes_nothing() {
        let store = temporary();
        let dir = store.dir();
        for i in 0..ROOM.most_for_app as u64 {
            saved(dir, &format!("p{i}"), APP, 10 + i);
        }
        saved(dir, "gone", APP, 200);
        let why = |name: &str, app| {
            check_room(dir, name, &made(app))
                .err()
                .map(|e| e.to_string())
        };
        let full = why("one-more", APP).unwrap();
        assert!(full.contains("10 presets for com.example.notes"), "{full}");
        assert!(
            full.contains("p9 (19 days), p8 (18 days), p7 (17 days). "),
            "{full}"
        );
        // It comes back only when there is room.
        assert!(restore(dir, "gone").is_err());
        assert!(why("gone", APP).is_some());
        // One that is there can be changed, and another app has its own number.
        assert_eq!(why("p3", APP), None);
        assert_eq!(why("one-more", "com.example.other"), None);
        saved(dir, "x", "com.example.other", 0);
        assert!(why("x", APP).is_some());

        for i in in_use(dir).len()..ROOM.most {
            saved(dir, &format!("q{i}"), &format!("com.example.app{i}"), 1);
        }
        let full = why("one-more", "com.example.last").unwrap();
        assert!(full.contains("40 presets already"), "{full}");
        assert_eq!(in_use(dir).len(), ROOM.most);
        assert!(exists(dir, "gone"));
        history::switch(dir, false).unwrap();
        // With the history off, nothing is put away either.
        let full = why("one-more", "com.example.last").unwrap();
        assert!(full.contains("The history is off"), "{full}");
    }
}
