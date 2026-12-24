//! How `ohand take` learns what the server did about it.
//!
//! The command changes the state, which the server notices. The server then
//! answers in a file of its own, once nothing from before is running any more.

use std::{
    fs, io,
    thread::sleep,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use super::{journal, private, state::Store};
use crate::phone::{Error, Result};

const FILE: &str = "handover.json";
/// Held by the background process of the command line while it runs.
const COMMANDS_LOCK: &str = "phone.lock";
const POLL: Duration = Duration::from_millis(50);

#[derive(Serialize, Deserialize)]
struct Answer {
    /// The latest take that this is about.
    take: u64,
    released: bool,
}

/// What became of the input that was running.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LetGo {
    /// Nothing that uses the iPhone runs, so there was nothing to stop.
    NoServer,
    /// No server runs, but the background process of the command line does. It
    /// follows the same settings but gives no answer.
    OnlyCommands,
    /// Everything stopped, and nothing is held down.
    Released,
    /// Everything stopped, but a finger or key may still be down.
    NotConfirmed,
    /// The server did not answer in time.
    NoAnswer,
}

/// Shows that a server runs, until it is dropped. Two servers would answer for
/// each other, so there can be only one for each folder.
pub fn serve(store: &Store) -> Result<fs::File> {
    let failed = |e: io::Error| Error::Invalid(format!("not started: cannot lock: {e}"));
    let file = open(store).map_err(failed)?;
    // `ohand take` holds the lock for a moment when it looks.
    for _ in 0..20 {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) => sleep(POLL),
            Err(fs::TryLockError::Error(e)) => return Err(failed(e)),
        }
    }
    Err(Error::Invalid(
        "not started: another `ohand serve` runs with the same settings folder".into(),
    ))
}

fn open(store: &Store) -> io::Result<fs::File> {
    private::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.dir().join("serve.lock"))
}

pub fn is_served(store: &Store) -> bool {
    // When in doubt, wait for an answer.
    !open(store).is_ok_and(|file| file.try_lock_shared().is_ok())
}

fn is_used_by_commands(store: &Store) -> bool {
    match fs::File::open(store.dir().join(COMMANDS_LOCK)) {
        Ok(file) => file.try_lock_shared().is_err(),
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

pub fn answer(store: &Store, take: u64, released: bool) {
    let save = || {
        let _lock = store.lock(true).map_err(io::Error::other)?;
        store.replace(FILE, &serde_json::to_vec(&Answer { take, released })?)
    };
    if let Err(e) = save() {
        eprintln!("warning: cannot tell `ohand take` that everything stopped: {e}");
    }
}

fn read(store: &Store) -> Option<Answer> {
    let _lock = store.lock(false).ok()?;
    let data = fs::read(store.dir().join(FILE)).ok()?;
    serde_json::from_slice(&data).ok()
}

/// Whether the iPhone confirmed that nothing is held down after this take.
/// `None` until everything has stopped.
pub fn released(store: &Store, take: u64) -> Option<bool> {
    read(store)
        .filter(|answer| answer.take >= take)
        .map(|answer| answer.released)
}

/// Gives control to the owner. Returns the number of this take.
pub fn take(store: &Store) -> Result<u64> {
    let (take, new) = store.update(|s| s.take())?;
    if new {
        owner_did(store, "control.taken", "ok");
    }
    Ok(take)
}

/// Returns control to the agents. `false` when they had it already.
pub fn give(store: &Store) -> Result<bool> {
    let given = store.update(|s| s.give())?;
    if given {
        owner_did(store, "control.returned", "ok");
    }
    Ok(given)
}

/// Notes in the activity log what the owner changed.
pub fn owner_did(store: &Store, what: &str, result: &str) {
    journal::write(store, journal::Kind::Login, "-", "owner", what, result);
}

/// Waits until the server has stopped everything from before this take.
pub fn wait(store: &Store, take: u64, longest: Duration) -> LetGo {
    let begin = Instant::now();
    loop {
        match read(store) {
            Some(answer) if answer.take >= take => {
                return if answer.released {
                    LetGo::Released
                } else {
                    LetGo::NotConfirmed
                };
            }
            _ if !is_served(store) => {
                return if is_used_by_commands(store) {
                    LetGo::OnlyCommands
                } else {
                    LetGo::NoServer
                };
            }
            _ if begin.elapsed() > longest => return LetGo::NoAnswer,
            _ => sleep(POLL),
        }
    }
}
