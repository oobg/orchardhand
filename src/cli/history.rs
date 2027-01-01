//! What the commands did, in a file on this computer: when, which kind of command,
//! how it ended and how long it took. **Never** what was typed, where was tapped,
//! which app it was, or a message, because messages can quote any of these.
//!
//! No tool for agents may read this.

use std::{
    fs, io,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError, channel},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

use super::{
    answer::{Answer, Ending, Go, Request},
    reason::Code,
    saved, times, uses,
};
use crate::{
    phone::{Error, Result},
    plain,
};

const FILE: &str = "history.jsonl";
/// Beside it, while it is written anew.
const NEW: &str = "history.new";
/// While this file is there, nothing is noted.
const OFF: &str = "history.off";
/// Changes when a field changes its meaning.
const VERSION: u32 = 1;
const MAX_SIZE: usize = 1024 * 1024;
const MAX_AGE: time::Duration = time::Duration::days(7);
/// The longest that a command waits for this at its end. It usually takes about a
/// millisecond.
const PATIENCE: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub v: u32,
    /// UTC, in whole seconds, so that the order of the texts is the order in time.
    pub at: String,
    pub command: String,
    pub outcome: Ending,
    /// One of [`Code`].
    pub reason: Option<String>,
    /// Until the answer was there, with connecting.
    pub ms: u64,
    /// The names of the labs that it used, which are not private.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labs: Vec<String>,
}

impl Entry {
    fn new(command: &str, answer: Option<&Answer>, took: Duration, now: OffsetDateTime) -> Self {
        let code = answer.and_then(|answer| answer.reason.as_ref());
        let code = code.map(|why| why.code.as_str());
        Self {
            v: VERSION,
            at: text(now),
            command: command.into(),
            // Without an answer, there is only a message for people.
            outcome: answer.map_or(Ending::Failed, |answer| answer.outcome),
            reason: Code::ALL
                .iter()
                .map(|known| known.as_str())
                .find(|known| Some(*known) == code)
                .map(String::from),
            ms: match command {
                // The exact time would say how many keys there were.
                LOGIN => took
                    .as_secs()
                    .div_ceil(ROUGHLY)
                    .saturating_mul(ROUGHLY * 1000),
                _ => u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
            },
            labs: answer.map_or_else(Vec::new, |answer| answer.labs.clone()),
        }
    }

    /// For people.
    pub fn line(&self) -> String {
        let outcome = serde_json::to_value(self.outcome).unwrap_or_default();
        let outcome = outcome.as_str().unwrap_or_default();
        let mut parts = vec![
            self.at.clone(),
            plain::left(&self.command, 7),
            plain::left(outcome, 8),
            format!("{} ms", plain::right(self.ms, 6)),
        ];
        parts.extend(self.reason.clone());
        if !self.labs.is_empty() {
            parts.push(format!("labs: {}", self.labs.join(", ")));
        }
        parts.join(plain::gap())
    }
}

const LOGIN: &str = "login";
/// Seconds.
const ROUGHLY: u64 = 10;

/// The kind of a command, without anything that it was given.
pub fn kind(request: &Request) -> &'static str {
    match request {
        Request::Apps => "apps",
        Request::CheckScreen | Request::Screen | Request::Read { .. } => "screen",
        Request::Choices { .. } => "choices",
        Request::Pick { .. } => "pick",
        Request::Spot { .. } => "point",
        Request::Glance { .. } | Request::GuideSwitch { .. } | Request::TrackedSwitch { .. } => {
            "wait"
        }
        Request::TrySeven
        | Request::Tap { .. }
        | Request::TapNamed { .. }
        | Request::TapSpot { .. }
        | Request::TapInside { .. }
        | Request::TapBeside { .. } => "tap",
        Request::Check { .. } => "check",
        Request::Swipe { .. } | Request::SwipeRead { .. } => "swipe",
        Request::Slide { .. } => "slide",
        Request::Focus { .. } | Request::GuideFocus { .. } => "focus",
        Request::Key { .. } => "key",
        Request::Type { .. } | Request::TypeRead { .. } => "type",
        Request::Login { .. } | Request::CheckLogin { .. } => LOGIN,
        Request::Open { .. } | Request::Link { .. } | Request::Follow { .. } => "open",
        Request::Go { to: Go::Home, .. } => "home",
        Request::Go { to: Go::Back, .. } => "back",
        Request::Go {
            to: Go::Recents, ..
        } => "recents",
        Request::Batch { .. }
        | Request::Taps { .. }
        | Request::CheckRun { .. }
        | Request::Keys { .. } => "run",
    }
}

/// The history a command started in. Turning it back on starts a new one.
#[derive(Clone, Copy)]
pub struct Began {
    pub at: Instant,
    history: Option<Since>,
}

pub fn begin(dir: &Path) -> Began {
    Began {
        at: Instant::now(),
        history: since(dir),
    }
}

/// An entry on its way to the disk.
pub struct Noting(Receiver<io::Result<()>>);

/// Begins to note a command, without holding it up.
pub fn note(dir: &Path, command: &str, answer: Option<&Answer>, began: Began) -> Noting {
    let now = OffsetDateTime::now_utc();
    let entry = Entry::new(command, answer, began.at.elapsed(), now);
    let (tell, told) = channel();
    let dir = dir.to_owned();
    // A disk can hang, and then this thread is left behind.
    let thread = std::thread::Builder::new();
    let _ = thread.spawn(move || tell.send(add(&dir, &entry, now, MAX_SIZE, began.history)));
    Noting(told)
}

impl Noting {
    /// Whatever goes wrong, the command itself has ended already.
    pub fn finish(self) {
        let why = match self.0.recv_timeout(PATIENCE) {
            Ok(Ok(())) => return,
            Ok(Err(e)) => e.to_string(),
            Err(RecvTimeoutError::Timeout) => "the disk took too long".into(),
            Err(RecvTimeoutError::Disconnected) => "no thread could be started".into(),
        };
        eprintln!("warning: this command may be missing in `ohand history`: {why}");
    }
}

fn add(
    dir: &Path,
    entry: &Entry,
    now: OffsetDateTime,
    max_size: usize,
    started: Option<Since>,
) -> io::Result<()> {
    if started.is_none() || !is_on(dir) {
        return Ok(());
    }
    let _lock = saved::lock(dir, FILE).map_err(io::Error::other)?;
    // It may have been turned off and on again while the command ran.
    if started != since(dir) {
        return Ok(());
    }
    let mut line = serde_json::to_vec(entry)?;
    line.push(b'\n');
    let mut file = open(&dir.join(FILE))?;
    let size = file.seek(SeekFrom::End(0))?;
    let fits = size + line.len() as u64 <= max_size as u64;
    if fits && (size == 0 || begins_in_time(&mut file, now)? && ends_with_a_line(&mut file)?) {
        return file.write_all(&line);
    }
    let data = fs::read(dir.join(FILE))?;
    drop(file);
    // Half of it, so that this is not needed again for every command.
    let window = Window::new(now);
    let older = data
        .rsplit(|b| *b == b'\n')
        .filter_map(|line| window.read(line));
    rewrite(
        dir,
        Some(line),
        older,
        if fits { max_size } else { max_size / 2 },
    )
}

fn open(file: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)
}

/// The first line is the oldest.
fn begins_in_time(file: &mut fs::File, now: OffsetDateTime) -> io::Result<bool> {
    file.seek(SeekFrom::Start(0))?;
    let mut start = Vec::new();
    file.take(1024).read_to_end(&mut start)?;
    let first = start.split(|byte| *byte == b'\n').next();
    Ok(first.and_then(|line| read_line(line, now)).is_some())
}

fn ends_with_a_line(file: &mut fs::File) -> io::Result<bool> {
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    Ok(last == *b"\n")
}

struct Window {
    first: String,
    last: String,
}

impl Window {
    fn new(now: OffsetDateTime) -> Self {
        Self {
            first: text(now - MAX_AGE),
            last: text(now + time::Duration::DAY),
        }
    }
    /// Ignore damaged entries, other versions and clocks too far ahead.
    fn read(&self, line: &[u8]) -> Option<Entry> {
        let entry: Entry = serde_json::from_slice(line).ok()?;
        (entry.v == VERSION && self.first <= entry.at && entry.at <= self.last).then_some(entry)
    }
}

fn read_line(line: &[u8], now: OffsetDateTime) -> Option<Entry> {
    Window::new(now).read(line)
}

/// Entries arrive newest first. Re-encode only as far back as fits, so unknown
/// fields from damaged or older files never reach the new file.
fn rewrite(
    dir: &Path,
    newest: Option<Vec<u8>>,
    older: impl Iterator<Item = impl std::borrow::Borrow<Entry>>,
    size: usize,
) -> io::Result<()> {
    let mut lines = Vec::new();
    let mut left = size;
    let older = older.map(|entry| {
        let mut line = serde_json::to_vec(entry.borrow())?;
        line.push(b'\n');
        Ok::<_, io::Error>(line)
    });
    for line in newest.into_iter().map(Ok).chain(older) {
        let line = line?;
        let Some(rest) = left.checked_sub(line.len()) else {
            break;
        };
        left = rest;
        lines.push(line);
    }
    let file = saved::open_private(
        fs::OpenOptions::new().create(true).truncate(true),
        &dir.join(NEW),
    )?;
    let mut writer = io::BufWriter::new(file);
    for line in lines.iter().rev() {
        writer.write_all(line)?;
    }
    writer.flush()?;
    drop(writer);
    fs::rename(dir.join(NEW), dir.join(FILE))
}

fn text(at: OffsetDateTime) -> String {
    let at = at.replace_nanosecond(0).unwrap_or(at);
    at.format(&Rfc3339).unwrap_or_default()
}

pub fn is_on(dir: &Path) -> bool {
    matches!(dir.join(OFF).try_exists(), Ok(false))
}

/// Since when `ohand` may know what the owner does. It changes when the history is turned
/// on again or deleted. No `Debug`, because its mark is for no log and no answer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Since(Option<Uuid>);

impl Since {
    /// Where there is no history that could be turned off.
    pub const ALWAYS: Self = Self(None);
}

/// `None` while it is off.
pub(crate) fn since(dir: &Path) -> Option<Since> {
    is_on(dir).then(|| Since(uses::mark(dir)))
}

/// The latest entries, oldest first. Also removes what is too old.
pub fn list(dir: &Path, limit: usize) -> Result<Vec<Entry>> {
    list_at(dir, limit, OffsetDateTime::now_utc())
}

fn list_at(dir: &Path, limit: usize, now: OffsetDateTime) -> Result<Vec<Entry>> {
    if !dir.join(FILE).exists() {
        return Ok(Vec::new());
    }
    let _lock = saved::lock(dir, FILE)?;
    let failed = |e: io::Error| Error::Invalid(format!("cannot read the history: {e}"));
    let data = fs::read(dir.join(FILE)).map_err(failed)?;
    let window = Window::new(now);
    let mut dirty = false;
    let mut entries = Vec::new();
    for line in data.split_inclusive(|byte| *byte == b'\n') {
        match window.read(line) {
            Some(entry) => entries.push(entry),
            None => dirty = true,
        }
    }
    if dirty {
        rewrite(dir, None, entries.iter().rev(), MAX_SIZE).map_err(failed)?;
    }
    Ok(entries.split_off(entries.len().saturating_sub(limit)))
}

pub fn clear(dir: &Path) -> Result<()> {
    let _lock = saved::lock(dir, FILE)?;
    remove(&[dir.join(FILE), dir.join(NEW)])?;
    times::tasks::clear(dir)?;
    uses::clear(dir)?;
    times::clear_layout(dir)
}

/// Turning it off also deletes it, because nothing would remove what is too old.
pub fn switch(dir: &Path, on: bool) -> Result<()> {
    if on {
        if !is_on(dir) {
            uses::begin(dir)?;
        }
        return remove(&[dir.join(OFF)]);
    }
    let _lock = saved::lock(dir, FILE)?;
    saved::write_private(&dir.join(OFF), b"")
        .map_err(|e| Error::Invalid(format!("cannot turn it off: {e}")))?;
    remove(&[dir.join(FILE), dir.join(NEW)])?;
    times::tasks::clear(dir)?;
    uses::clear(dir)?;
    times::clear_layout(dir)
}

fn remove(files: &[PathBuf]) -> Result<()> {
    for file in files {
        match fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                let file = file.display();
                return Err(Error::Invalid(format!("cannot delete {file}: {e}")));
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cli::answer::Why, serve::state::temporary};

    fn add(dir: &Path, entry: &Entry, now: OffsetDateTime, max_size: usize) -> io::Result<()> {
        super::add(dir, entry, now, max_size, since(dir))
    }

    fn day(n: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + time::Duration::days(20_000 + n)
    }

    fn entry(ms: u64, now: OffsetDateTime) -> Entry {
        let answer = Answer::new(Ending::Sent, None);
        Entry::new("tap", Some(&answer), Duration::from_millis(ms), now)
    }

    fn numbers(dir: &Path, now: OffsetDateTime) -> Vec<u64> {
        let entries = list_at(dir, usize::MAX, now).unwrap();
        entries.iter().map(|entry| entry.ms).collect()
    }

    #[test]
    fn only_known_reasons_get_in() {
        let secret = "hunter2 com.example.bank 100.64.0.1";
        let noted = |code: &str| {
            let mut answer = Answer::new(Ending::NotSent, None);
            answer.app = Some(secret.into());
            answer.found_by_sound = Some(secret.into());
            answer.capture = Some(secret.into());
            answer.reason = Some(Why {
                code: code.into(),
                message: secret.into(),
            });
            let entry = Entry::new("open", Some(&answer), Duration::from_millis(7), day(0));
            serde_json::to_string(&entry).unwrap()
        };
        assert_eq!(
            noted(Code::WrongApp.as_str()),
            r#"{"v":1,"at":"2024-10-04T00:00:00Z","command":"open","outcome":"not_sent","reason":"wrong_app","ms":7}"#
        );
        assert!(noted(secret).contains(r#""reason":null"#));
    }

    #[test]
    fn it_names_the_labs_that_were_used_and_reads_lines_without_any() {
        let mut answer = Answer::new(Ending::Sent, None);
        answer.labs = vec!["one".into(), "two".into()];
        let took = Duration::from_millis(7);
        let with = Entry::new("tap", Some(&answer), took, day(0));
        assert!(with.line().ends_with("labs: one, two"), "{}", with.line());
        for entry in [with, entry(7, day(0))] {
            let line = serde_json::to_vec(&entry).unwrap();
            assert_eq!(read_line(&line, day(0)), Some(entry));
        }
    }

    #[test]
    fn it_never_grows_beyond_its_size_and_keeps_the_latest() {
        let store = temporary();
        let dir = store.dir();
        for n in 0..500 {
            add(dir, &entry(n, day(0)), day(0), 2000).unwrap();
            assert!(fs::metadata(dir.join(FILE)).unwrap().len() <= 2000);
        }
        let kept = numbers(dir, day(0));
        assert!(kept.len() >= 8, "{kept:?}");
        assert_eq!(kept, (500 - kept.len() as u64..500).collect::<Vec<_>>());
    }

    #[test]
    fn what_is_too_old_is_deleted_from_the_disk() {
        let store = temporary();
        let dir = store.dir();
        let on_disk = || fs::read_to_string(dir.join(FILE)).unwrap().lines().count();
        for n in 0..4 {
            add(dir, &entry(n, day(n as i64)), day(n as i64), MAX_SIZE).unwrap();
        }
        assert_eq!(numbers(dir, day(7)), [0, 1, 2, 3]);
        // By looking, and by the next command.
        assert_eq!(numbers(dir, day(8)), [1, 2, 3]);
        assert_eq!(on_disk(), 3);
        add(dir, &entry(4, day(9)), day(9), MAX_SIZE).unwrap();
        assert_eq!(on_disk(), 3);
        assert_eq!(numbers(dir, day(9)), [2, 3, 4]);
        // The clock was set back by a lot.
        assert!(numbers(dir, day(-9)).is_empty());
    }

    #[test]
    fn a_damaged_line_costs_only_itself() {
        let store = temporary();
        let dir = store.dir();
        add(dir, &entry(1, day(0)), day(0), MAX_SIZE).unwrap();
        let mut data = fs::read(dir.join(FILE)).unwrap();
        data.extend(br#"{"v":1,"at"#);
        fs::write(dir.join(FILE), data).unwrap();
        add(dir, &entry(2, day(0)), day(0), MAX_SIZE).unwrap();
        assert_eq!(numbers(dir, day(0)), [1, 2]);
        let other = r#"{"v":2,"at":"2024-10-04T00:00:00Z","command":"tap","outcome":"sent","reason":null,"ms":3}"#;
        fs::write(dir.join(FILE), other).unwrap();
        assert!(numbers(dir, day(0)).is_empty());
    }

    #[test]
    fn a_command_counts_only_when_it_started_with_history_on() {
        let store = temporary();
        let dir = store.dir();
        let record = |began| {
            note(dir, "screen", None, began).0.recv().unwrap().unwrap();
        };
        // Older histories have no mark yet. Turning one on again changes nothing.
        record(begin(dir));
        let began = begin(dir);
        switch(dir, true).unwrap();
        record(began);
        assert_eq!(list(dir, 10).unwrap().len(), 2);

        switch(dir, false).unwrap();
        let began = begin(dir);
        switch(dir, true).unwrap();
        record(began);
        assert!(!dir.join(FILE).exists(), "{:?}", list(dir, 1).unwrap());
        record(begin(dir));
        assert_eq!(list(dir, 10).unwrap().len(), 1);
    }

    #[test]
    fn turning_it_off_deletes_it_and_stops_it() {
        let store = temporary();
        let dir = store.dir();
        let add = |n| add(dir, &entry(n, day(0)), day(0), MAX_SIZE).unwrap();
        add(1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join(FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        clear(dir).unwrap();
        assert!(is_on(dir) && !dir.join(FILE).exists());
        add(2);
        switch(dir, false).unwrap();
        add(3);
        assert!(!is_on(dir) && !dir.join(FILE).exists());
        switch(dir, true).unwrap();
        add(4);
        assert_eq!(numbers(dir, day(0)), [4]);
    }

    #[test]
    #[ignore]
    fn perf_t4_suite_history_rotate_and_list() {
        let store = temporary();
        let dir = store.dir();
        let now = day(42);
        let item = entry(42, now);
        let data = (serde_json::to_string(&item).unwrap() + "\n").repeat(512);
        let mut list = vec![];
        let mut rotate = vec![];
        for i in 0..110 {
            saved::write_private(&dir.join(FILE), data.as_bytes()).unwrap();
            let start = std::time::Instant::now();
            assert_eq!(
                std::hint::black_box(list_at(dir, 512, now).unwrap()).len(),
                512
            );
            let elapsed = start.elapsed();
            let start = std::time::Instant::now();
            add(dir, std::hint::black_box(&item), now, data.len()).unwrap();
            if i >= 10 {
                rotate.push(start.elapsed());
                list.push(elapsed);
            }
        }
        crate::cli::wire::timings("list", list);
        crate::cli::wire::timings("rotate", rotate);
    }
}
