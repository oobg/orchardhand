//! How `ohand take` learns what the server did about it.
//!
//! The command changes the state, which the server notices. The server then
//! answers in a file of its own, once nothing from before is running any more.

use std::{
    fs, io,
    io::Write,
    thread::sleep,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use super::{private, state::Store};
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

fn is_served(store: &Store) -> bool {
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
        let new = store.dir().join("handover.new");
        let mut file = private::options()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&new)?;
        file.write_all(&serde_json::to_vec(&Answer { take, released })?)?;
        drop(file);
        fs::rename(new, store.dir().join(FILE))
    };
    if let Err(e) = save() {
        eprintln!("warning: cannot tell `ohand take` that everything stopped: {e}");
    }
}

/// Waits until the server has stopped everything from before this take.
pub fn wait(store: &Store, take: u64, longest: Duration) -> LetGo {
    let begin = Instant::now();
    loop {
        let answer = store.lock(false).ok().and_then(|_lock| {
            let data = fs::read(store.dir().join(FILE)).ok()?;
            serde_json::from_slice::<Answer>(&data).ok()
        });
        match answer {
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
