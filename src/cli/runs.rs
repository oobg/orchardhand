//! Runs with a name, so that the same routine does not run twice.
//!
//! The commands and `ohand serve` follow this one rule through files. A run holds a
//! lock from the moment it waits for its turn until it has ended, and the system
//! lets go of the lock when its process is killed. What is written beside it is
//! only the name, the times and how it ended.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use super::{
    alias::{check_name, plain},
    answer::{Ending, Why},
    reason::Code,
    saved,
};
use crate::phone::{Error, Result};

const FILE: &str = "runs.json";
/// How many runs are remembered for each name, and how many names.
const KEPT: usize = 5;
const NAMES: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Waiting for its turn.
    Queued,
    Running,
    Sent,
    NotSent,
    /// It may have done something. Also when its process was killed.
    Unknown,
    /// Only some of its steps.
    Partial,
}

impl State {
    fn is_open(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Sent => "sent",
            Self::NotSent => "not_sent",
            Self::Unknown => "unknown",
            Self::Partial => "partial",
        }
    }
}

impl From<Ending> for State {
    fn from(ending: Ending) -> Self {
        match ending {
            Ending::Ok | Ending::Sent => Self::Sent,
            Ending::Failed | Ending::NotSent => Self::NotSent,
            Ending::Unknown => Self::Unknown,
            Ending::Partial => Self::Partial,
        }
    }
}

/// Times are in seconds since 1970.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub state: State,
    pub began: u64,
    pub ended: Option<u64>,
}

/// By the name in small letters, the newest one last.
type All = BTreeMap<String, Vec<Entry>>;

/// A run that has the name for itself until it ends or this is dropped.
#[derive(Debug)]
pub struct Run {
    dir: PathBuf,
    key: String,
    lock: Option<fs::File>,
    state: State,
}

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_secs()
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error::Invalid(format!("cannot keep track of the runs: {e}"))
}

/// `Morning` and `morning` are the same routine, and so is a Korean name that
/// another system writes in single letters.
fn key_of(name: &str) -> String {
    plain(&name.nfc().collect::<String>())
}

/// Not the name itself, because not every system tells the same names apart.
fn lock_file(dir: &Path, key: &str) -> PathBuf {
    let hash = Sha256::digest(key.as_bytes());
    let hash: String = hash[..8].iter().map(|byte| format!("{byte:02x}")).collect();
    dir.join(format!("run-{hash}.lock"))
}

/// `None` while the run of another process or request has it. Only for whoever holds
/// the lock of the list, because the file goes away with the run.
fn try_lock(file: &Path) -> io::Result<Option<fs::File>> {
    let mut options = fs::File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let open = options.open(file)?;
    match open.try_lock() {
        Ok(()) => Ok(Some(open)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Changes the list while nobody else can. Runs whose process is gone have ended
/// before that, and nobody knows how.
fn change<T>(dir: &Path, change: impl FnOnce(&mut All) -> Result<T>) -> Result<T> {
    let _lock = saved::lock(dir, FILE)?;
    let file = dir.join(FILE);
    saved::sweep(&file);
    let mut all: All = match fs::read(&file) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| {
            failed(format!(
                "{} is damaged: {e}. Delete it to begin again",
                file.display()
            ))
        })?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => All::new(),
        Err(e) => return Err(failed(e)),
    };
    let before = all.clone();
    for (key, runs) in &mut all {
        for run in runs.iter_mut().filter(|run| run.state.is_open()) {
            let lock = lock_file(dir, key);
            if let Some(gone) = try_lock(&lock).map_err(failed)? {
                run.state = State::Unknown;
                drop(gone);
                let _ = fs::remove_file(lock);
            }
        }
    }
    let result = change(&mut all);
    if all != before {
        saved::replace(&file, &all)?;
    }
    result
}

/// What was not sent did nothing, so it is forgotten first.
fn forget_old(all: &mut All) {
    for runs in all.values_mut() {
        while runs.len() > KEPT {
            let empty = runs.iter().position(|run| run.state == State::NotSent);
            runs.remove(empty.unwrap_or(0));
        }
    }
    while all.len() > NAMES {
        let last = |runs: &Vec<Entry>| runs.last().map_or(0, |run| run.began);
        let is_done = |runs: &Vec<Entry>| !runs.iter().any(|run| run.state.is_open());
        let done = all.iter().filter(|(_, runs)| is_done(runs));
        let Some(oldest) = done.min_by_key(|(_, runs)| last(runs)).map(|(key, _)| key) else {
            break;
        };
        let oldest = oldest.clone();
        all.remove(&oldest);
    }
}

impl Run {
    /// Takes the name, or says why the run must not begin. With `once_per`, a run in
    /// that time counts, also one of which nobody knows how it ended.
    pub fn start(
        dir: &Path,
        name: &str,
        once_per: Option<Duration>,
    ) -> Result<std::result::Result<Self, Why>> {
        check_name(name)?;
        let key = key_of(name);
        change(dir, |all| {
            let runs = all.entry(key.clone()).or_default();
            if let Some(open) = runs.iter().find(|run| run.state.is_open()) {
                let word = open.state.as_str();
                let message = format!("a run with the name {name} is {word} already");
                return Ok(Err(Why::new(Code::AlreadyRunning, message)));
            }
            let did = runs.iter().rev().find(|run| run.state != State::NotSent);
            if let (Some(within), Some(did)) = (once_per, did) {
                // A clock that was set back makes it young, never old.
                let age = now().saturating_sub(did.ended.unwrap_or(did.began));
                if age < within.as_secs() {
                    let when = saved::ago(Duration::from_secs(age));
                    let word = did.state.as_str();
                    let message = format!("the last run with the name {name} ended {when}: {word}");
                    let code = match did.state {
                        State::Sent => Code::AlreadyDone,
                        _ => Code::RunUnclear,
                    };
                    return Ok(Err(Why::new(code, message)));
                }
            }
            let lock = try_lock(&lock_file(dir, &key)).map_err(failed)?;
            let lock = lock.ok_or_else(|| failed("its file is in use"))?;
            runs.push(Entry {
                name: name.into(),
                state: State::Queued,
                began: now(),
                ended: None,
            });
            forget_old(all);
            Ok(Ok(Self {
                dir: dir.into(),
                key: key.clone(),
                lock: Some(lock),
                state: State::Queued,
            }))
        })
    }

    /// It has its turn now, so from here on it may do something.
    pub fn begins(&mut self) {
        self.is_now(State::Running);
    }

    pub fn finish(mut self, state: State) {
        self.is_now(state);
    }

    fn is_now(&mut self, state: State) {
        if self.state == state || self.lock.is_none() {
            return;
        }
        self.state = state;
        let changed = change(&self.dir, |all| {
            let runs = all.get_mut(&self.key).into_iter().flatten();
            for run in runs.filter(|run| run.state.is_open()) {
                run.state = state;
                run.ended = (!state.is_open()).then(now);
            }
            if !state.is_open() {
                self.lock = None;
                let _ = fs::remove_file(lock_file(&self.dir, &self.key));
            }
            Ok(())
        });
        if let Err(e) = changed {
            // Without the lock, the next look calls it unknown.
            eprintln!("warning: {e}");
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        match self.state {
            State::Queued => self.is_now(State::NotSent),
            State::Running => self.is_now(State::Unknown),
            _ => {}
        }
    }
}

/// All known runs, the newest first.
pub fn list(dir: &Path) -> Result<Vec<Entry>> {
    if !dir.join(FILE).exists() {
        return Ok(Vec::new());
    }
    let mut all: Vec<Entry> = change(dir, |all| Ok(all.values().flatten().cloned().collect()))?;
    all.sort_by_key(|run| (!run.state.is_open(), std::cmp::Reverse(run.began)));
    Ok(all)
}

impl Entry {
    pub fn line(&self) -> String {
        let age = |at: u64| saved::ago(Duration::from_secs(now().saturating_sub(at)));
        let when = match self.ended {
            Some(ended) => format!("ended {}", age(ended)),
            None => format!("began {}", age(self.began)),
        };
        format!("{}  {}  {when}", self.name, self.state.as_str())
    }
}

/// For `--once-per`: a number and s, m, h or d.
pub fn duration(text: &str) -> std::result::Result<Duration, String> {
    let wrong = || "give a number with s, m, h or d, for example 12h".to_owned();
    let unit = text.chars().last().ok_or_else(wrong)?;
    let seconds = match unit {
        's' => 1,
        'm' => 60,
        'h' => 60 * 60,
        'd' => 24 * 60 * 60,
        _ => return Err(wrong()),
    };
    let count: u64 = text[..text.len() - 1].parse().map_err(|_| wrong())?;
    let all = count.checked_mul(seconds).filter(|all| *all > 0);
    all.map(Duration::from_secs).ok_or_else(wrong)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            Self(std::env::temp_dir().join(format!("ohand-runs-{}", uuid::Uuid::new_v4())))
        }

        fn start(&self, name: &str, once_per: Option<u64>) -> std::result::Result<Run, String> {
            let once_per = once_per.map(Duration::from_secs);
            let started = Run::start(&self.0, name, once_per).unwrap();
            started.map_err(|why| why.code)
        }

        fn states(&self) -> Vec<State> {
            let all = list(&self.0).unwrap();
            all.into_iter().map(|run| run.state).collect()
        }

        /// As if the last run had been this long ago.
        fn age(&self, seconds: u64) {
            let older = |run: &mut Entry| {
                run.began -= seconds;
                run.ended = run.ended.map(|ended| ended - seconds);
            };
            change(&self.0, |all| {
                all.values_mut().flatten().for_each(older);
                Ok(())
            })
            .unwrap();
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_name_is_only_taken_once() {
        let folder = Folder::new();
        assert!(folder.states().is_empty());
        let mut first = folder.start("morning", None).unwrap();
        for same in ["morning", "Morning"] {
            assert_eq!(folder.start(same, None).unwrap_err(), "already_running");
        }
        let other = folder.start("evening", None).unwrap();
        first.begins();
        assert_eq!(
            folder.start("morning", None).unwrap_err(),
            "already_running"
        );
        first.finish(State::Sent);
        // Without a time, only what has not ended counts.
        folder.start("morning", None).unwrap().finish(State::Sent);
        other.finish(State::NotSent);
        let files = fs::read_dir(&folder.0).unwrap().flatten();
        let left = files.filter(|f| f.file_name().to_string_lossy().starts_with("run-"));
        assert_eq!(left.count(), 0);
    }

    #[test]
    fn once_per_counts_what_may_have_been_done() {
        let folder = Folder::new();
        for (state, code) in [
            (State::Sent, "already_done"),
            (State::Unknown, "run_unclear"),
            (State::Partial, "run_unclear"),
        ] {
            let mut run = folder.start("morning", None).unwrap();
            run.begins();
            run.finish(state);
            assert_eq!(folder.start("morning", Some(60)).unwrap_err(), code);
            // One that did nothing does not hide it.
            folder
                .start("morning", None)
                .unwrap()
                .finish(State::NotSent);
            assert_eq!(folder.start("morning", Some(60)).unwrap_err(), code);
            folder.age(61);
            folder
                .start("morning", Some(60))
                .unwrap()
                .finish(State::NotSent);
            folder.age(61);
        }
    }

    #[test]
    fn a_run_whose_process_is_gone_is_unknown() {
        let folder = Folder::new();
        let mut run = folder.start("morning", None).unwrap();
        run.begins();
        // The system lets go of the lock, and nothing else happens.
        run.lock = None;
        std::mem::forget(run);
        assert_eq!(folder.states(), [State::Unknown]);
        assert_eq!(
            folder.start("morning", Some(60)).unwrap_err(),
            "run_unclear"
        );
        // One that only waited has done nothing.
        drop(folder.start("evening", None).unwrap());
        assert!(folder.states().contains(&State::NotSent));
    }

    #[test]
    fn the_list_stays_small_and_keeps_what_was_done() {
        let folder = Folder::new();
        folder.start("n", None).unwrap().finish(State::Sent);
        for _ in 0..KEPT + 2 {
            folder.start("n", None).unwrap().finish(State::NotSent);
        }
        assert_eq!(folder.states().len(), KEPT);
        assert_eq!(folder.start("n", Some(60)).unwrap_err(), "already_done");
        let mut all = All::new();
        for i in 0..NAMES as u64 + 5 {
            let run = Entry {
                name: i.to_string(),
                state: State::Sent,
                began: i,
                ended: Some(i),
            };
            all.insert(i.to_string(), vec![run]);
        }
        forget_old(&mut all);
        assert_eq!(all.len(), NAMES);
        assert!(!all.contains_key("0") && all.contains_key("54"));
    }

    #[test]
    fn reads_a_time_with_its_unit() {
        assert_eq!(duration("12h"), Ok(Duration::from_secs(43200)));
        assert_eq!(duration("1d"), Ok(Duration::from_secs(86400)));
        for wrong in [
            "",
            "12",
            "h",
            "0h",
            "-1h",
            "1w",
            "1시",
            "99999999999999999999d",
        ] {
            assert!(duration(wrong).is_err(), "{wrong}");
        }
    }
}
