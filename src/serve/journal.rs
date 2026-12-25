//! What agents did. Never what was on the screen, what was typed or where was
//! tapped, and no error texts, because those can quote the screen.
//!
//! Logins, actions and everything else are in separate files, so that many
//! harmless requests push out nothing important. When a file is full, every
//! connection keeps an equal share of it.

use std::{
    collections::HashMap,
    fs, io,
    io::{Seek, SeekFrom, Write},
    path::Path,
    sync::{MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

use super::{private, state::Store};
use crate::{aloud::warn_once, cli::setup::words::Line};

/// Of each file.
const MAX_SIZE: usize = 1024 * 1024;
/// How long the same thing is counted instead of written again.
const REPEATED: u64 = 10 * 60 * 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// A connection began or was ended by the server, or the owner changed a
    /// setting.
    Login,
    /// The iPhone received something, or may have.
    Action,
    /// Looks, refusals and actions that did not happen.
    Other,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Login, Self::Action, Self::Other];

    fn file(self) -> &'static str {
        match self {
            Self::Login => "logins.jsonl",
            Self::Action => "actions.jsonl",
            Self::Other => "activity.jsonl",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Microseconds since 1970, of the last time.
    pub time: u64,
    pub connection: String,
    pub app: String,
    pub action: String,
    pub result: String,
    pub times: u64,
}

impl Entry {
    fn repeats(&self, earlier: &Self) -> bool {
        self.connection == earlier.connection
            // Several invitations have no connection yet, and only differ in this.
            && self.app == earlier.app
            && self.action == earlier.action
            && self.result == earlier.result
    }
}

/// The most entries of each kind that wait in memory. Each kind has its own, so that a busy
/// agent does not push out what the owner did.
const HELD_BACK: usize = 200;
/// The action of the entry that counts those that are gone.
const LOST: &str = "log.incomplete";

/// Entries that could not be written. The next time that something can be written, they
/// go first.
#[derive(Default)]
pub struct HeldBack([Waiting; 2]);

#[derive(Default)]
struct Waiting {
    entries: Vec<Entry>,
    /// How many did not fit any more, with the time of the last one.
    lost: Option<Entry>,
}

impl HeldBack {
    /// Looks, refusals and the like are not worth it.
    fn of(&mut self, kind: Kind) -> Option<&mut Waiting> {
        match kind {
            Kind::Login => self.0.get_mut(0),
            Kind::Action => self.0.get_mut(1),
            Kind::Other => None,
        }
    }
}

impl Waiting {
    fn add(&mut self, entry: Entry) {
        // After the first one that is lost, all are, so there is only one gap.
        if self.lost.is_none() && self.entries.len() < HELD_BACK {
            return self.entries.push(entry);
        }
        self.lose(entry.time, 1);
    }

    fn lose(&mut self, time: u64, count: u64) {
        let lost = self.lost.get_or_insert_with(|| Entry {
            time,
            connection: "-".into(),
            app: "ohand".into(),
            action: LOST.into(),
            result: "lost".into(),
            times: 0,
        });
        lost.time = lost.time.max(time);
        lost.times += count;
    }

    /// Gives back what still could not be written. Others may have come meanwhile.
    fn put_back(&mut self, earlier: Self) {
        let later = std::mem::replace(self, earlier);
        for entry in later.entries {
            self.add(entry);
        }
        if let Some(lost) = later.lost {
            self.lose(lost.time, lost.times);
        }
    }

    fn all(&self) -> Vec<Entry> {
        self.entries.iter().chain(&self.lost).cloned().collect()
    }
}

/// Whoever did it waits for this, also the owner who turns off the screen.
const LOCK: Duration = Duration::from_secs(1);

pub fn write(store: &Store, kind: Kind, connection: &str, app: &str, action: &str, result: &str) {
    let entry = Entry {
        time: u64::try_from(store.now_exactly().as_micros()).unwrap_or_default(),
        connection: connection.into(),
        app: app.into(),
        action: action.into(),
        result: result.into(),
        times: 1,
    };
    if let Err(e) = add(store, kind, entry.clone(), MAX_SIZE) {
        warn_once(Line::NotLogged, || {
            complain!("warning: cannot write the activity log: {e}");
        });
        if let Some(waiting) = held_back(store).of(kind) {
            waiting.add(entry);
        }
    }
}

fn held_back(store: &Store) -> MutexGuard<'_, HeldBack> {
    let held_back = store.held_back.lock();
    held_back.unwrap_or_else(PoisonError::into_inner)
}

/// Tries once more, because a server that ends has nothing else to write.
pub fn finish(store: &Store) {
    let waits = || held_back(store).0.iter().any(|w| !w.entries.is_empty());
    if waits()
        && let Ok(lock) = lock(store)
    {
        catch_up(store, &lock, MAX_SIZE);
    }
    if waits() {
        complain!("warning: the last entries of the activity log could not be written");
    }
}

fn lock(store: &Store) -> io::Result<fs::File> {
    store.lock_within(true, LOCK).map_err(io::Error::other)
}

/// `_lock` keeps others from writing meanwhile.
fn catch_up(store: &Store, _lock: &fs::File, max_size: usize) {
    for kind in [Kind::Login, Kind::Action] {
        let Some(waiting) = held_back(store).of(kind).map(std::mem::take) else {
            continue;
        };
        let entries = waiting.all();
        if !entries.is_empty()
            && append(store, kind, entries, max_size).is_err()
            && let Some(now) = held_back(store).of(kind)
        {
            now.put_back(waiting);
        }
    }
}

fn add(store: &Store, kind: Kind, entry: Entry, max_size: usize) -> io::Result<()> {
    let lock = lock(store)?;
    catch_up(store, &lock, max_size);
    append(store, kind, vec![entry], max_size)
}

/// Whoever calls this has the lock.
fn append(store: &Store, kind: Kind, mut entries: Vec<Entry>, max_size: usize) -> io::Result<()> {
    let mut file = private::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.dir().join(kind.file()))?;
    let mut data = Vec::new();
    io::Read::read_to_end(&mut file, &mut data)?;
    // From where on the file is written again, and what is there now.
    let mut changed = data.len();
    let mut earlier = Vec::new();
    if kind == Kind::Other
        && let [entry] = entries.as_mut_slice()
        && let Some((start, end, times)) = find_repeated(&data, entry)
    {
        entry.times += times;
        earlier = data[start..].to_vec();
        data.drain(start..end);
        changed = start;
    }
    if data.last().is_some_and(|b| *b != b'\n') {
        data.push(b'\n'); // the last line was cut off by a crash
    }
    for entry in &entries {
        serde_json::to_writer(&mut data, entry)?;
        data.push(b'\n');
    }
    if data.len() > max_size {
        // What is there stays until all of the new file is written. Windows does not
        // replace a file that is open.
        drop(file);
        return store.replace(kind.file(), &shares(&data, max_size / 2));
    }
    // Not as a new file, because that waits for the disk, and whoever asked waits too.
    write_end(&mut file, changed as u64, &data[changed..], &earlier)
}

/// A file, or one on a full disk in the tests.
trait Log: Write + Seek {
    fn cut(&mut self, length: u64) -> io::Result<()>;
}

impl Log for fs::File {
    fn cut(&mut self, length: u64) -> io::Result<()> {
        self.set_len(length)
    }
}

/// Everything from `at` on becomes `new`. If that fails, for example on a full disk, it is
/// `earlier` again.
fn write_end(file: &mut impl Log, at: u64, new: &[u8], earlier: &[u8]) -> io::Result<()> {
    let mut write = |end: &[u8]| {
        file.seek(SeekFrom::Start(at))?;
        file.write_all(end)?;
        file.cut(at + end.len() as u64)
    };
    write(new).inspect_err(|_| {
        let _ = write(earlier);
    })
}

/// The line of the last entry that `entry` repeats, if that was not long ago.
fn find_repeated(data: &[u8], entry: &Entry) -> Option<(usize, usize, u64)> {
    let mut end = data.len();
    while end > 0 {
        let start = data[..end - 1].iter().rposition(|b| *b == b'\n');
        let start = start.map_or(0, |newline| newline + 1);
        if let Ok(earlier) = serde_json::from_slice::<Entry>(&data[start..end]) {
            // The lines are in the order of their times.
            if earlier.time + REPEATED < entry.time {
                return None;
            }
            if entry.repeats(&earlier) {
                return Some((start, end, earlier.times));
            }
        }
        end = start;
    }
    None
}

/// The latest lines of every connection, with the same space for each. When there are so
/// many connections that no line fits into its share, the latest lines of all.
fn shares(data: &[u8], size: usize) -> Vec<u8> {
    let lines: Vec<(&[u8], String)> = data
        .split_inclusive(|b| *b == b'\n')
        .filter_map(|line| {
            let entry: Entry = serde_json::from_slice(line).ok()?;
            Some((line, entry.connection))
        })
        .collect();
    let mut left: HashMap<&str, usize> = lines.iter().map(|(_, c)| (c.as_str(), 0)).collect();
    let share = size / left.len().max(1);
    left.values_mut().for_each(|left| *left = share);
    let mut kept: Vec<&[u8]> = Vec::new();
    for (line, connection) in lines.iter().rev() {
        let left = left.entry(connection).or_default();
        // Once one does not fit, older ones would leave a gap.
        *left = left.checked_sub(line.len()).unwrap_or_default();
        if *left > 0 {
            kept.push(line);
        }
    }
    if kept.is_empty() {
        let mut left = size;
        let latest = lines.iter().rev().map(|(line, _)| *line);
        kept.extend(latest.map_while(|line| {
            left = left.checked_sub(line.len())?;
            Some(line)
        }));
    }
    kept.reverse();
    kept.concat()
}

/// The latest entries, oldest first.
pub fn read(store: &Store, limit: usize) -> io::Result<Vec<Entry>> {
    let _lock = store.lock(false).map_err(io::Error::other)?;
    let mut entries = Vec::new();
    for kind in Kind::ALL {
        entries.extend(read_file(&store.dir().join(kind.file()))?);
    }
    entries.sort_by_key(|e| e.time);
    Ok(entries.split_off(entries.len().saturating_sub(limit)))
}

/// How much of the end of a file is looked at for new entries.
const END: u64 = 64 * 1024;
/// How much later an entry can be written than one that happened after it.
const LATE: u64 = 5 * 1_000_000;

/// Finds what is new in the log, for somebody who listens. Without connections and settings.
pub struct Recent {
    /// The ends of the files, and how the files were then.
    ends: [(Vec<Entry>, Option<Stamp>); 2],
    /// The time of the latest entry.
    latest: u64,
}

/// How long and how old a file was when it was read.
#[derive(Clone, Copy)]
struct Stamp {
    length: u64,
    changed: SystemTime,
    /// The clock of a file goes in steps, and an entry that is counted again keeps the length.
    /// So a file that was just changed can change once more and look the same.
    is_sure: bool,
}

/// No file has a clock with longer steps.
const STEP: Duration = Duration::from_secs(2);

impl Stamp {
    fn is_still(self, now: Option<Self>) -> bool {
        let is_same = |now: Self| (now.length, now.changed) == (self.length, self.changed);
        self.is_sure && now.is_some_and(is_same)
    }
}

impl Recent {
    const KINDS: [Kind; 2] = [Kind::Action, Kind::Other];

    pub fn from_now(store: &Store) -> io::Result<Self> {
        let mut recent = Self {
            ends: Default::default(),
            latest: 0,
        };
        recent.new_entries(store)?;
        Ok(recent)
    }

    /// Those since the last time, oldest first.
    pub fn new_entries(&mut self, store: &Store) -> io::Result<Vec<Entry>> {
        self.new_entries_at(store, SystemTime::now())
    }

    fn new_entries_at(&mut self, store: &Store, now: SystemTime) -> io::Result<Vec<Entry>> {
        let mut new = Vec::new();
        for (kind, (known, stamp)) in Self::KINDS.into_iter().zip(&mut self.ends) {
            let file = store.dir().join(kind.file());
            let found = stamp_of(&file, now)?;
            let is_still = match *stamp {
                Some(stamp) => stamp.is_still(found),
                None => found.is_none(),
            };
            if is_still {
                continue;
            }
            let _lock = lock_to_read(store)?;
            // Before reading, so that what comes later is another stamp.
            *stamp = stamp_of(&file, now)?;
            let end = read_end(&file)?;
            let is_new = |e: &&Entry| e.time + LATE > self.latest && !known.contains(e);
            new.extend(end.iter().filter(is_new).cloned());
            *known = end;
        }
        new.sort_by_key(|e| e.time);
        self.latest = new.last().map_or(self.latest, |e| self.latest.max(e.time));
        Ok(new)
    }
}

fn lock_to_read(store: &Store) -> io::Result<fs::File> {
    store.lock_within(false, LOCK).map_err(io::Error::other)
}

fn stamp_of(file: &Path, now: SystemTime) -> io::Result<Option<Stamp>> {
    match fs::metadata(file) {
        Ok(about) => {
            let changed = about.modified()?;
            // One from a later time was written before the clock was set back.
            let age = now
                .duration_since(changed)
                .unwrap_or_else(|later| later.duration());
            Ok(Some(Stamp {
                length: about.len(),
                changed,
                is_sure: age >= STEP,
            }))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn read_end(file: &Path) -> io::Result<Vec<Entry>> {
    let mut file = match fs::File::open(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        file => file?,
    };
    let start = file.metadata()?.len().saturating_sub(END);
    file.seek(SeekFrom::Start(start))?;
    let mut data = Vec::new();
    io::Read::read_to_end(&mut file, &mut data)?;
    // The first line can be cut off, and is no entry then.
    let lines = data.split(|b| *b == b'\n');
    Ok(lines
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect())
}

fn read_file(file: &Path) -> io::Result<Vec<Entry>> {
    let data = match fs::read(file) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    // A line cut off by a crash is skipped.
    let lines = data.split(|b| *b == b'\n');
    Ok(lines
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::state::temporary;

    const MINUTE: u64 = REPEATED / 10;

    fn entry(time: u64, connection: &str, action: &str) -> Entry {
        Entry {
            time,
            connection: connection.into(),
            app: "App".into(),
            action: action.into(),
            result: "x".into(),
            times: 1,
        }
    }

    fn got(store: &Store) -> Vec<(u64, String, u64)> {
        let entries = read(store, 1000).unwrap();
        let short = |e: Entry| (e.time, format!("{} {}", e.connection, e.action), e.times);
        entries.into_iter().map(short).collect()
    }

    #[test]
    fn a_busy_connection_keeps_only_its_own_share() {
        let store = temporary();
        let write = |n, connection| {
            add(&store, Kind::Action, entry(n, connection, "tap"), 2000).unwrap();
        };
        write(0, "quiet");
        for n in 1..1000 {
            write(n, "busy");
        }
        let size = fs::metadata(store.dir().join(Kind::Action.file())).unwrap();
        assert!(size.len() <= 2000);
        let entries = got(&store);
        assert_eq!(entries[0], (0, "quiet tap".into(), 1));
        assert!(entries.len() > 5);
        // The latest ones, without a gap.
        let first = 1000 - (entries.len() as u64 - 1);
        let times: Vec<_> = entries[1..].iter().map(|e| e.0).collect();
        assert_eq!(times, (first..1000).collect::<Vec<_>>());
    }

    #[test]
    fn many_connections_with_one_entry_each_do_not_empty_the_log() {
        let store = temporary();
        for n in 0..1000 {
            let one = entry(n, &format!("connection-{n}"), "tap");
            add(&store, Kind::Action, one, 2000).unwrap();
            let last = got(&store).pop().map(|e| e.0);
            assert_eq!(last, Some(n));
        }
        let size = fs::metadata(store.dir().join(Kind::Action.file())).unwrap();
        assert!(size.len() <= 2000);
        let times: Vec<_> = got(&store).iter().map(|e| e.0).collect();
        assert!(times.len() > 5);
        // The latest ones, without a gap.
        assert_eq!(times, (1000 - times.len() as u64..1000).collect::<Vec<_>>());
    }

    #[test]
    fn only_what_is_new_is_found_and_only_once() {
        let store = temporary();
        let write = |kind, time, action: &str| {
            add(&store, kind, entry(time, "a", action), MAX_SIZE).unwrap();
        };
        write(Kind::Action, 1, "before");
        let mut recent = Recent::from_now(&store).unwrap();
        let mut found = || {
            let new = recent.new_entries(&store).unwrap();
            new.into_iter().map(|e| e.action).collect::<Vec<_>>()
        };
        assert!(found().is_empty());
        write(Kind::Login, 2, "login");
        assert!(found().is_empty());
        write(Kind::Action, 4, "tap");
        write(Kind::Other, 3, "refused");
        assert_eq!(found(), ["refused", "tap"]);
        // Counted with the one before, and written a little late.
        write(Kind::Other, 5, "refused");
        write(Kind::Action, 2, "late");
        assert_eq!(found(), ["late", "refused"]);
        assert!(found().is_empty());
        // More than is looked at.
        for n in 0..2000 {
            write(Kind::Action, 10 + n, "tap");
        }
        assert!(found().len() > 100);
        assert!(found().is_empty());
    }

    /// With the same length and time as before, as after two writes in one step of the clock.
    #[test]
    fn an_entry_is_found_when_its_file_looks_the_same() {
        let store = temporary();
        let changed = SystemTime::now();
        let file = store.dir().join(Kind::Other.file());
        let write = |time| {
            add(&store, Kind::Other, entry(time, "a", "refused"), MAX_SIZE).unwrap();
            let open = fs::File::options().write(true).open(&file).unwrap();
            open.set_modified(changed).unwrap();
            fs::metadata(&file).unwrap().len()
        };
        let mut recent = Recent::from_now(&store).unwrap();
        let mut found = |after| {
            let now = changed + Duration::from_secs(after);
            let new = recent.new_entries_at(&store, now).unwrap();
            new.into_iter().map(|e| e.time).collect::<Vec<_>>()
        };
        let length = write(1);
        assert_eq!(found(0), [1]);
        assert_eq!(write(2), length);
        assert_eq!(found(1), [2]);
        assert!(found(1).is_empty());
        // Once it is old enough, it is read one last time.
        assert!(found(3).is_empty());
        assert_eq!(write(3), length);
        assert!(found(10).is_empty(), "it was read again for nothing");
    }

    #[test]
    fn repeated_looks_and_refusals_are_counted() {
        let store = temporary();
        let write = |kind, time, connection, action| {
            add(&store, kind, entry(time, connection, action), 1000).unwrap();
        };
        write(Kind::Login, 0, "a", "connect");
        write(Kind::Action, 1, "a", "tap");
        write(Kind::Action, 2, "a", "tap");
        for n in 3..1000 {
            write(Kind::Other, n, "a", ["look", "tap"][n as usize % 2]);
        }
        write(Kind::Other, 1000, "b", "look");
        assert_eq!(
            got(&store),
            [
                (0, "a connect".into(), 1),
                (1, "a tap".into(), 1),
                (2, "a tap".into(), 1),
                (998, "a look".into(), 498),
                (999, "a tap".into(), 499),
                (1000, "b look".into(), 1),
            ]
        );
        // Neither has a connection, but these are two invitations.
        for name in ["One", "Two", "One"] {
            let app = name.into();
            let one = Entry {
                app,
                ..entry(1001, "-", "invitation")
            };
            add(&store, Kind::Other, one, 1000).unwrap();
        }
        let two = read(&store, 2).unwrap().into_iter();
        assert_eq!(
            two.map(|e| (e.app, e.times)).collect::<Vec<_>>(),
            [("Two".into(), 1), ("One".into(), 2)]
        );
        // Later it is a new entry.
        write(Kind::Other, 999 + 10 * MINUTE + 1, "a", "tap");
        let last = got(&store).pop().unwrap();
        assert_eq!((last.1.as_str(), last.2), ("a tap", 1));
        assert_eq!(read(&store, 2).unwrap().len(), 2);
    }

    #[test]
    fn what_could_not_be_written_comes_later_with_its_own_time() {
        let store = temporary();
        let other = Store::open(store.dir()).unwrap();
        let write = |kind, action| write(&store, kind, "a", "App", action, "x");
        let actions = |entries: Vec<Entry>| -> Vec<_> {
            assert!(entries.is_sorted_by_key(|e| e.time));
            entries.into_iter().map(|e| e.action).collect()
        };
        let lock = other.lock(true).unwrap();
        let before = store.now_exactly();
        write(Kind::Action, "tap");
        write(Kind::Login, "connect");
        write(Kind::Other, "look");
        let after = store.now_exactly();
        drop(lock);
        assert_eq!(read(&store, 10).unwrap(), []);
        // With the next one, whatever that is, and only once.
        write(Kind::Other, "tools");
        write(Kind::Action, "swipe");
        let entries = read(&store, 10).unwrap();
        let time = u128::from(entries[0].time);
        assert!((before.as_micros()..after.as_micros()).contains(&time));
        assert_eq!(actions(entries), ["tap", "connect", "tools", "swipe"]);

        // A server that ends writes nothing more.
        let lock = other.lock(true).unwrap();
        write(Kind::Action, "scroll");
        drop(lock);
        finish(&store);
        assert_eq!(actions(read(&store, 1).unwrap()), ["scroll"]);
        assert!(held_back(&store).0.iter().all(|w| w.all().is_empty()));
    }

    #[test]
    fn only_so_many_wait_and_the_others_are_counted() {
        let store = temporary();
        let most = HELD_BACK as u64;
        let wait = |kind, time| {
            let entry = entry(time, "a", "tap");
            held_back(&store).of(kind).unwrap().add(entry);
        };
        wait(Kind::Login, 0);
        (1..=most + 3).for_each(|n| wait(Kind::Action, n));
        // It cannot be written, and more comes.
        let file = store.dir().join(Kind::Action.file());
        fs::create_dir(&file).unwrap();
        assert!(add(&store, Kind::Action, entry(0, "a", "tap"), MAX_SIZE).is_err());
        wait(Kind::Action, most + 4);
        fs::remove_dir(&file).unwrap();
        add(
            &store,
            Kind::Action,
            entry(most + 5, "a", "swipe"),
            MAX_SIZE,
        )
        .unwrap();
        let all = got(&store);
        assert_eq!(all.len(), HELD_BACK + 3);
        // Taking control is not pushed out by an agent.
        assert_eq!(all[..2], [(0, "a tap".into(), 1), (1, "a tap".into(), 1)]);
        let last = [
            (most, "a tap".into(), 1),
            (most + 4, format!("- {LOST}"), 4),
            (most + 5, "a swipe".into(), 1),
        ];
        assert_eq!(all[HELD_BACK..], last);
    }

    /// A file with space for only so many more bytes.
    struct Full {
        file: io::Cursor<Vec<u8>>,
        most: usize,
    }

    impl Write for Full {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            let left = self.most - usize::try_from(self.file.position()).unwrap();
            self.file.write(&data[..data.len().min(left)])
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Full {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.file.seek(to)
        }
    }

    impl Log for Full {
        fn cut(&mut self, length: u64) -> io::Result<()> {
            self.file.get_mut().truncate(length.try_into().unwrap());
            Ok(())
        }
    }

    #[test]
    fn a_full_disk_leaves_the_end_as_it_was() {
        for (at, earlier) in [(4, "two\nthree\n"), (14, "")] {
            for more in 0..5 {
                let before = b"one\ntwo\nthree\n".to_vec();
                let mut file = Full {
                    most: before.len() + more,
                    file: io::Cursor::new(before.clone()),
                };
                let new = format!("{earlier}four\n");
                let written = write_end(&mut file, at, new.as_bytes(), earlier.as_bytes());
                assert!(written.is_err());
                assert_eq!(file.file.into_inner(), before, "{at} {more}");
            }
        }
    }

    /// Whoever looks waits for the log, and a new file waits for the disk.
    #[test]
    fn counting_a_repeated_look_makes_no_new_file() {
        let store = temporary();
        let new = store.dir().join(format!("{}.new", Kind::Other.file()));
        fs::create_dir(&new).unwrap();
        for (time, action) in [(1, "look"), (2, "tap"), (3, "look")] {
            add(&store, Kind::Other, entry(time, "a", action), MAX_SIZE).unwrap();
        }
        assert_eq!(
            got(&store),
            [(2, "a tap".into(), 1), (3, "a look".into(), 2)]
        );
    }

    /// Older entries have to be written again then, not only the new one.
    #[test]
    fn a_write_that_fails_leaves_the_earlier_entries() {
        for (kind, action) in [(Kind::Login, "connect"), (Kind::Action, "tap")] {
            let store = temporary();
            let most = 1000;
            for (n, other) in [action, "b", "c"].into_iter().enumerate() {
                add(&store, kind, entry(n as u64, "a", other), most).unwrap();
            }
            let file = store.dir().join(kind.file());
            let before = fs::read(&file).unwrap();
            let most = most.min(before.len());
            // Nothing new can be written.
            let new = store.dir().join(format!("{}.new", kind.file()));
            fs::create_dir(&new).unwrap();
            assert!(add(&store, kind, entry(9, "a", action), most).is_err());
            assert_eq!(fs::read(&file).unwrap(), before);
            fs::remove_dir(&new).unwrap();
            add(&store, kind, entry(9, "a", action), most).unwrap();
            let last = got(&store).pop().unwrap();
            assert_eq!(last, (9, format!("a {action}"), 1));
        }
    }

    #[test]
    fn a_line_that_was_cut_off_is_skipped() {
        let store = temporary();
        let file = store.dir().join(Kind::Other.file());
        add(&store, Kind::Other, entry(1, "a", "look"), 1000).unwrap();
        let mut data = fs::read(&file).unwrap();
        data.extend(br#"{"time":2,"conn"#);
        fs::write(&file, data).unwrap();
        add(&store, Kind::Other, entry(3, "a", "tap"), 1000).unwrap();
        add(&store, Kind::Other, entry(4, "a", "look"), 1000).unwrap();
        assert_eq!(
            got(&store),
            [(3, "a tap".into(), 1), (4, "a look".into(), 2)]
        );
    }
}
