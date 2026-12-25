//! Runs with a name, so that the same routine does not run twice.
//!
//! The commands and `ohand serve` follow this one rule through files. A run holds a
//! lock from the moment it waits for its turn until it has ended, and the system
//! lets go of the lock when its process is killed. What is written beside it is
//! only the name, the agent, the times and how it ended.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    sync::mpsc,
    task::{JoinHandle, spawn_blocking},
};
use unicode_normalization::UnicodeNormalization;

use super::{
    alias::{check_name, plain},
    answer::{Ending, Why},
    reason::Code,
    saved,
};
use crate::{
    phone::{Error, Result},
    plain,
};

const FILE: &str = "runs.json";
/// How many runs are remembered for each name, and how many names for the person and
/// for each agent.
const KEPT: usize = 5;
const NAMES: usize = 50;
/// Agents come and go. In seconds.
const AGENTS_KEPT: u64 = 30 * 24 * 60 * 60;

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
    /// The agent whose run it is. `None` for a command.
    pub by: Option<String>,
    pub state: State,
    pub began: u64,
    pub ended: Option<u64>,
    /// The time of `--once-per` for which it must not be forgotten.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    once_per: Option<u64>,
}

/// An agent of `ohand serve`. Its names are its own, so that it can neither keep the
/// person's routine from running nor push it out of the list.
#[derive(Debug, Clone, Copy)]
pub struct Agent<'a> {
    pub connection: &'a str,
    pub app: &'a str,
}

/// By the name in small letters, after the connection of an agent. The newest run is
/// the last one.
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
fn key_of(by: Option<Agent>, name: &str) -> String {
    let name = plain(&name.nfc().collect::<String>());
    match by {
        // No name has this sign.
        Some(agent) => format!("{}/{name}", agent.connection),
        None => name,
    }
}

/// Whose name it is.
fn owner_of(key: &str) -> Option<&str> {
    key.rsplit_once('/').map(|(connection, _)| connection)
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

/// The last run that may have done something.
fn last_done(runs: &[Entry]) -> Option<&Entry> {
    runs.iter().rev().find(|run| run.state != State::NotSent)
}

/// The longest `--once-per` of this name whose time has not passed.
fn guarded_for(runs: &[Entry], now: u64) -> Option<u64> {
    let done = last_done(runs)?;
    let age = now.saturating_sub(done.ended.unwrap_or(done.began));
    let times = runs.iter().filter_map(|run| run.once_per);
    times.filter(|time| age < *time).max()
}

/// Makes room for one more name of this owner. What did nothing is forgotten first,
/// and never a run that still keeps another one away. `false` when there is no room.
fn make_room(all: &mut All, owner: Option<&str>, now: u64) -> bool {
    let is_open = |runs: &[Entry]| runs.iter().any(|run| run.state.is_open());
    let last = |runs: &[Entry]| runs.last().map_or(0, |run| run.began);
    all.retain(|key, runs| {
        owner_of(key).is_none() || is_open(runs) || now.saturating_sub(last(runs)) < AGENTS_KEPT
    });
    while all.keys().filter(|key| owner_of(key) == owner).count() >= NAMES {
        let own = all.iter().filter(|(key, _)| owner_of(key) == owner);
        let free = own.filter(|(_, runs)| !is_open(runs) && guarded_for(runs, now).is_none());
        let first = free.min_by_key(|(_, runs)| (last_done(runs).is_some(), last(runs)));
        let Some(key) = first.map(|(key, _)| key.clone()) else {
            return false;
        };
        all.remove(&key);
    }
    true
}

/// Only within a name. What was not sent did nothing, so it is forgotten first.
fn forget_old(runs: &mut Vec<Entry>) {
    while runs.len() > KEPT {
        let empty = runs.iter().position(|run| run.state == State::NotSent);
        runs.remove(empty.unwrap_or(0));
    }
}

/// Why a run must not begin within `time` of the last one.
fn too_soon(runs: &[Entry], name: &str, time: u64, now: u64) -> Option<Why> {
    let did = last_done(runs)?;
    let ended = did.ended.unwrap_or(did.began);
    let word = did.state.as_str();
    if ended > now {
        let message = format!(
            "the last run with the name {name} ended later than it is now by the clock of this \
             computer, so the clock seems to have changed. It ended with: {word}. Without \
             --once-per it runs, and then the times fit again"
        );
        return Some(Why::new(Code::ClockChanged, message));
    }
    let age = now - ended;
    if age >= time {
        return None;
    }
    let when = saved::ago(Duration::from_secs(age));
    let message = format!("the last run with the name {name} ended {when}: {word}");
    let code = match did.state {
        State::Sent => Code::AlreadyDone,
        _ => Code::RunUnclear,
    };
    Some(Why::new(code, message))
}

impl Run {
    /// Takes the name, or says why the run must not begin. With `once_per`, a run in
    /// that time counts, also one of which nobody knows how it ended.
    pub fn start(
        dir: &Path,
        by: Option<Agent>,
        name: &str,
        once_per: Option<Duration>,
    ) -> Result<std::result::Result<Self, Why>> {
        check_name(name)?;
        let key = key_of(by, name);
        let once_per = once_per.map(|time| time.as_secs());
        change(dir, |all| {
            let now = now();
            if let Some(runs) = all.get_mut(&key) {
                if let Some(open) = runs.iter().find(|run| run.state.is_open()) {
                    let word = open.state.as_str();
                    let message = format!("a run with the name {name} is {word} already");
                    return Ok(Err(Why::new(Code::AlreadyRunning, message)));
                }
                if let Some(why) = once_per.and_then(|time| too_soon(runs, name, time, now)) {
                    // Now it has to be remembered for this time.
                    let last = runs.last_mut().expect("one of them is too young");
                    last.once_per = last.once_per.max(once_per);
                    return Ok(Err(why));
                }
            } else if !make_room(all, owner_of(&key), now) {
                let message = format!(
                    "there are {NAMES} names already, and each one is in use or was used within \
                     its time of --once-per"
                );
                return Ok(Err(Why::new(Code::TooManyNames, message)));
            }
            let lock = try_lock(&lock_file(dir, &key)).map_err(failed)?;
            let lock = lock.ok_or_else(|| failed("its file is in use"))?;
            let runs = all.entry(key.clone()).or_default();
            runs.push(Entry {
                name: name.into(),
                by: by.map(|agent| agent.app.into()),
                state: State::Queued,
                began: now,
                ended: None,
                once_per: once_per.max(guarded_for(runs, now)),
            });
            forget_old(runs);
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

/// A run whose list is changed on another thread, because another process can hold the
/// list for seconds. Dropping `news` ends the run like dropping it.
pub struct Kept {
    pub news: mpsc::UnboundedSender<State>,
    /// Ends when the last news is written.
    pub written: JoinHandle<()>,
}

impl Kept {
    /// Needs a runtime.
    pub fn new(mut run: Run) -> Self {
        let (news, mut told) = mpsc::unbounded_channel();
        let written = spawn_blocking(move || {
            while let Some(state) = told.blocking_recv() {
                run.is_now(state);
            }
        });
        Self { news, written }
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
        let by = match &self.by {
            Some(app) => format!("by the agent {app}"),
            None => "by you".into(),
        };
        [&self.name, self.state.as_str(), &when, &by].join(plain::gap())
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
            let started = Run::start(&self.0, None, name, once_per).unwrap();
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
    fn a_name_keeps_what_was_done() {
        let folder = Folder::new();
        folder.start("n", None).unwrap().finish(State::Sent);
        for _ in 0..KEPT + 2 {
            folder.start("n", None).unwrap().finish(State::NotSent);
        }
        assert_eq!(folder.states().len(), KEPT);
        assert_eq!(folder.start("n", Some(60)).unwrap_err(), "already_done");
    }

    const AGENT: Agent = Agent {
        connection: "one",
        app: "Agent",
    };

    #[test]
    fn an_agent_has_names_of_its_own() {
        let folder = Folder::new();
        folder.start("morning", None).unwrap().finish(State::Sent);
        let start = |agent, name: &str| Run::start(&folder.0, Some(agent), name, None).unwrap();
        for i in 0..NAMES + 5 {
            drop(start(AGENT, &format!("n{i}")).unwrap());
        }
        let held = start(AGENT, "morning").unwrap();
        assert_eq!(start(AGENT, "Morning").unwrap_err().code, "already_running");
        let other = Agent {
            connection: "two",
            ..AGENT
        };
        drop(start(other, "morning").unwrap());
        assert_eq!(
            folder.start("morning", Some(60)).unwrap_err(),
            "already_done"
        );
        folder.start("morning", None).unwrap().finish(State::Sent);
        held.finish(State::Sent);
        let all = list(&folder.0).unwrap();
        let agents = all.iter().filter(|run| run.by.as_deref() == Some("Agent"));
        assert_eq!(agents.count(), NAMES + 1);
        assert_eq!(all.iter().filter(|run| run.by.is_none()).count(), 2);
        let lines: Vec<_> = all.iter().map(Entry::line).collect();
        let ends = |end| {
            lines
                .iter()
                .any(|l| l.starts_with("morning") && l.ends_with(end))
        };
        assert!(ends("by you") && ends("by the agent Agent"), "{lines:?}");

        // Agents that are gone do not fill the list for good.
        folder.age(AGENTS_KEPT);
        drop(folder.start("evening", None).unwrap());
        assert!(list(&folder.0).unwrap().iter().all(|run| run.by.is_none()));
    }

    #[test]
    fn a_name_makes_room_only_when_its_time_has_passed() {
        let folder = Folder::new();
        let names = || {
            let all = list(&folder.0).unwrap();
            all.into_iter().map(|run| run.name).collect::<Vec<_>>()
        };
        let sent = |name: &str, once_per| {
            let run = folder.start(name, once_per);
            run.unwrap().finish(State::Sent);
        };
        sent("old", None);
        folder.age(100);
        for i in 0..NAMES - 2 {
            sent(&format!("n{i}"), Some(1000));
        }
        folder.age(100);
        // It did nothing, so it goes before the older one.
        drop(folder.start("nothing", Some(1000)).unwrap());
        sent("a", Some(1000));
        assert!(names().contains(&"old".into()) && !names().contains(&"nothing".into()));
        sent("b", Some(1000));
        assert!(!names().contains(&"old".into()));
        assert_eq!(folder.start("c", None).unwrap_err(), "too_many_names");
        assert_eq!(names().len(), NAMES);
        // A known name still works, and keeps its time.
        assert_eq!(folder.start("n0", Some(1000)).unwrap_err(), "already_done");
        sent("n0", None);
        assert_eq!(folder.start("c", None).unwrap_err(), "too_many_names");
        // Asked for longer meanwhile.
        assert_eq!(folder.start("n1", Some(5000)).unwrap_err(), "already_done");
        folder.age(1000);
        for i in 0..NAMES {
            sent(&format!("m{i}"), None);
        }
        assert_eq!(folder.start("n1", Some(5000)).unwrap_err(), "already_done");
    }

    #[test]
    fn a_clock_that_was_set_back_is_named_and_can_be_healed() {
        let folder = Folder::new();
        folder.start("morning", None).unwrap().finish(State::Sent);
        change(&folder.0, |all| {
            let runs = all.values_mut().flatten();
            runs.for_each(|run| run.ended = run.ended.map(|ended| ended + 1000));
            Ok(())
        })
        .unwrap();
        let again = Run::start(&folder.0, None, "morning", Some(Duration::from_secs(60)));
        let why = again.unwrap().unwrap_err();
        assert_eq!(why.code, "clock_changed");
        assert!(why.message.contains("clock seems to have changed"));
        folder.start("morning", None).unwrap().finish(State::Sent);
        assert_eq!(
            folder.start("morning", Some(60)).unwrap_err(),
            "already_done"
        );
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
