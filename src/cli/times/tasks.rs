//! How long the presets of the owner and the runs with a name took, at first and now.
//!
//! Beside the times of the apps, and it goes away with them. For each task it holds the
//! name that it has in `ohand preset list` or `ohand runs` already, a count, and at most
//! six times. **Never** a step, a value or the app. Only a task that worked counts.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

use super::{Address, MAX_SIZE, is_on, was_forgotten};
use crate::{
    cli::{history, saved},
    phone::Result,
    plain,
};

pub(super) const FILE: &str = "task-times.json";
const VERSION: u32 = 1;
/// Of each kind, so that the runs of agents push out no preset.
const MOST: usize = 100;
/// So many of the first and of the last times. The middle one of them counts, because one
/// can be slow by accident.
const FEW: usize = 3;
/// In milliseconds. The exact time could say how much was typed.
const ROUGHLY: u64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Preset,
    Run,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    kind: Kind,
    name: String,
    /// Of the steps of a preset. With others it begins again.
    steps: Option<String>,
    count: u32,
    first_ms: Vec<u64>,
    /// None that is in `first_ms`.
    last_ms: Vec<u64>,
}

/// The one that was used last comes last.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tasks {
    v: u32,
    tasks: Vec<Task>,
}

impl Task {
    fn add(&mut self, ms: u64) {
        self.count = self.count.saturating_add(1);
        if self.first_ms.len() < FEW {
            return self.first_ms.push(ms);
        }
        if self.last_ms.len() == FEW {
            self.last_ms.remove(0);
        }
        self.last_ms.push(ms);
    }

    fn is_possible(&self) -> bool {
        let first = self.first_ms.len();
        (1..=FEW).contains(&first)
            && self.last_ms.len() <= FEW
            && (first == FEW || self.last_ms.is_empty())
            && self.count as usize >= first + self.last_ms.len()
    }

    fn seen(self) -> Seen {
        // Until there are enough, nothing is said about a change.
        let is_known = self.last_ms.len() == FEW;
        let now = match is_known {
            true => middle(&self.last_ms),
            false => middle(&[self.first_ms.clone(), self.last_ms].concat()),
        };
        Seen {
            task: self.name,
            kind: self.kind,
            count: self.count,
            now_ms: now,
            first_ms: is_known.then(|| middle(&self.first_ms)),
        }
    }
}

fn middle(times: &[u64]) -> u64 {
    let mut times = times.to_vec();
    times.sort_unstable();
    times.get(times.len() / 2).copied().unwrap_or_default()
}

/// What `ohand stats` shows of one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Seen {
    pub task: String,
    pub kind: Kind,
    /// How often it worked.
    pub count: u32,
    pub now_ms: u64,
    /// `None` until it worked often enough to compare.
    pub first_ms: Option<u64>,
}

impl Seen {
    /// For people.
    pub fn line(&self) -> String {
        let seconds = |ms: u64| format!("{:.1} s", Duration::from_millis(ms).as_secs_f64());
        let kind = match self.kind {
            Kind::Preset => "preset",
            Kind::Run => "run",
        };
        let times = match self.first_ms {
            Some(first) => format!("{} now, {} at first", seconds(self.now_ms), seconds(first)),
            None => seconds(self.now_ms),
        };
        let count = match self.count {
            1 => "once".into(),
            count => format!("{count} times"),
        };
        let gap = plain::gap();
        format!("{}{gap}{kind}: {times}, worked {count}", self.task)
    }
}

/// Empty when there is none, or when it is damaged.
fn load(dir: &Path) -> Vec<Task> {
    let file = dir.join(FILE);
    let fits = fs::metadata(&file).is_ok_and(|about| about.len() <= MAX_SIZE);
    let data = if fits { fs::read(&file).ok() } else { None };
    let tasks = data.and_then(|data| serde_json::from_slice::<Tasks>(&data).ok());
    let is_good = |tasks: &Tasks| tasks.v == VERSION && tasks.tasks.iter().all(Task::is_possible);
    tasks.filter(is_good).map_or(Vec::new(), |all| all.tasks)
}

fn save(dir: &Path, tasks: Vec<Task>) -> Result<()> {
    saved::sweep(&dir.join(FILE));
    let all = Tasks { v: VERSION, tasks };
    saved::replace_record(&dir.join(FILE), &all)
}

/// It is a history of the commands too, so the owner can turn it off as either.
fn is_counted(dir: &Path) -> bool {
    is_on(dir) && history::is_on(dir)
}

/// Something that began, on the iPhone that was asked.
#[derive(Clone)]
pub struct Began {
    address: Address,
    at: SystemTime,
    history: Option<history::Since>,
}

impl Began {
    pub fn now(dir: &Path, address: Address) -> Self {
        let at = SystemTime::now();
        Self {
            address,
            at,
            history: history::since(dir),
        }
    }

    pub fn in_history(&self, dir: &Path) -> bool {
        self.history.is_some() && self.history == history::since(dir)
    }
}

/// Notes that a task worked. `steps`: what tells the steps of a preset from others.
pub fn note(
    dir: &Path,
    (kind, name): (Kind, &str),
    steps: Option<&str>,
    began: &Began,
    took: Duration,
) -> Result<()> {
    if !is_counted(dir) {
        return Ok(());
    }
    let lock = saved::lock(dir, super::FILE)?;
    // The owner may have turned it off or chosen another iPhone meanwhile.
    if !is_on(dir)
        || !began.in_history(dir)
        || !began.address.is_saved_in(dir)
        || was_forgotten(&lock, began.at)
    {
        return Ok(());
    }
    let mut tasks = load(dir);
    let known = tasks.iter().position(|t| t.kind == kind && t.name == name);
    let known = known.map(|at| tasks.remove(at));
    let mut task = known
        .filter(|task| task.steps.as_deref() == steps)
        .unwrap_or_else(|| Task {
            kind,
            name: name.into(),
            steps: steps.map(String::from),
            count: 0,
            first_ms: Vec::new(),
            last_ms: Vec::new(),
        });
    let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
    task.add(ms.div_ceil(ROUGHLY).saturating_mul(ROUGHLY));
    tasks.push(task);
    if tasks.iter().filter(|task| task.kind == kind).count() > MOST
        && let Some(oldest) = tasks.iter().position(|task| task.kind == kind)
    {
        tasks.remove(oldest);
    }
    save(dir, tasks)
}

/// The one that was used last comes last. `steps`: of the preset with a name, or `None`
/// without such a preset.
pub fn list(dir: &Path, steps: impl Fn(&str) -> Option<String>) -> Vec<Seen> {
    let is_there = |task: &Task| task.kind == Kind::Run || task.steps == steps(&task.name);
    let tasks = load(dir).into_iter().filter(is_there);
    tasks.map(Task::seen).collect()
}

/// When the owner removes a preset.
pub fn forget_preset(dir: &Path, name: &str) -> Result<()> {
    if !dir.join(FILE).exists() {
        return Ok(());
    }
    let _lock = saved::lock(dir, super::FILE)?;
    let mut tasks = load(dir);
    let before = tasks.len();
    tasks.retain(|task| task.kind != Kind::Preset || task.name != name);
    if tasks.len() == before {
        return Ok(());
    }
    save(dir, tasks)
}

/// Forgets the runs that `ohand runs` does not know any more.
pub fn keep_runs(dir: &Path, is_known: impl Fn(&str) -> bool) -> Result<()> {
    if !dir.join(FILE).exists() {
        return Ok(());
    }
    let _lock = saved::lock(dir, super::FILE)?;
    let mut tasks = load(dir);
    let before = tasks.len();
    tasks.retain(|task| task.kind != Kind::Run || is_known(&task.name));
    if tasks.len() == before {
        return Ok(());
    }
    save(dir, tasks)
}

/// The caller holds the lock.
pub(super) fn delete(dir: &Path) -> Result<()> {
    let file: PathBuf = dir.join(FILE);
    saved::sweep(&file);
    super::remove(&file)
}

/// When the owner deletes the history. The times of the apps stay.
pub fn clear(dir: &Path) -> Result<()> {
    let _lock = saved::lock(dir, super::FILE)?;
    delete(dir)
}

#[cfg(test)]
mod tests {
    use super::{super::tests::saved_iphone, *};
    use crate::serve::state::temporary;

    fn names(dir: &Path) -> Vec<String> {
        let all = list(dir, |_| Some("a".into()));
        all.into_iter().map(|seen| seen.task).collect()
    }

    #[test]
    fn the_first_times_are_compared_with_the_last_ones() {
        let store = temporary();
        let dir = store.dir();
        let began = Began::now(dir, saved_iphone(dir));
        let add = |ms| {
            let took = Duration::from_millis(ms);
            note(dir, (Kind::Preset, "x"), Some("a"), &began, took).unwrap();
            list(dir, |_| Some("a".into())).pop().unwrap()
        };
        assert_eq!(add(3020).line(), "x  preset: 3.1 s, worked once");
        add(9000);
        assert_eq!(add(3300).now_ms, 3300);
        assert_eq!(add(2000).first_ms, None);
        add(2000);
        assert_eq!(
            add(8000).line(),
            "x  preset: 2.0 s now, 3.3 s at first, worked 6 times"
        );
        for _ in 0..20 {
            add(1500);
        }
        let seen = add(1500);
        assert_eq!(
            (seen.now_ms, seen.first_ms, seen.count),
            (1500, Some(3300), 27)
        );
        // What it was measured with is no preset any more.
        assert!(list(dir, |_| Some("b".into())).is_empty());
        assert!(list(dir, |_| None).is_empty());
        // Other steps begin again.
        note(dir, (Kind::Preset, "x"), Some("b"), &began, Duration::ZERO).unwrap();
        assert_eq!(list(dir, |_| Some("b".into()))[0].count, 1);
        forget_preset(dir, "x").unwrap();
        assert!(list(dir, |_| Some("b".into())).is_empty());
    }

    #[test]
    fn a_run_counts_only_when_it_started_with_history_on() {
        use crate::cli::runs::{Run, State};

        let store = temporary();
        let dir = store.dir();
        let address = saved_iphone(dir);
        let start = || {
            let run = Run::start(dir, None, "daily", None).unwrap().unwrap();
            let mut run = run.timed_on(Some(address.clone()));
            run.begins();
            run
        };
        start().finish(State::Sent);
        let run = start();
        history::switch(dir, true).unwrap();
        run.finish(State::Sent);
        assert_eq!(list(dir, |_| None)[0].count, 2);

        history::switch(dir, false).unwrap();
        let run = start();
        history::switch(dir, true).unwrap();
        run.finish(State::Sent);
        assert!(!dir.join(FILE).exists(), "{:?}", list(dir, |_| None));
        start().finish(State::Sent);
        assert_eq!(list(dir, |_| None)[0].count, 1);
    }

    #[test]
    fn a_preset_counts_only_when_it_started_with_history_on() {
        let store = temporary();
        let dir = store.dir();
        let address = saved_iphone(dir);
        let record = |began: &Began| {
            note(
                dir,
                (Kind::Preset, "daily"),
                Some("a"),
                began,
                Duration::from_millis(123),
            )
            .unwrap();
        };
        history::switch(dir, false).unwrap();
        let began = Began::now(dir, address.clone());
        history::switch(dir, true).unwrap();
        record(&began);
        assert!(
            !dir.join(FILE).exists(),
            "{:?}",
            list(dir, |_| Some("a".into()))
        );
        record(&Began::now(dir, address));
        assert_eq!(names(dir), ["daily"]);
    }

    #[test]
    fn nothing_is_noted_when_it_is_off_or_for_another_iphone() {
        let store = temporary();
        let dir = store.dir();
        let address = saved_iphone(dir);
        let began = Began::now(dir, address.clone());
        let add = |began: &Began| {
            note(dir, (Kind::Run, "x"), None, began, Duration::ZERO).unwrap();
        };
        add(&began);
        assert_eq!(names(dir), ["x"]);
        history::switch(dir, false).unwrap();
        add(&began);
        assert!(!dir.join(FILE).exists());
        history::switch(dir, true).unwrap();
        super::super::switch(dir, false).unwrap();
        add(&began);
        assert!(!dir.join(FILE).exists());
        super::super::switch(dir, true).unwrap();
        // It was under way when the owner deleted the times.
        add(&began);
        assert!(!dir.join(FILE).exists());
        add(&Began::now(dir, address.clone()));
        assert_eq!(names(dir), ["x"]);
        drop(super::super::forget(dir).unwrap());
        assert!(!dir.join(FILE).exists());

        let pairing = dir.join("pairing.plist");
        let other = Address::new("100.64.0.9".parse().unwrap(), 1, &pairing).unwrap();
        add(&Began::now(dir, other));
        assert!(!dir.join(FILE).exists());
        // A damaged one is like none.
        fs::write(dir.join(FILE), "{").unwrap();
        assert!(names(dir).is_empty());
    }

    #[test]
    fn many_runs_push_out_no_preset() {
        let store = temporary();
        let dir = store.dir();
        let began = Began::now(dir, saved_iphone(dir));
        let add = |kind, name: &str, steps| {
            note(dir, (kind, name), steps, &began, Duration::ZERO).unwrap();
        };
        add(Kind::Preset, "mine", Some("a"));
        for n in 0..=MOST {
            add(Kind::Run, &format!("r{n}"), None);
        }
        let names = self::names(dir);
        assert_eq!(names.len(), MOST + 1);
        assert_eq!(names[..2], ["mine", "r1"]);
        // What `ohand runs` has forgotten goes here too, and no preset does.
        keep_runs(dir, |name| name == "r7").unwrap();
        assert_eq!(self::names(dir), ["mine", "r7"]);
    }
}
