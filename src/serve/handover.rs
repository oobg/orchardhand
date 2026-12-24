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
use uuid::Uuid;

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
    /// Random, so that no two answers are the same. The count alone is not
    /// enough: it starts over when the owner deletes a damaged state.
    id: Uuid,
}

/// The owner has taken control. [`wait`] says what became of it.
pub struct Take {
    /// How often that has happened.
    pub count: u64,
    /// The answer that was there before.
    earlier: Option<Uuid>,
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
            Ok(()) => {
                forget(store)?;
                return Ok(file);
            }
            Err(fs::TryLockError::WouldBlock) => sleep(POLL),
            Err(fs::TryLockError::Error(e)) => return Err(failed(e)),
        }
    }
    Err(Error::Invalid(
        "not started: another `ohand serve` runs with the same settings folder".into(),
    ))
}

/// The answers of an earlier server are worth nothing.
fn forget(store: &Store) -> Result<()> {
    let _lock = store.lock(true)?;
    match fs::remove_file(store.dir().join(FILE)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(Error::Invalid(format!(
            "not started: cannot delete {FILE}: {e}"
        ))),
        _ => Ok(()),
    }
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
    let answer = Answer {
        take,
        released,
        id: Uuid::new_v4(),
    };
    let save = || {
        let _lock = store.lock(true).map_err(io::Error::other)?;
        store.replace(FILE, &serde_json::to_vec(&answer)?)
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

/// Whether the iPhone confirmed that nothing is held down after this take, which
/// is the latest one. `None` until everything has stopped.
pub fn released(store: &Store, take: u64) -> Option<bool> {
    read(store)
        .filter(|answer| answer.take == take)
        .map(|answer| answer.released)
}

/// Gives control to the owner.
pub fn take(store: &Store) -> Result<Take> {
    let earlier = read(store).map(|answer| answer.id);
    let (count, is_new) = store.update(|s| s.take())?;
    if is_new {
        owner_did(store, "control.taken", "ok");
    }
    Ok(Take { count, earlier })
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
pub fn wait(store: &Store, take: &Take, longest: Duration) -> LetGo {
    let begin = Instant::now();
    loop {
        match read(store) {
            Some(answer) if answer.take >= take.count && Some(answer.id) != take.earlier => {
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
