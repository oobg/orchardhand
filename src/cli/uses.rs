//! How the presets of the owner went, so that they see which ones stopped fitting and which
//! ones nobody uses. That is all it is for: no preset does more or asks less because of it.
//!
//! It is a file of its own for each preset, and the preset stays as the owner saved it. It
//! holds counts, a time and the number of a step, and nothing of the screen or the values.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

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

fn hash(steps: &[String]) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(steps.join("\n")))
}

fn load(dir: &Path, name: &str, steps: &[String]) -> Option<Uses> {
    let uses: Uses = serde_json::from_slice(&fs::read(file(dir, name)).ok()?).ok()?;
    (uses.steps == hash(steps)).then_some(uses)
}

/// Not when the owner turned the history off, because this is one too.
pub fn note(dir: &Path, name: &str, steps: &[String], went: Went) -> Result<()> {
    note_at(dir, name, steps, went, now())
}

fn note_at(dir: &Path, name: &str, steps: &[String], went: Went, now: u64) -> Result<()> {
    let _lock = saved::lock(dir, FOLDER)?;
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
        }
        Went::Tried => {}
        Went::Differed(step) => {
            let times = uses.differed.map_or(0, |differed| differed.times);
            uses.differed = Some(Differed {
                step,
                times: times + 1,
            });
        }
    }
    saved::replace_record(&file(dir, name), &uses)
}

/// For when the preset is removed.
pub fn forget(dir: &Path, name: &str) {
    let _ = fs::remove_file(file(dir, name));
}

/// From now on nobody knows about earlier uses.
pub fn begin(dir: &Path) -> Result<()> {
    saved::write_private(&dir.join(SINCE), b"").map_err(|e| {
        Error::Invalid(format!(
            "cannot remember since when the uses of presets are known: {e}"
        ))
    })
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
        seen.counts = match uses.worked {
            0 => format!("never worked yet, last used {last}"),
            worked => format!("worked {}, last used {last}", times(worked)),
        };
        if let Some(Differed { step, times }) = uses.differed {
            seen.step = Some(step);
            seen.marks.push(match times {
                1 => format!("step {step} did not fit the last time"),
                _ => format!("did not fit the last {times} times, now at step {step}"),
            });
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
        let went = |went, at| note_at(dir, "x", &steps, went, at).unwrap();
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
        went(Went::Worked, DAY);
        assert_eq!(seen(DAY).step, None);
        // Other steps under the same name begin again.
        assert_eq!(load(dir, "x", &["see".to_owned()]), None);
        forget(dir, "x");
        assert_eq!(load(dir, "x", &steps), None);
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
        note(dir, "x", &[], Went::Worked).unwrap();
        assert!(file(dir, "x").exists());
        history::switch(dir, false).unwrap();
        assert!(!dir.join(FOLDER).exists());
        note(dir, "x", &[], Went::Worked).unwrap();
        assert!(!file(dir, "x").exists());
        history::switch(dir, true).unwrap();
        note(dir, "x", &[], Went::Worked).unwrap();
        history::clear(dir).unwrap();
        assert!(!dir.join(FOLDER).exists());
    }
}
