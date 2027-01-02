//! How long the apps of the saved iPhone usually take, in a file on this computer:
//! the bundle ID, and for each kind of time how many were measured, the middle and a
//! slow one. **Never** a text, a name on the screen, a place, a picture, an address or
//! anything that identifies the iPhone.
//!
//! It only listens to what happens anyway and asks the iPhone nothing. Only what
//! worked counts: a tap that changed nothing and an app that did not open leave no
//! trace. The live connection learns separately, see `docs/reference/learned-times.md`.
//!
//! No tool for agents may read this.

use std::{
    fs,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    time::{Instant, timeout_at},
};

use super::{
    rules::{Policy, Rules},
    saved::{self, Address},
};
use crate::{
    control::{
        Changes, Front,
        event::{Events, Kind as EventKind, State},
    },
    phone::{Error, Result},
    plain,
    serve::state::is_bundle_id,
};

pub mod tasks;

const FILE: &str = "times.json";
/// While this file is there, nothing is noted.
const OFF: &str = "times.off";
/// Changes when a field changes its meaning.
const VERSION: u32 = 1;
const MAX_APPS: usize = 100;
/// Longer than any that Apple allows.
const MAX_ID: usize = 200;
/// Anything larger was not written by this.
const MAX_SIZE: u64 = 256 * 1024;
/// What takes longer than this has failed, or nobody knows when it began.
const LONGEST: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    /// From asking for an app until it is in front.
    Open,
    /// From lifting the finger until the screen changes.
    Change,
    /// From lifting the finger until the screen is still again.
    Still,
}

/// The two times are estimates that move with each new one, so that no single time
/// has to be kept.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    count: u32,
    median_ms: f64,
    slow_ms: f64,
}

impl Summary {
    fn first(ms: f64) -> Self {
        Self {
            count: 1,
            median_ms: ms,
            slow_ms: ms,
        }
    }

    fn add(&mut self, ms: f64) {
        // Smaller steps with time, but never so small that it stops learning.
        const LEAST: f64 = 0.05;
        // A slow time counts at once and is forgotten slowly, because one that is too
        // short would end a wait too early.
        const FORGET: f64 = 0.98;
        self.count = self.count.saturating_add(1);
        let step = (1.0 / f64::from(self.count)).max(LEAST / 2.0).exp();
        self.median_ms = if ms > self.median_ms {
            (self.median_ms * step).min(ms)
        } else {
            (self.median_ms / step).max(ms)
        };
        self.slow_ms = (self.slow_ms * FORGET).max(ms).max(self.median_ms);
        for value in [&mut self.median_ms, &mut self.slow_ms] {
            *value = (*value * 10.0).round() / 10.0;
        }
    }

    fn is_possible(&self) -> bool {
        let most = LONGEST.as_millis() as f64;
        self.count > 0
            && 1.0 <= self.median_ms
            && self.median_ms <= self.slow_ms
            && self.slow_ms <= most
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    app: String,
    open: Option<Summary>,
    change: Option<Summary>,
    still: Option<Summary>,
}

impl App {
    /// For people, one line for each kind.
    pub fn lines(&self) -> impl Iterator<Item = String> {
        let kinds = [
            ("opens after", self.open),
            ("changes after a tap", self.change),
            ("is still after a tap", self.still),
        ];
        kinds.into_iter().filter_map(move |(what, times)| {
            let times = times?;
            Some(format!(
                "{}{}{what}: {:.0} ms, slow {:.0} ms, measured {}",
                self.app,
                plain::gap(),
                times.median_ms,
                times.slow_ms,
                match times.count {
                    1 => "once".into(),
                    count => format!("{count} times"),
                }
            ))
        })
    }
}

/// The app that was used last comes last, so no date is needed to know the oldest.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Times {
    v: u32,
    apps: Vec<App>,
}

impl Times {
    /// Empty when there is none, or when it is damaged: it only costs time to learn
    /// it again.
    fn load(dir: &Path) -> Self {
        let file = dir.join(FILE);
        let fits = fs::metadata(&file).is_ok_and(|about| about.len() <= MAX_SIZE);
        let data = if fits { fs::read(&file).ok() } else { None };
        let times = data.and_then(|data| serde_json::from_slice::<Self>(&data).ok());
        let is_good = |app: &App| {
            let mut all = [app.open, app.change, app.still].into_iter().flatten();
            is_known(&app.app) && all.all(|times| times.is_possible())
        };
        times
            .filter(|times| times.v == VERSION && times.apps.iter().all(is_good))
            .unwrap_or(Self {
                v: VERSION,
                apps: Vec::new(),
            })
    }

    fn add(&mut self, app: &str, what: What, took: Duration) {
        let mut times = match self.apps.iter().position(|known| known.app == app) {
            Some(at) => self.apps.remove(at),
            None => App {
                app: app.into(),
                open: None,
                change: None,
                still: None,
            },
        };
        let ms = (took.as_secs_f64() * 1000.0).max(1.0);
        let kind = match what {
            What::Open => &mut times.open,
            What::Change => &mut times.change,
            What::Still => &mut times.still,
        };
        match kind {
            Some(summary) => summary.add(ms),
            None => *kind = Some(Summary::first(ms)),
        }
        self.apps.push(times);
        let extra = self.apps.len().saturating_sub(MAX_APPS);
        self.apps.drain(..extra);
    }
}

fn is_known(app: &str) -> bool {
    app.len() <= MAX_ID && is_bundle_id(app)
}

/// One time that was measured.
#[derive(Debug, PartialEq)]
struct Sample {
    app: String,
    what: What,
    took: Duration,
}

/// `began`: when the input went out that this is about.
fn note(dir: &Path, address: &Address, sample: &Sample, began: SystemTime) -> Result<()> {
    if !is_known(&sample.app) || sample.took >= LONGEST || !is_on(dir) {
        return Ok(());
    }
    let lock = saved::lock(dir, FILE)?;
    // Another iPhone may have been saved, or the owner may have turned it off.
    if !is_on(dir) || !address.is_saved_in(dir) || was_forgotten(&lock, began) {
        return Ok(());
    }
    // Without the rules, nobody knows which apps are protected.
    let Ok(policy) = rules(dir) else {
        return Ok(());
    };
    if policy.protects(&sample.app) {
        return Ok(());
    }
    let mut times = Times::load(dir);
    times.apps.retain(|app| !policy.protects(&app.app));
    times.add(&sample.app, sample.what, sample.took);
    saved::sweep(&dir.join(FILE));
    saved::replace_record(&dir.join(FILE), &times)
}

fn rules(dir: &Path) -> Result<Policy> {
    let read = Rules::in_folder(dir.to_owned()).read();
    read.map_err(|why| Error::Invalid(why.message))
}

pub fn is_on(dir: &Path) -> bool {
    matches!(dir.join(OFF).try_exists(), Ok(false))
}

/// The memory of a running connection follows the same switches as the
/// statistics. The lock file changes on forget, even between two requests.
pub(crate) fn scope(dir: Option<&Path>, reader: &str, takes: u64) -> Option<u64> {
    use std::{
        hash::{BuildHasher, RandomState},
        sync::LazyLock,
    };
    static KEY: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    let mut generation = 0u128;
    let mut history = None;
    if let Some(dir) = dir {
        if !is_on(dir) || !super::history::is_on(dir) {
            return None;
        }
        history = super::uses::mark(dir);
        match fs::File::open(dir.join(format!("{FILE}.lock"))) {
            Ok(file) => {
                let mut text = String::new();
                file.take(64).read_to_string(&mut text).ok()?;
                if !text.is_empty() {
                    generation = text.parse().ok()?;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some(KEY.hash_one((reader, takes, generation, history)))
}

const LAYOUT: &str = "fixed-layout.json";
const DISCARD: &str = "fixed-layout.invalid";

// Don't rely on the last copy of an open file description being closed
// promptly (for instance while another thread is spawning a process).
struct LayoutLock(fs::File);

impl Drop for LayoutLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn remove_layout(dir: &Path) -> Result<()> {
    remove(&dir.join(LAYOUT))?;
    remove(&dir.join(DISCARD))
}

/// A record belongs to the same recording period as the in-memory hint.
/// The reader, period and app version never go into the file.
#[derive(Clone)]
pub(crate) struct LayoutFile {
    dir: PathBuf,
    reader: &'static str,
    takes: u64,
    pub(crate) period: u64,
}

impl LayoutFile {
    pub(crate) fn new(dir: &Path, reader: &'static str, takes: u64) -> Option<Self> {
        Some(Self {
            dir: dir.to_owned(),
            reader,
            takes,
            period: scope(Some(dir), reader, takes)?,
        })
    }

    fn lock(&self) -> Option<LayoutLock> {
        let lock = saved::open_lock(&self.dir, "fixed-layout.json.lock").ok()?;
        // Cover a brief handoff without waiting for the CLI's seconds-long
        // lock timeout on the input worker.
        let until = std::time::Instant::now() + Duration::from_millis(5);
        loop {
            match lock.try_lock() {
                Ok(()) => return Some(LayoutLock(lock)),
                Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(_) => return None,
            }
        }
    }

    fn allowed(&self) -> Option<LayoutLock> {
        let lock = self.lock()?;
        if self.dir.join(DISCARD).try_exists().ok()? {
            remove_layout(&self.dir).ok()?;
        }
        (scope(Some(&self.dir), self.reader, self.takes) == Some(self.period)
            && !rules(&self.dir).ok()?.protects(crate::elements::CALCULATOR))
        .then_some(lock)
    }

    pub(crate) fn save(&self, layout: &impl Serialize) -> bool {
        self.allowed()
            .is_some_and(|_lock| saved::replace_record(&self.dir.join(LAYOUT), layout).is_ok())
    }

    pub(crate) fn load<T: serde::de::DeserializeOwned>(&self) -> Option<T> {
        self.read_locked(&self.allowed()?)
    }

    // Hold the same lock from inspection through replacement. A failed
    // launch must never overwrite a newer successful launch's record.
    pub(crate) fn update<T>(&self, change: impl FnOnce(T) -> Option<T>) -> bool
    where
        T: serde::de::DeserializeOwned + Serialize,
    {
        let Some(lock) = self.allowed() else {
            return false;
        };
        let Some(record) = self.read_locked(&lock) else {
            return false;
        };
        change(record).is_none_or(|new| saved::replace_record(&self.dir.join(LAYOUT), &new).is_ok())
    }

    fn read_locked<T: serde::de::DeserializeOwned>(&self, _lock: &LayoutLock) -> Option<T> {
        let path = self.dir.join(LAYOUT);
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > 4096 {
            return None;
        }
        saved::check_private(&path).ok()?;
        serde_json::from_reader(fs::File::open(path).ok()?.take(4097)).ok()
    }

    pub(crate) fn exists(&self) -> bool {
        self.dir.join(LAYOUT).is_file()
    }

    pub(crate) fn discard(&self) {
        if let Some(_lock) = self.lock()
            && remove_layout(&self.dir).is_ok()
        {
            return;
        }
        // A concurrent writer may still publish the old pad. Leave an empty
        // marker so the next reader or writer must finish this discard first.
        let _ = saved::write_new(&self.dir.join(DISCARD), b"");
    }
}

pub(super) fn clear_layout(dir: &Path) -> Result<()> {
    let _lock = LayoutLock(saved::lock(dir, LAYOUT)?);
    saved::sweep(&dir.join(LAYOUT));
    remove_layout(dir)
}

/// The app that was used last comes last. Also removes what the owner protects now.
pub fn list(dir: &Path) -> Result<Vec<App>> {
    if !dir.join(FILE).exists() {
        return Ok(Vec::new());
    }
    let _lock = saved::lock(dir, FILE)?;
    let policy = rules(dir)?;
    let mut times = Times::load(dir);
    let before = times.apps.len();
    times.apps.retain(|app| !policy.protects(&app.app));
    if times.apps.len() < before {
        saved::replace_record(&dir.join(FILE), &times)?;
    }
    Ok(times.apps)
}

fn forget_with(lock: &fs::File, dir: &Path) -> Result<()> {
    begin_again(lock)?;
    // The other one first, because a folder in the place of this one stops it.
    tasks::delete(dir)?;
    clear_layout(dir)?;
    saved::sweep(&dir.join(FILE));
    remove(&dir.join(FILE))
}

/// Writes down when, into the file that is the lock. What was under way by then is not
/// noted any more.
fn begin_again(mut lock: &fs::File) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.unwrap_or_default().as_nanos().to_string();
    let mut write = || {
        lock.rewind()?;
        lock.set_len(0)?;
        lock.write_all(now.as_bytes())
    };
    write().map_err(|e: io::Error| Error::Invalid(format!("cannot change {FILE}.lock: {e}")))
}

fn was_forgotten(lock: &fs::File, began: SystemTime) -> bool {
    let mut at = String::new();
    // Longer than any time.
    let _ = lock.take(64).read_to_string(&mut at);
    let nanos = |time: SystemTime| time.duration_since(UNIX_EPOCH).map_or(0, |t| t.as_nanos());
    // One that is still to come is from a clock that was wrong.
    at.parse()
        .is_ok_and(|at: u128| nanos(began) < at && at <= nanos(SystemTime::now()))
}

/// Nothing is noted until the answer is dropped.
pub struct Forgotten(#[expect(dead_code, reason = "only held")] fs::File);

pub fn forget(dir: &Path) -> Result<Forgotten> {
    let lock = saved::lock(dir, FILE)?;
    forget_with(&lock, dir)?;
    Ok(Forgotten(lock))
}

/// Turning it off also deletes it, like the history. What began while it was off is not
/// noted later either.
pub fn switch(dir: &Path, on: bool) -> Result<()> {
    if on && is_on(dir) {
        return Ok(());
    }
    let lock = saved::lock(dir, FILE)?;
    if on {
        begin_again(&lock)?;
        return remove(&dir.join(OFF));
    }
    saved::write_private(&dir.join(OFF), b"")
        .map_err(|e| Error::Invalid(format!("cannot turn it off: {e}")))?;
    forget_with(&lock, dir)
}

fn remove(file: &PathBuf) -> Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            let is_folder = fs::symlink_metadata(file).is_ok_and(|about| about.is_dir());
            let file = file.display();
            Err(Error::Invalid(if is_folder {
                // It is not from ohand, so nobody knows what is in it.
                format!(
                    "cannot delete {file}: it is a folder, and ohand only deletes its own file. \
                     Move it away and repeat the command"
                )
            } else {
                format!("cannot delete {file}: {e}")
            }))
        }
        _ => Ok(()),
    }
}

// --- Measuring ---

/// Sees the calls to the iPhone as they pass by, and changes none of them.
#[derive(Clone, Default)]
pub struct Observer(Arc<Mutex<Passed>>);

#[derive(Default)]
struct Passed {
    front: Option<Front>,
    /// The app that is being opened, and since when.
    opening: Option<(String, Instant)>,
    /// What tells whether the screen moves, from the last time somebody asked.
    changes: Option<Changes>,
    /// How many inputs there were.
    inputs: u64,
    tell: Option<UnboundedSender<Sample>>,
}

impl Observer {
    fn passed(&self) -> MutexGuard<'_, Passed> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// At anything that can change the screen, and when an app was not opened.
    pub fn input(&self) {
        let mut passed = self.passed();
        passed.inputs += 1;
        passed.opening = None;
    }

    pub fn opens(&self, app: &str) {
        self.input();
        let mut passed = self.passed();
        // One that is in front already would look very fast, and without knowing
        // what is in front, it could be that one.
        let is_elsewhere = match &passed.front {
            Some(Front::App(front)) => front != app,
            Some(Front::Home) => true,
            _ => false,
        };
        if is_elsewhere {
            passed.opening = Some((app.into(), Instant::now()));
        }
    }

    pub fn front(&self, front: &Front) {
        let mut passed = self.passed();
        passed.front = Some(front.clone());
        let Some((app, began)) = passed.opening.take() else {
            return;
        };
        if *front != Front::App(app.clone()) {
            passed.opening = Some((app, began));
            return;
        }
        let sample = Sample {
            app,
            what: What::Open,
            took: began.elapsed(),
        };
        if let Some(tell) = &passed.tell {
            let _ = tell.send(sample);
        }
    }

    pub fn changes(&self, changes: Option<&Changes>) {
        self.passed().changes = changes.cloned();
    }

    fn listen(&self) -> UnboundedReceiver<Sample> {
        let (tell, heard) = unbounded_channel();
        self.passed().tell = Some(tell);
        heard
    }

    /// Whether the last change began before the finger was lifted, as it does when a
    /// long press opens a menu. Then the lift says nothing about how long it took.
    fn was_early(&self, lifted: Instant) -> bool {
        let changes = self.passed().changes.clone();
        changes.is_some_and(|scene| scene.borrow().changed.is_some_and(|at| at <= lifted))
    }

    /// Waits until the screen is still, unless another input comes in between.
    async fn still(self, app: String, lifted: Instant) -> Option<Sample> {
        let (mut changes, inputs) = {
            let passed = self.passed();
            (passed.changes.clone()?, passed.inputs)
        };
        let still = changes.wait_for(|scene| scene.is_still);
        timeout_at(lifted + LONGEST, still).await.ok()?.ok()?;
        let took = lifted.elapsed();
        (self.passed().inputs == inputs).then_some(Sample {
            app,
            what: What::Still,
            took,
        })
    }
}

/// Notes what is measured, apart from everything that an input waits for. Ends with
/// the connection.
pub async fn follow(dir: PathBuf, address: Address, observer: Observer, mut events: Events) {
    let mut opened = observer.listen();
    let keep = |sample: Sample| {
        let (dir, address) = (dir.clone(), address.clone());
        let now = SystemTime::now();
        let began = now.checked_sub(sample.took).unwrap_or(now);
        tokio::task::spawn_blocking(move || {
            if let Err(e) = note(&dir, &address, &sample, began) {
                eprintln!("warning: a time is missing in `ohand stats`: {e}");
            }
        });
    };
    let mut waiting = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            Some(sample) = opened.recv() => keep(sample),
            Some(still) = waiting.join_next() => {
                if let Ok(Some(sample)) = still {
                    keep(sample);
                }
            }
            event = events.next() => {
                let Some(event) = event else {
                    return;
                };
                let (EventKind::Tap, Some(State::Seen)) = (event.kind, event.state) else {
                    continue;
                };
                let (Some(app), Some(ms)) = (event.app, event.since_ms) else {
                    continue;
                };
                let took = Duration::from_millis(ms);
                let Some(lifted) = Instant::now().checked_sub(took) else {
                    continue;
                };
                if observer.was_early(lifted) {
                    continue;
                }
                waiting.spawn(observer.clone().still(app.clone(), lifted));
                keep(Sample { app, what: What::Change, took });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{control::Scene, serve::state::temporary};
    use tokio::sync::watch;

    const APP: &str = "com.example.notes";

    fn note(dir: &Path, address: &Address, sample: &Sample) -> Result<()> {
        super::note(dir, address, sample, SystemTime::now())
    }

    #[test]
    fn device560_a_busy_discard_cannot_restore_invalidated_coordinates() {
        let store = temporary();
        let dir = store.dir();
        let layout = LayoutFile::new(dir, "cli", 0).unwrap();
        assert!(layout.save(&42));
        let lock = layout.lock().unwrap();
        // Keep another descriptor alive past the writer's critical section.
        // Closing one descriptor alone would still leave the file locked.
        #[cfg(unix)]
        let _copy = lock.0.try_clone().unwrap();
        layout.discard();
        assert!(dir.join(DISCARD).is_file());
        drop(lock);
        let reopened = LayoutFile::new(dir, "cli", 0).unwrap();
        assert_eq!(reopened.load::<u32>(), None);
        assert!(!dir.join(LAYOUT).exists());
        assert!(!dir.join(DISCARD).exists());
        assert!(reopened.save(&17));
        assert_eq!(reopened.load::<u32>(), Some(17));
    }

    #[test]
    fn running_connections_forget_places_with_the_statistics_and_history() {
        let store = temporary();
        let dir = store.dir();
        let current = || scope(Some(dir), "agent", 0);
        let first = current().unwrap();
        assert_ne!(Some(first), scope(Some(dir), "other", 0));
        assert_ne!(Some(first), scope(Some(dir), "agent", 1));
        drop(forget(dir).unwrap());
        let second = current().unwrap();
        assert_ne!(first, second);
        super::super::history::clear(dir).unwrap();
        assert_ne!(Some(second), current());
        switch(dir, false).unwrap();
        assert_eq!(None, current());
        switch(dir, true).unwrap();
        assert!(current().is_some());
    }

    fn summary(all: impl IntoIterator<Item = f64>) -> Summary {
        let mut all = all.into_iter();
        let mut summary = Summary::first(all.next().unwrap());
        all.for_each(|ms| summary.add(ms));
        summary
    }

    pub(super) fn saved_iphone(dir: &Path) -> Address {
        let pairing = dir.join("pairing.plist");
        saved::write_private(&pairing, b"not a pairing").unwrap();
        let address = Address::new("100.64.0.0".parse().unwrap(), 1, &pairing).unwrap();
        address.save(dir).unwrap();
        address
    }

    fn sample(app: &str, ms: u64) -> Sample {
        Sample {
            app: app.into(),
            what: What::Change,
            took: Duration::from_millis(ms),
        }
    }

    #[test]
    fn the_middle_is_near_and_the_slow_one_stays_slow() {
        let even = summary((0..200).map(|n| f64::from(150 + n * 37 % 100)));
        assert!((185.0..215.0).contains(&even.median_ms), "{even:?}");
        assert!((220.0..250.0).contains(&even.slow_ms), "{even:?}");
        // An app that sometimes has to start from nothing: every seventh time.
        for count in [20, 30, 100, 300] {
            let two = summary((0..count).map(|n| if n % 7 == 3 { 900.0 } else { 150.0 }));
            assert!(two.median_ms < 200.0, "{two:?}");
            assert!(two.slow_ms > 780.0, "{two:?}");
        }
        // Once the iPhone got faster, or slower.
        let faster = summary((0..400).map(|n| if n < 100 { 900.0 } else { 200.0 }));
        assert!(
            faster.median_ms < 220.0 && faster.slow_ms < 220.0,
            "{faster:?}"
        );
        let slower = summary((0..200).map(|n| if n < 100 { 200.0 } else { 900.0 }));
        assert!(
            slower.median_ms > 800.0 && slower.slow_ms >= 900.0,
            "{slower:?}"
        );
    }

    #[test]
    fn only_the_summary_is_stored_and_only_for_the_saved_iphone() {
        let store = temporary();
        let (dir, address) = (store.dir(), saved_iphone(store.dir()));
        note(dir, &address, &sample(APP, 150)).unwrap();
        let text = fs::read_to_string(dir.join(FILE)).unwrap();
        let file: serde_json::Value = serde_json::from_str(&text).unwrap();
        let change = serde_json::json!({"count": 1, "median_ms": 150.0, "slow_ms": 150.0});
        let app = serde_json::json!({"app": APP, "open": null, "change": change, "still": null});
        assert_eq!(file, serde_json::json!({"v": 1, "apps": [app]}));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join(FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let mut other = address.clone();
        other.host = "100.64.0.1".parse().unwrap();
        note(dir, &other, &sample(APP, 900)).unwrap();
        // The Home Screen is no app, and this one took as long as a wait may last.
        for (app, ms) in [("home", 150), ("hidden", 150), (APP, 5000)] {
            note(dir, &address, &sample(app, ms)).unwrap();
        }
        note(
            dir,
            &address,
            &sample(&format!("com.{}", "a".repeat(200)), 150),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), text);
    }

    #[test]
    fn protected_apps_are_not_stored_and_go_when_they_become_protected() {
        let store = temporary();
        let address = saved_iphone(store.dir());
        let dir = store.dir().to_owned();
        note(&dir, &address, &sample("com.apple.Passbook", 150)).unwrap();
        assert!(!dir.join(FILE).exists());
        note(&dir, &address, &sample(APP, 150)).unwrap();
        note(&dir, &address, &sample("com.example.maps", 150)).unwrap();
        let mut state = crate::serve::state::State::default();
        state.protected.insert("com.example.NOTES".into());
        saved::replace(&dir.join("state.json"), &state).unwrap();
        let known = list(&dir).unwrap();
        assert_eq!(known.len(), 1);
        assert!(!fs::read_to_string(dir.join(FILE)).unwrap().contains(APP));
        // Nobody knows what is protected now.
        fs::write(dir.join("state.json"), "damaged").unwrap();
        note(&dir, &address, &sample("com.example.maps", 150)).unwrap();
        assert!(list(&dir).is_err());
        assert_eq!(Times::load(&dir).apps, known);
    }

    /// The server goes on with the iPhone from before while another one is saved.
    #[test]
    fn nothing_comes_back_between_deleting_and_saving_another_iphone() {
        let store = temporary();
        let (dir, address) = (store.dir().to_owned(), saved_iphone(store.dir()));
        note(&dir, &address, &sample(APP, 150)).unwrap();
        let mut other = address.clone();
        other.host = "100.64.0.1".parse().unwrap();
        let forgotten = forget(&dir).unwrap();
        let (tell, begins) = std::sync::mpsc::channel();
        let noting = std::thread::spawn({
            let (dir, address) = (dir.clone(), address.clone());
            move || {
                tell.send(()).unwrap();
                note(&dir, &address, &sample(APP, 150)).unwrap();
            }
        });
        begins.recv().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!dir.join(FILE).exists());
        other.save(&dir).unwrap();
        drop(forgotten);
        noting.join().unwrap();
        assert!(!dir.join(FILE).exists());
    }

    #[test]
    fn what_was_under_way_when_it_was_deleted_is_not_noted() {
        let store = temporary();
        let (dir, address) = (store.dir(), saved_iphone(store.dir()));
        let count = || Times::load(dir).apps.len();
        let began = SystemTime::now();
        std::thread::sleep(Duration::from_millis(5));
        drop(forget(dir).unwrap());
        super::note(dir, &address, &sample(APP, 150), began).unwrap();
        assert_eq!(count(), 0);
        note(dir, &address, &sample(APP, 150)).unwrap();
        assert_eq!(count(), 1);
        switch(dir, false).unwrap();
        switch(dir, true).unwrap();
        super::note(dir, &address, &sample(APP, 150), began).unwrap();
        assert_eq!(count(), 0);
        // The clock was wrong when it was deleted, or the file is damaged.
        for text in ["9".repeat(30), "x".repeat(99)] {
            fs::write(dir.join(format!("{FILE}.lock")), text).unwrap();
            super::note(dir, &address, &sample(APP, 150), began).unwrap();
        }
        assert_eq!(Times::load(dir).apps[0].change.unwrap().count, 2);
    }

    #[test]
    fn it_keeps_the_apps_that_were_used_last() {
        let mut times = Times::load(Path::new("no such folder"));
        let long = "a".repeat(MAX_ID - 8);
        for n in 0..=MAX_APPS {
            for what in [What::Open, What::Change, What::Still] {
                times.add(&format!("{long}.{n}"), what, Duration::from_millis(1234));
            }
            times.add(
                &format!("{long}.0"),
                What::Open,
                Duration::from_millis(1234),
            );
        }
        assert_eq!(times.apps.len(), MAX_APPS);
        assert!(times.apps.iter().any(|app| app.app.ends_with(".0")));
        assert!(!times.apps.iter().any(|app| app.app.ends_with(".1")));
        let size = serde_json::to_vec_pretty(&times).unwrap().len() as u64;
        assert!(size < MAX_SIZE, "{size}");
    }

    #[test]
    fn off_and_forget_delete_it_and_damage_only_starts_over() {
        let store = temporary();
        let (dir, address) = (store.dir(), saved_iphone(store.dir()));
        let count = || Times::load(dir).apps.len();
        let add = || note(dir, &address, &sample(APP, 150)).unwrap();
        add();
        drop(forget(dir).unwrap());
        assert!(is_on(dir) && !dir.join(FILE).exists());
        add();
        switch(dir, false).unwrap();
        add();
        assert!(!is_on(dir) && !dir.join(FILE).exists());
        let began = SystemTime::now();
        switch(dir, true).unwrap();
        super::note(dir, &address, &sample(APP, 150), began).unwrap();
        assert!(is_on(dir) && !dir.join(FILE).exists());
        // When it was on already, nothing is lost.
        let began = SystemTime::now();
        switch(dir, true).unwrap();
        super::note(dir, &address, &sample(APP, 150), began).unwrap();
        switch(dir, true).unwrap();
        assert_eq!(count(), 1);
        let good = fs::read_to_string(dir.join(FILE)).unwrap();
        for bad in [
            "{".into(),
            good.replace("\"v\": 1", "\"v\": 2"),
            good.replace("\"slow_ms\": 150.0", "\"slow_ms\": 1.0"),
            good.replace(APP, "not an app"),
            good.replace("\"count\"", "\"text\": \"secret\", \"count\""),
            " ".repeat(MAX_SIZE as usize) + &good,
        ] {
            assert_ne!(bad, good);
            fs::write(dir.join(FILE), bad).unwrap();
            assert_eq!(count(), 0);
            add();
            assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), good);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_app_counts_from_asking_for_it_until_it_is_in_front() {
        let observer = Observer::default();
        let mut heard = observer.listen();
        let app = Front::App(APP.into());
        let later = || tokio::time::sleep(Duration::from_millis(300));
        // Nobody knows what is in front yet.
        observer.opens(APP);
        observer.front(&app);
        // It is there already.
        observer.opens(APP);
        observer.front(&app);
        observer.front(&Front::Home);
        // Something else was done before it came.
        observer.opens(APP);
        observer.input();
        observer.front(&app);
        observer.front(&Front::Home);
        assert!(heard.try_recv().is_err());

        observer.opens(APP);
        later().await;
        observer.front(&Front::Home);
        later().await;
        observer.front(&app);
        observer.front(&app);
        let sample = heard.try_recv().unwrap();
        assert_eq!((sample.app.as_str(), sample.what), (APP, What::Open));
        assert_eq!(sample.took, Duration::from_millis(600));
        assert!(heard.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn the_screen_is_still_unless_another_input_comes_first() {
        let observer = Observer::default();
        let (scene, changes) = watch::channel(Scene::default());
        let still = |observer: &Observer| observer.clone().still(APP.into(), Instant::now());
        assert_eq!(still(&observer).await, None, "nothing shows the screen");
        observer.changes(Some(&changes));
        let settle = async {
            tokio::time::sleep(Duration::from_millis(400)).await;
            scene.send_replace(Scene {
                is_still: true,
                changed: None,
                ..Scene::default()
            });
        };
        let (sample, ()) = tokio::join!(still(&observer), settle);
        assert_eq!(sample.unwrap().took, Duration::from_millis(400));

        scene.send_replace(Scene::default());
        assert_eq!(still(&observer).await, None, "it never stops");
        let disturb = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            observer.input();
            scene.send_replace(Scene {
                is_still: true,
                changed: None,
                ..Scene::default()
            });
        };
        let (sample, ()) = tokio::join!(still(&observer), disturb);
        assert_eq!(sample, None);
    }
}
