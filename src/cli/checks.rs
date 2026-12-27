//! How often steps or a login were checked, so that nobody can try out one thing after the
//! other without a trace on the iPhone.
//!
//! What is written down is only when that was.

use std::{
    collections::VecDeque,
    fs, io,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::{
    alias::Aliases,
    answer::{Answer, Checked, Problem, Unchecked, Why},
    reason::Code,
    rules::{self, Rules},
    saved,
};
use crate::phone::{Error, Result};

const FILE: &str = "checks.json";
const VERSION: u32 = 1;
pub const WITHIN: Duration = Duration::from_secs(10 * 60);
/// So many times in [`WITHIN`].
pub const STEPS: usize = 20;
pub const LOGINS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Steps,
    Login,
}

/// Seconds since 1970.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u32,
    steps: VecDeque<u64>,
    logins: VecDeque<u64>,
}

fn load(dir: &Path) -> Result<Saved> {
    let data = match fs::read(dir.join(FILE)) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Saved {
                version: VERSION,
                ..Saved::default()
            });
        }
        Err(e) => return Err(Error::Invalid(format!("cannot read {FILE}: {e}"))),
    };
    let saved = serde_json::from_slice(&data).ok();
    let saved = saved.filter(|saved: &Saved| saved.version == VERSION);
    saved.ok_or_else(|| {
        Error::Invalid(format!(
            "{FILE} is damaged or from another version, so nothing is checked. The owner can delete it"
        ))
    })
}

/// Notes one more check, or says that there were too many. Without a note there is no check.
pub fn count(dir: &Path, kind: Kind) -> std::result::Result<(), Why> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    count_at(dir, kind, now.unwrap_or_default().as_secs())
}

fn count_at(dir: &Path, kind: Kind, now: u64) -> std::result::Result<(), Why> {
    let noted = (|| {
        let _lock = saved::lock(dir, FILE)?;
        let file = dir.join(FILE);
        saved::sweep(&file);
        let mut saved = load(dir)?;
        let (times, most) = match kind {
            Kind::Steps => (&mut saved.steps, STEPS),
            Kind::Login => (&mut saved.logins, LOGINS),
        };
        // A clock that went back does not make them older.
        times.retain(|at| now < at.saturating_add(WITHIN.as_secs()));
        if times.len() >= most {
            return Ok(false);
        }
        times.push_back(now);
        saved::replace_record(&file, &saved)?;
        Ok(true)
    })();
    match noted {
        Ok(true) => Ok(()),
        Ok(false) => Err(too_many(kind)),
        Err(e) => {
            let e: Error = e;
            Err(Why::new(Code::Refused, e.to_string()))
        }
    }
}

/// Stop at the local rules. No address, guide lease or question for the owner.
pub(super) fn opening(dir: &Path, app: &str, link: Option<&str>) -> Answer {
    let mut report = Checked::default();
    match check_open(dir, app, link) {
        Ok(message) => report.not_checked.push(Unchecked {
            step: Some(1),
            line: None,
            message: message.into(),
        }),
        Err(why) => report.problems.push(Problem {
            step: 1,
            line: None,
            why,
        }),
    }
    Answer::checked(report)
}

fn check_open(dir: &Path, app: &str, link: Option<&str>) -> std::result::Result<&'static str, Why> {
    let mut rules = Rules::in_folder(dir.to_owned());
    rules.asked_at(rules.arrive()?);
    count(dir, Kind::Steps)?;
    let app = if app.contains('.') {
        app.to_owned()
    } else {
        Aliases::load(dir)
            .map_err(|e| Why::new(Code::Invalid, e.to_string()))?
            .app(app)
    };
    let result = match link {
        Some(link) => rules.check_link(&app, link).map(|_| rules::LINK_UNCHECKED),
        None => rules::check_guide(&app, rules.permit()?.may_open(&app)),
    };
    rules.permit()?;
    result
}

fn too_many(kind: Kind) -> Why {
    let why = match kind {
        Kind::Steps => "steps were checked 20 times in the last 10 minutes, so nothing was checked",
        Kind::Login => "logins were checked 5 times in the last 10 minutes, so nothing was checked",
    };
    Why::new(Code::TooManyChecks, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("ohand-checks-{}", uuid::Uuid::new_v4().simple()))
    }

    #[test]
    fn only_so_many_checks_fit_in_ten_minutes() {
        let dir = folder();
        let count = |kind, at| count_at(&dir, kind, at).map_err(|why| why.code);
        let full = Err("too_many_checks".to_owned());
        for i in 0..5 {
            assert_eq!(count(Kind::Login, 1000 + i), Ok(()));
        }
        assert_eq!(count(Kind::Login, 1100), full);
        // The clock went back.
        assert_eq!(count(Kind::Login, 10), full);
        // The other kind has its own.
        for _ in 0..STEPS {
            assert_eq!(count(Kind::Steps, 1100), Ok(()));
        }
        assert_eq!(count(Kind::Steps, 1100), full);
        // The first one was 10 minutes ago.
        assert_eq!(count(Kind::Login, 1600), Ok(()));
        assert_eq!(count(Kind::Login, 1600), full);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn without_a_note_there_is_no_check() {
        let dir = folder();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE), "{}").unwrap();
        let why = count(&dir, Kind::Steps).unwrap_err();
        assert!(why.message.contains("is damaged"), "{}", why.message);
        fs::remove_dir_all(dir).unwrap();
    }
}
