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
};

use serde::{Deserialize, Serialize};

use super::{private, state::Store};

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

/// Whoever did it waits for this, also the owner who turns off the screen.
const LOCK: std::time::Duration = std::time::Duration::from_secs(1);

pub fn write(store: &Store, kind: Kind, connection: &str, app: &str, action: &str, result: &str) {
    let entry = Entry {
        time: u64::try_from(store.now_exactly().as_micros()).unwrap_or_default(),
        connection: connection.into(),
        app: app.into(),
        action: action.into(),
        result: result.into(),
        times: 1,
    };
    if let Err(e) = add(store, kind, entry, MAX_SIZE) {
        complain!("warning: cannot write the activity log: {e}");
    }
}

fn add(store: &Store, kind: Kind, mut entry: Entry, max_size: usize) -> io::Result<()> {
    let _lock = store.lock_within(true, LOCK).map_err(io::Error::other)?;
    let mut file = private::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.dir().join(kind.file()))?;
    let mut data = Vec::new();
    io::Read::read_to_end(&mut file, &mut data)?;
    // Where the file differs from what is on disk.
    let mut changed = data.len();
    if kind == Kind::Other
        && let Some((start, end, times)) = find_repeated(&data, &entry)
    {
        entry.times += times;
        data.drain(start..end);
        changed = start;
    }
    if data.last().is_some_and(|b| *b != b'\n') {
        data.push(b'\n'); // the last line was cut off by a crash
        changed = changed.min(data.len() - 1);
    }
    serde_json::to_writer(&mut data, &entry)?;
    data.push(b'\n');
    if data.len() > max_size {
        data = shares(&data, max_size / 2);
        changed = 0;
    }
    file.set_len(changed as u64)?;
    file.seek(SeekFrom::Start(changed as u64))?;
    file.write_all(&data[changed..])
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

/// The latest lines of every connection, with the same space for each.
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
