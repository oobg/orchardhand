//! What agents did. Never what was on the screen, what was typed or where was
//! tapped, and no error texts, because those can quote the screen.

use std::{
    fs, io,
    io::{BufRead, Write},
    path::Path,
};

use serde::{Deserialize, Serialize};

use super::{private, state::Store};

/// Two files of this size are kept: the current one and the one before.
const MAX_SIZE: u64 = 1024 * 1024;
const CURRENT: &str = "activity.jsonl";
const OLDER: &str = "activity.old.jsonl";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Seconds since 1970.
    pub time: u64,
    pub connection: String,
    pub app: String,
    pub action: String,
    pub result: String,
}

pub fn write(store: &Store, connection: &str, app: &str, action: &str, result: &str) {
    let entry = Entry {
        time: store.now(),
        connection: connection.into(),
        app: app.into(),
        action: action.into(),
        result: result.into(),
    };
    if let Err(e) = append(store, &entry, MAX_SIZE) {
        eprintln!("warning: cannot write the activity log: {e}");
    }
}

fn append(store: &Store, entry: &Entry, max_size: u64) -> io::Result<()> {
    let _lock = store.lock(true).map_err(io::Error::other)?;
    let file = store.dir().join(CURRENT);
    if fs::metadata(&file).is_ok_and(|m| m.len() >= max_size) {
        fs::rename(&file, store.dir().join(OLDER))?;
    }
    let mut line = serde_json::to_vec(entry)?;
    line.push(b'\n');
    let mut file = private::options().append(true).create(true).open(file)?;
    file.write_all(&line)
}

/// The latest entries, oldest first.
pub fn read(store: &Store, limit: usize) -> io::Result<Vec<Entry>> {
    let _lock = store.lock(false).map_err(io::Error::other)?;
    let mut entries = Vec::new();
    for name in [OLDER, CURRENT] {
        entries.extend(read_file(&store.dir().join(name))?);
    }
    Ok(entries.split_off(entries.len().saturating_sub(limit)))
}

fn read_file(file: &Path) -> io::Result<Vec<Entry>> {
    let file = match fs::File::open(file) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut entries = Vec::new();
    for line in io::BufReader::new(file).lines() {
        // A line cut off by a crash is skipped.
        entries.extend(serde_json::from_str::<Entry>(&line?).ok());
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::state::temporary;

    #[test]
    fn keeps_the_latest_entries_in_limited_space() {
        let store = temporary();
        for n in 0..100 {
            let entry = Entry {
                time: n,
                connection: "c".into(),
                app: "App".into(),
                action: "tap".into(),
                result: "sent".into(),
            };
            append(&store, &entry, 500).unwrap();
        }
        let size = |name| fs::metadata(store.dir().join(name)).unwrap().len();
        assert!(size(CURRENT) < 600 && size(OLDER) < 600);
        let last = read(&store, 3).unwrap();
        assert_eq!(
            last.iter().map(|e| e.time).collect::<Vec<_>>(),
            [97, 98, 99]
        );
    }
}
