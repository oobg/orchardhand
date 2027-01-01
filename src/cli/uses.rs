//! How the presets of the owner went, so that they see which ones stopped fitting and which
//! ones nobody uses. One that goes on not fitting is not trusted until it works again. No
//! preset does more or asks less because of what is here.
//!
//! It is a file of its own for each preset, and the preset stays as the owner saved it. It
//! holds counts, times, the number of a step and a mark for the version of the app, and
//! nothing of the screen or the values.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    history,
    saved::{self, ago},
};
use crate::phone::{Error, Result};

const FOLDER: &str = "preset-uses";
/// Empty. Its time says since when the uses are known.
const SINCE: &str = "preset-uses-since";
/// In seconds.
const UNUSED: u64 = 30 * 24 * 60 * 60;
/// So often in a row is no accident any more. Chosen, not measured.
const TOO_OFTEN: u64 = 3;
/// In seconds. The iPhone is not asked for the version of an app after every run.
const KNOWN_FOR: u64 = 24 * 60 * 60;

/// How a run ended that says something about the preset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Went {
    Worked,
    /// It ended for another reason, so it only counts as used.
    Tried,
    /// Its app was in front, and this step was not on the screen. The first one is 1.
    Differed(usize),
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Uses {
    /// Which steps this is about. When the owner saves others, it begins again.
    steps: String,
    worked: u64,
    /// In seconds since 1970.
    last: u64,
    /// Since it last worked.
    #[serde(skip_serializing_if = "Option::is_none")]
    differed: Option<Differed>,
    // Files from before these fields have none of them.
    /// In all.
    #[serde(default)]
    failed: u64,
    /// Of the app, when a run worked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<Known>,
    /// The app had another version when it did not fit. Until it works again.
    #[serde(default)]
    updated: bool,
    /// That other version. It counts from when a run works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    newer: Option<Known>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Known {
    /// `None` when the iPhone did not name one. It is only compared, so it is not kept.
    hash: Option<String>,
    /// In seconds since 1970.
    asked: u64,
}

/// The version of an app, as the iPhone answered. `None` when it named none.
pub struct Version(pub Option<String>);

impl Version {
    fn hash(&self) -> Option<String> {
        self.0
            .as_ref()
            .map(|version| hash(std::slice::from_ref(version)))
    }
}

/// Why a preset is not trusted until it works again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doubt {
    /// It did not fit so many times in a row.
    Often(u64),
    /// It did not fit, and the app has another version than when it worked.
    Updated,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Differed {
    step: usize,
    times: u64,
}

fn file(dir: &Path, name: &str) -> PathBuf {
    dir.join(FOLDER).join(format!("{name}.json"))
}

fn now() -> u64 {
    let now = OffsetDateTime::now_utc().unix_timestamp();
    now.try_into().unwrap_or_default()
}

pub(super) fn hash(steps: &[String]) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(steps.join("\n")))
}

fn load(dir: &Path, name: &str, steps: &[String]) -> Option<Uses> {
    let uses: Uses = serde_json::from_slice(&fs::read(file(dir, name)).ok()?).ok()?;
    (uses.steps == hash(steps)).then_some(uses)
}

impl Uses {
    fn doubt(&self) -> Option<Doubt> {
        let times = self.differed.as_ref()?.times;
        match times {
            TOO_OFTEN.. => Some(Doubt::Often(times)),
            _ => self.updated.then_some(Doubt::Updated),
        }
    }

    /// Whether the app is another one than the first time. Without its version, as it was
    /// known before.
    fn is_other(&self, version: Option<&Version>) -> bool {
        let first = self.version.as_ref().and_then(|known| known.hash.as_ref());
        match (first, version.and_then(Version::hash)) {
            (Some(first), Some(now)) => *first != now,
            _ => self.updated,
        }
    }

    /// Whether it helps to know the version of the app after this.
    fn needs_version(&self, went: Went, now: u64) -> bool {
        match (went, &self.version) {
            (Went::Tried, _) | (Went::Differed(_), None) => false,
            (Went::Differed(_), Some(known)) => known.hash.is_some() && self.doubt().is_none(),
            (Went::Worked, None) => true,
            // A clock that was set back does not stop it.
            (Went::Worked, Some(known)) => {
                !(known.asked..known.asked.saturating_add(KNOWN_FOR)).contains(&now)
            }
        }
    }
}

/// Why it is not trusted, if so. Without a history nobody knows.
pub fn doubt(dir: &Path, name: &str, steps: &[String]) -> Option<Doubt> {
    load(dir, name, steps)?.doubt()
}

/// Whether to ask the iPhone for the version of the app before [`note`].
pub fn needs_version(dir: &Path, name: &str, steps: &[String], went: Went) -> bool {
    let uses = load(dir, name, steps).unwrap_or_default();
    history::is_on(dir) && uses.needs_version(went, now())
}

/// Also held while saving or removing a preset, and before the times lock when
/// recording or forgetting a preset's time. Never held while asking the iPhone or owner.
pub(super) fn lock(dir: &Path) -> Result<fs::File> {
    saved::lock(dir, FOLDER)
}

/// Not when the owner turned the history off, because this is one too. `version` is `None`
/// when nobody knows it. `is_saved`: whether the preset still has these steps. If not, nothing
/// is written, because the record is about the ones of now.
pub fn note(
    dir: &Path,
    name: &str,
    steps: &[String],
    went: Went,
    version: Option<&Version>,
    is_saved: impl FnOnce() -> bool,
) -> Result<()> {
    let _lock = lock(dir)?;
    match is_saved() {
        true => note_at(dir, name, steps, went, version, now()),
        false => Ok(()),
    }
}

fn note_at(
    dir: &Path,
    name: &str,
    steps: &[String],
    went: Went,
    version: Option<&Version>,
    now: u64,
) -> Result<()> {
    if !history::is_on(dir) {
        return Ok(());
    }
    let mut uses = load(dir, name, steps).unwrap_or_else(|| Uses {
        steps: hash(steps),
        ..Uses::default()
    });
    uses.last = now;
    match went {
        Went::Worked => {
            uses.worked += 1;
            uses.differed = None;
            uses.updated = false;
            if let Some(newer) = uses.newer.take() {
                uses.version = Some(newer);
            }
            // Without an answer it is not asked again and again either.
            let before = |uses: &Uses| uses.version.as_ref().and_then(|known| known.hash.clone());
            if version.is_some() || uses.needs_version(went, now) {
                uses.version = Some(Known {
                    hash: version.map_or_else(|| before(&uses), Version::hash),
                    asked: now,
                });
            }
        }
        Went::Tried => {}
        Went::Differed(step) => {
            uses.failed += 1;
            let before = uses.version.as_ref().and_then(|known| known.hash.as_ref());
            let other = version.and_then(Version::hash);
            if let (Some(before), Some(other)) = (before, other) {
                uses.updated = *before != other;
                uses.newer = uses.updated.then_some(Known {
                    hash: Some(other),
                    asked: now,
                });
            }
            let times = uses.differed.map_or(0, |differed| differed.times);
            uses.differed = Some(Differed {
                step,
                times: times + 1,
            });
        }
    }
    saved::replace_record(&file(dir, name), &uses)
}

/// An agent got a note about an app. A note has nothing that can fail, so the version of the
/// app at its first use stays, and another one is why it is not trusted until the owner says
/// so with [`trust`].
pub fn note_told(
    dir: &Path,
    name: &str,
    text: &str,
    version: Option<&Version>,
    since: history::Since,
) -> Result<()> {
    let _lock = saved::lock(dir, FOLDER)?;
    if history::since(dir) != Some(since) {
        return Ok(());
    }
    let steps = [text.to_owned()];
    let mut uses = load(dir, name, &steps).unwrap_or_else(|| Uses {
        steps: hash(&steps),
        ..Uses::default()
    });
    uses.last = now();
    uses.worked += 1;
    uses.updated = uses.is_other(version);
    let first = uses.version.as_ref().and_then(|known| known.hash.as_ref());
    if let (None, Some(hash)) = (first, version.and_then(Version::hash)) {
        uses.version = Some(Known {
            hash: Some(hash),
            asked: uses.last,
        });
    }
    saved::replace_record(&file(dir, name), &uses)
}

/// Remembers that the app of a note was updated, and counts nothing. The owner has to see at
/// once what an agent heard.
pub fn note_updated(
    dir: &Path,
    name: &str,
    text: &str,
    version: Option<&Version>,
    since: history::Since,
) -> Result<()> {
    let _lock = saved::lock(dir, FOLDER)?;
    let Some(mut uses) = load(dir, name, &[text.to_owned()]) else {
        return Ok(());
    };
    if uses.updated || !uses.is_other(version) || history::since(dir) != Some(since) {
        return Ok(());
    }
    uses.updated = true;
    saved::replace_record(&file(dir, name), &uses)
}

/// Whether the app has another version than at the first use of the note, as far as that is
/// known. `version`: the one of now.
pub fn is_updated(dir: &Path, name: &str, text: &str, version: Option<&Version>) -> bool {
    load(dir, name, &[text.to_owned()]).is_some_and(|uses| uses.is_other(version))
}

/// The owner says that the note is right. The next version that is known counts as the first.
pub fn trust(dir: &Path, name: &str, text: &str) -> Result<()> {
    let _lock = saved::lock(dir, FOLDER)?;
    let Some(uses) = load(dir, name, &[text.to_owned()]) else {
        return Ok(());
    };
    let uses = Uses {
        version: None,
        updated: false,
        ..uses
    };
    saved::replace_record(&file(dir, name), &uses)
}

/// For when the preset is removed.
pub fn forget(dir: &Path, name: &str) {
    let _ = fs::remove_file(file(dir, name));
}

/// From now on nobody knows about earlier uses.
pub fn begin(dir: &Path) -> Result<()> {
    // A new mark each time, because the time of a file does not always change with it.
    let mark = Uuid::new_v4().to_string();
    saved::write_private(&dir.join(SINCE), mark.as_bytes()).map_err(|e| {
        Error::Invalid(format!(
            "cannot remember since when the uses of presets are known: {e}"
        ))
    })
}

/// The mark of the last [`begin`], only to compare it. `None` without one. Earlier versions
/// wrote none.
pub fn mark(dir: &Path) -> Option<Uuid> {
    let mark = fs::read_to_string(dir.join(SINCE)).ok()?;
    mark.parse().ok()
}

/// With the history.
pub fn clear(dir: &Path) -> Result<()> {
    let _lock = saved::lock(dir, FOLDER)?;
    begin(dir)?;
    match fs::remove_dir_all(dir.join(FOLDER)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(Error::Invalid(format!(
            "cannot delete how the presets went: {e}"
        ))),
        _ => Ok(()),
    }
}

/// What the owner sees of it.
#[derive(Debug, Default, PartialEq)]
pub struct Seen {
    /// Such as "worked 5 times, last used 3 days ago". Empty without any.
    pub counts: String,
    /// What to look at, without a sign before it.
    pub marks: Vec<String>,
    /// The step that did not fit.
    pub step: Option<usize>,
}

/// In seconds since 1970.
pub(super) fn changed_at(file: &Path) -> Option<u64> {
    let changed = fs::metadata(file).and_then(|file| file.modified()).ok()?;
    Some(changed.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// Not before the uses are known, because it may have been used until then.
fn counts_from(dir: &Path, saved: Option<u64>) -> Option<u64> {
    saved.max(changed_at(&dir.join(SINCE)))
}

/// `saved`: when the preset was, in seconds since 1970.
pub fn seen(dir: &Path, name: &str, steps: &[String], saved: Option<u64>) -> Seen {
    let from = counts_from(dir, saved);
    seen_at(load(dir, name, steps), history::is_on(dir), from, now())
}

/// For how many seconds nobody used or saved it. `None` if nobody knows.
pub fn unused(dir: &Path, name: &str, steps: &[String], saved: Option<u64>) -> Option<u64> {
    let from = counts_from(dir, saved);
    unused_at(
        load(dir, name, steps).as_ref(),
        history::is_on(dir),
        from,
        now(),
    )
}

fn unused_at(uses: Option<&Uses>, is_on: bool, from: Option<u64>, now: u64) -> Option<u64> {
    let last = uses.map(|uses| uses.last).max(from).filter(|_| is_on)?;
    Some(now.saturating_sub(last))
}

fn seen_at(uses: Option<Uses>, is_on: bool, from: Option<u64>, now: u64) -> Seen {
    let mut seen = Seen::default();
    let times = |count: u64| match count {
        1 => "once".to_owned(),
        count => format!("{count} times"),
    };
    if let Some(uses) = &uses {
        let last = ago(Duration::from_secs(now.saturating_sub(uses.last)));
        let worked = match uses.worked {
            0 => "never worked yet".to_owned(),
            worked => format!("worked {}", times(worked)),
        };
        let failed = match uses.failed {
            0 => String::new(),
            failed => format!(", did not fit {}", times(failed)),
        };
        seen.counts = format!("{worked}{failed}, last used {last}");
        if let Some(Differed { step, times }) = &uses.differed {
            seen.step = Some(*step);
            let mut mark = match times {
                1 => format!("step {step} did not fit the last time"),
                _ => format!("did not fit the last {times} times, now at step {step}"),
            };
            mark += match uses.doubt() {
                Some(Doubt::Often(_)) => ", so it is not trusted until it works again",
                Some(Doubt::Updated) => {
                    ", and the app was updated, so it is not trusted until it works again"
                }
                None => "",
            };
            seen.marks.push(mark);
        }
    }
    // Without the history, nobody knows.
    if let Some(unused) = unused_at(uses.as_ref(), is_on, from, now)
        && unused >= UNUSED
    {
        seen.marks
            .push(format!("not used for {} days", unused / (24 * 60 * 60)));
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::state::temporary;

    const DAY: u64 = 24 * 60 * 60;

    #[test]
    fn a_preset_is_marked_until_it_works_again() {
        let store = temporary();
        let dir = store.dir();
        let steps = ["tap --type button --name New".to_owned()];
        let went = |went, at| note_at(dir, "x", &steps, went, None, at).unwrap();
        let seen = |at| seen_at(load(dir, "x", &steps), true, Some(0), at);
        assert_eq!(seen(DAY), Seen::default());
        went(Went::Worked, DAY);
        went(Went::Worked, DAY);
        assert_eq!(seen(4 * DAY).counts, "worked 2 times, last used 3 days ago");
        assert!(seen(4 * DAY).marks.is_empty());
        went(Went::Differed(3), DAY);
        assert_eq!(seen(DAY).marks, ["step 3 did not fit the last time"]);
        went(Went::Differed(2), DAY);
        assert_eq!(seen(DAY).step, Some(2));
        assert_eq!(
            seen(DAY).marks,
            ["did not fit the last 2 times, now at step 2"]
        );
        assert_eq!(
            seen(DAY).counts,
            "worked 2 times, did not fit 2 times, last used less than a minute ago"
        );
        assert_eq!(doubt(dir, "x", &steps), None);
        // Something else that ended it says nothing about it.
        went(Went::Tried, DAY);
        assert_eq!(doubt(dir, "x", &steps), None);
        went(Went::Differed(2), DAY);
        assert_eq!(doubt(dir, "x", &steps), Some(Doubt::Often(3)));
        assert_eq!(
            seen(DAY).marks,
            [
                "did not fit the last 3 times, now at step 2, so it is not trusted until it works again"
            ]
        );
        went(Went::Worked, DAY);
        assert_eq!(doubt(dir, "x", &steps), None);
        assert!(seen(DAY).marks.is_empty());
        assert_eq!(seen(DAY).step, None);
        // Other steps under the same name begin again.
        assert_eq!(load(dir, "x", &["see".to_owned()]), None);
        forget(dir, "x");
        assert_eq!(load(dir, "x", &steps), None);
    }

    #[test]
    fn an_update_of_the_app_counts_only_together_with_a_step_that_does_not_fit() {
        let store = temporary();
        let dir = store.dir();
        let version = |name: &str| Some(Version(Some(name.into())));
        let none = Some(Version(None));
        for (worked, differed, is_doubted) in [
            (version("1"), version("2"), true),
            (version("1"), version("1"), false),
            // What nobody knows is no other version.
            (version("1"), None, false),
            (version("1"), none, false),
            (Some(Version(None)), version("2"), false),
            (None, version("2"), false),
        ] {
            let note = |went, version| note_at(dir, "x", &[], went, version, DAY).unwrap();
            note(Went::Worked, worked.as_ref());
            note(Went::Differed(1), differed.as_ref());
            let wanted = is_doubted.then_some(Doubt::Updated);
            assert_eq!(doubt(dir, "x", &[]), wanted);
            // It worked with the new one, so it is trusted again.
            note(Went::Worked, differed.as_ref());
            assert_eq!(doubt(dir, "x", &[]), None);
            forget(dir, "x");
        }
        // The version from when it did not fit counts, without another question.
        let note = |went, version: Option<Version>| {
            note_at(dir, "x", &[], went, version.as_ref(), DAY).unwrap();
        };
        note(Went::Worked, version("1"));
        note(Went::Differed(1), version("2"));
        note(Went::Worked, None);
        note(Went::Differed(1), version("2"));
        assert_eq!(doubt(dir, "x", &[]), None);
        note(Went::Worked, None);
        note(Went::Differed(1), version("3"));
        assert_eq!(doubt(dir, "x", &[]), Some(Doubt::Updated));
        forget(dir, "x");
        note_at(dir, "x", &[], Went::Worked, version("1.2").as_ref(), DAY).unwrap();
        let kept = fs::read_to_string(file(dir, "x")).unwrap();
        assert!(!kept.contains("1.2"), "{kept}");
    }

    #[test]
    fn the_iphone_is_only_asked_for_the_version_when_that_helps() {
        let mut uses = Uses::default();
        assert!(uses.needs_version(Went::Worked, DAY));
        assert!(!uses.needs_version(Went::Differed(1), DAY));
        uses.version = Some(Known {
            hash: Some("a".into()),
            asked: DAY,
        });
        assert!(!uses.needs_version(Went::Worked, DAY + 1));
        assert!(uses.needs_version(Went::Worked, 2 * DAY));
        assert!(uses.needs_version(Went::Worked, 0));
        assert!(uses.needs_version(Went::Differed(1), DAY + 1));
        assert!(!uses.needs_version(Went::Tried, 2 * DAY));
    }

    /// Otherwise everything would count as unused after an update of `ohand`.
    #[test]
    fn what_an_older_version_noted_still_counts() {
        let store = temporary();
        let dir = store.dir();
        fs::create_dir(dir.join(FOLDER)).unwrap();
        let old = format!(
            r#"{{"steps":"{}","worked":4,"last":{DAY},"differed":{{"step":2,"times":1}}}}"#,
            hash(&[])
        );
        fs::write(file(dir, "x"), old).unwrap();
        let uses = load(dir, "x", &[]).unwrap();
        assert_eq!((uses.worked, uses.last, uses.doubt()), (4, DAY, None));
    }

    #[test]
    fn what_nobody_used_for_a_month_is_marked() {
        let uses = |last| {
            Some(Uses {
                worked: 1,
                last,
                ..Uses::default()
            })
        };
        let marks = |uses, is_on, saved, now| seen_at(uses, is_on, saved, now).marks;
        assert!(marks(uses(DAY), true, None, 30 * DAY).is_empty());
        assert_eq!(
            marks(uses(DAY), true, None, 31 * DAY),
            ["not used for 30 days"]
        );
        assert_eq!(
            marks(None, true, Some(0), 45 * DAY),
            ["not used for 45 days"]
        );
        // Nobody knows, or the clock went back.
        assert!(marks(None, false, Some(0), 45 * DAY).is_empty());
        assert!(marks(None, true, None, 45 * DAY).is_empty());
        assert!(marks(uses(9 * DAY), true, None, DAY).is_empty());
    }

    #[test]
    fn without_a_history_nothing_is_kept() {
        let store = temporary();
        let dir = store.dir();
        note(dir, "x", &[], Went::Worked, None, || true).unwrap();
        assert!(file(dir, "x").exists());
        history::switch(dir, false).unwrap();
        assert!(!dir.join(FOLDER).exists());
        note(dir, "x", &[], Went::Worked, None, || true).unwrap();
        assert!(!file(dir, "x").exists());
        history::switch(dir, true).unwrap();
        note(dir, "x", &[], Went::Worked, None, || true).unwrap();
        history::clear(dir).unwrap();
        assert!(!dir.join(FOLDER).exists());
    }
}
