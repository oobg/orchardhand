//! How `ohand take` learns what became of the input that was running.
//!
//! The command changes the state. Whoever uses the iPhone notices that, which is
//! the server or the background process of the command line, and never both. It then
//! answers in a file of its own, once nothing from before is running any more.
//!
//! Whoever may have left a finger or key down leaves a mark, because nobody else
//! knows. It goes away once the same process hears from the iPhone that it was
//! lifted, or when the owner has looked at the screen.

use std::{
    fs, io,
    io::Write,
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    invite, journal, private,
    state::{STATE, State, Store},
};
use crate::phone::{Error, Result};

const FILE: &str = "handover.json";
/// The mark. It holds the random ID of who left it.
const HELD: &str = "may-be-held";
/// Held by the background process of the command line while it runs.
const COMMANDS_LOCK: &str = "phone.lock";
/// Held as well by a command that only looks, such as `ohand status`. It sends no
/// input, so it has nothing to stop.
pub(crate) const LOOKING_LOCK: &str = "looking.lock";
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
    /// Neither the server nor the background process of the command line runs, so
    /// there was nothing to stop.
    NoServer,
    /// Everything stopped, and nothing is held down.
    Released,
    /// Everything stopped, but a finger or key may still be down.
    NotConfirmed,
    /// The server did not answer in time, or it ended without an answer.
    NoAnswer,
    /// The same for the background process of the command line.
    NoAnswerFromCommands,
}

/// Shows that a server runs, until it is dropped. Two servers would answer for
/// each other, so there can be only one for each folder.
pub fn serve(store: &Store) -> Result<fs::File> {
    let failed = |e: io::Error| Error::Invalid(format!("not started: cannot lock: {e}"));
    let file = open(store).map_err(failed)?;
    // `ohand take` holds the lock for a moment when it looks.
    for _ in 0..20 {
        // Both locks at once, so that nobody takes the files of an earlier server
        // for those of this one.
        let state = store.lock(true)?;
        match file.try_lock() {
            Ok(()) => {
                for old in [FILE, invite::FILE] {
                    forget(store, old)?;
                }
                return Ok(file);
            }
            Err(fs::TryLockError::WouldBlock) => {}
            Err(fs::TryLockError::Error(e)) => return Err(failed(e)),
        }
        drop(state);
        sleep(POLL);
    }
    Err(Error::Invalid(
        "not started: another `ohand serve` runs with the same settings folder".into(),
    ))
}

/// What an earlier server wrote is worth nothing.
fn forget(store: &Store, file: &str) -> Result<()> {
    match fs::remove_file(store.dir().join(file)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(Error::Invalid(format!(
            "not started: cannot delete {file}: {e}"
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
    !open(store).is_ok_and(|file| is_free(&file).is_ok())
}

/// Only looks. A program that this process starts at the same moment has the file open
/// as well, so closing it would not always give the lock back.
fn is_free(file: &fs::File) -> std::result::Result<(), fs::TryLockError> {
    file.try_lock_shared()?;
    let _ = file.unlock();
    Ok(())
}

fn is_used_by_commands(store: &Store) -> bool {
    let is_used = || {
        let is_locked = match fs::File::open(store.dir().join(COMMANDS_LOCK)) {
            Ok(file) => is_free(&file).is_err(),
            Err(e) => e.kind() != io::ErrorKind::NotFound,
        };
        is_locked && !is_only_looked(store)
    };
    // A command that only looks takes the second lock a moment after the first, so
    // one look is not enough.
    (0..5).all(|i| {
        if i > 0 {
            sleep(POLL / 2);
        }
        is_used()
    })
}

fn is_only_looked(store: &Store) -> bool {
    fs::File::open(store.dir().join(LOOKING_LOCK))
        .is_ok_and(|file| matches!(is_free(&file), Err(fs::TryLockError::WouldBlock)))
}

/// Whether something may still be pressed, whoever left it. Also when nobody can
/// tell.
pub fn may_be_held(dir: &Path) -> bool {
    !matches!(fs::symlink_metadata(dir.join(HELD)), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// From now on something may be down. A mark that is there already stays.
pub(crate) fn mark_held(dir: &Path, holder: Uuid) {
    let mark = private::options()
        .write(true)
        .create_new(true)
        .open(dir.join(HELD))
        .and_then(|mut file| file.write_all(holder.to_string().as_bytes()));
    match mark {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
            eprintln!("warning: cannot remember that a finger may be down: {e}");
        }
        _ => {}
    }
}

/// Nothing is down any more, as far as `holder` knows.
pub(crate) fn unmark_held(dir: &Path, holder: Uuid) {
    let file = dir.join(HELD);
    if fs::read_to_string(&file).is_ok_and(|mark| mark == holder.to_string()) {
        let _ = fs::remove_file(file);
    }
}

/// What `holder` learned about its own inputs.
pub(crate) fn note_released(dir: &Path, holder: Uuid, released: bool) {
    if released {
        unmark_held(dir, holder);
    } else {
        mark_held(dir, holder);
    }
}

/// The owner has looked at the screen, and nothing is pressed.
pub fn checked(store: &Store) -> Result<()> {
    match fs::remove_file(store.dir().join(HELD)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(Error::Invalid(format!("cannot delete {HELD}: {e}")))
        }
        _ => Ok(()),
    }
}

/// `released`: nothing from this process is held down.
pub fn answer(store: &Store, take: u64, released: bool) {
    note_released(store.dir(), store.holder, released);
    let released = released && !may_be_held(store.dir());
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
    serde_json::from_slice(&store.whole(FILE).ok()?).ok()
}

/// Whether the iPhone confirmed that nothing is held down after this take, which
/// is the latest one. `None` until everything has stopped.
pub fn released(store: &Store, take: u64) -> Option<bool> {
    read(store)
        .filter(|answer| answer.take == take)
        .map(|answer| answer.released)
}

/// Gives control to the owner, who asks for it on this computer.
pub fn take(store: &Store) -> Result<Take> {
    take_from(store, "owner")
}

/// The same. The activity log shows what it came `from`.
pub fn take_from(store: &Store, from: &str) -> Result<Take> {
    let earlier = read(store).map(|answer| answer.id);
    let (count, is_new) = store.update(|s| s.take())?;
    if is_new {
        journal::write(
            store,
            journal::Kind::Login,
            "-",
            from,
            "control.taken",
            "ok",
        );
    }
    Ok(Take { count, earlier })
}

/// Whether nobody can send an input because the state cannot be read. When there is no
/// state, commands go on with the defaults.
pub fn is_blocked(dir: &Path) -> bool {
    match fs::read(dir.join(STATE)) {
        Ok(data) => serde_json::from_slice::<State>(&data).is_err(),
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// What the owner has to know when taking control failed because of `why`.
pub fn not_taken(dir: &Path, why: &Error) -> Error {
    let had_control = || {
        let data = fs::read(dir.join(STATE)).ok()?;
        Some(serde_json::from_slice::<State>(&data).ok()?.is_taken())
    };
    Error::Invalid(if is_blocked(dir) {
        format!(
            "agents can send no input now, but you do not have control yet. Look at the iPhone, \
             because this cannot tell whether something is still pressed. {why}"
        )
    } else if had_control() == Some(true) {
        format!(
            "you had control already, and agents can do nothing until `ohand give`. But this \
             cannot tell whether everything stopped: {why}"
        )
    } else {
        format!(
            "you do NOT have control, and agents may go on. To stop them now, end `ohand serve` \
             and run `ohand stop`. {why}"
        )
    })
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

/// Waits until everything from before this take has stopped.
pub fn wait(store: &Store, take: &Take, longest: Duration) -> LetGo {
    wait_and_tell(store, take, longest, || {})
}

/// `waits` is called once, when somebody runs who has not answered yet.
pub fn wait_and_tell(store: &Store, take: &Take, longest: Duration, waits: impl FnOnce()) -> LetGo {
    let mut waits = Some(waits);
    let begin = Instant::now();
    let mut silent = None;
    loop {
        // Looked at before the answer, which is there before they end.
        let is_running = if is_served(store) {
            silent = Some(LetGo::NoAnswer);
            true
        } else if is_used_by_commands(store) {
            silent = Some(LetGo::NoAnswerFromCommands);
            true
        } else {
            false
        };
        match read(store) {
            Some(answer) if answer.take >= take.count && Some(answer.id) != take.earlier => {
                return if answer.released {
                    LetGo::Released
                } else {
                    LetGo::NotConfirmed
                };
            }
            _ if !is_running || begin.elapsed() > longest => {
                return match silent {
                    Some(silent) => silent,
                    None if may_be_held(store.dir()) => LetGo::NotConfirmed,
                    None => LetGo::NoServer,
                };
            }
            _ => {
                if let Some(waits) = waits.take() {
                    waits();
                }
                sleep(POLL);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_look_does_not_keep_a_lock() {
        let store = super::super::state::temporary();
        let file = open(&store).unwrap();
        // As a program has it that this process starts at the same moment.
        let _open = file.try_clone().unwrap();
        is_free(&file).unwrap();
        drop(file);
        assert!(open(&store).unwrap().try_lock().is_ok());
    }
}
