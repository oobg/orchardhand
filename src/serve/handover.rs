//! How `ohand take` learns what became of the input that was running.
//!
//! The command changes the state. Whoever uses the iPhone notices that, which is
//! the server or the background process of the command line, and never both. It then
//! answers in a file of its own, once nothing from before is running any more.
//!
//! A server with a pretend iPhone can run next to the background process. It answers in
//! another file, which counts only while no background process runs. So each file has
//! one writer at a time, and a late answer never replaces one of somebody else. That
//! needs no lock, which a suspended process could keep from the owner.
//!
//! Every take removes the answers to earlier ones first. Where that fails, the random in the
//! number of each take tells them apart. Older versions only counted, and the count can start
//! over, so [`released`] confirms nothing for a number that looks counted, and nothing
//! that an older version answered.
//! Everybody reads them with [`find`]: [`wait`] for the take of a command, and
//! [`released`] for whoever only knows the state, such as the page.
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
    state::{Keys, Known, Marks, Rights, STATE, State, Store, Taken, is_unique},
    view,
};
use crate::{
    aloud::warn,
    cli::{setup::words::Line, why},
    phone::{Error, Result},
};

const FILE: &str = "handover.json";
/// The same of a server with a pretend iPhone.
const PRETEND_FILE: &str = "handover-pretend.json";
/// The mark. It holds the random ID of who left it.
const HELD: &str = "may-be-held";
/// Held by the background process of the command line while it runs.
const COMMANDS_LOCK: &str = "phone.lock";
/// Held as well by a command that only looks, such as `ohand status`. It sends no
/// input, so it has nothing to stop.
pub(crate) const LOOKING_LOCK: &str = "looking.lock";
/// Held by `ohand invite` for as long as it runs. More than one can hold it.
const INVITING_LOCK: &str = "inviting.lock";
/// How long another program may keep that lock.
const INVITING: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(50);

#[derive(Serialize, Deserialize)]
struct Answer {
    /// The latest take that this is about.
    take: u64,
    released: bool,
    /// Random, so that no two answers are the same. One take can have several.
    id: Uuid,
    /// What was there when this was written. Older versions do not say it.
    marks: Option<Marks>,
}

/// The owner has taken control. [`wait`] says what became of it.
pub struct Take {
    /// The number of this take. 0 when nobody can tell.
    pub count: u64,
    /// Why the settings could not be changed. The owner has control all the same, and
    /// cannot return it before that is solved.
    pub trouble: Option<Error>,
    /// Returns only this take. `None` when the owner had control already, or when the
    /// settings could not be changed.
    pub returns: Option<Returns>,
    /// The answers that were there before.
    earlier: Vec<Uuid>,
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
    /// The settings cannot be read, so nobody can answer.
    Unknown,
}

/// Shows that a server runs, until it is dropped.
pub struct Running(fs::File);

#[cfg(all(test, unix))]
impl Running {
    /// The same open file, as a program has it that this process starts.
    pub fn shared(&self) -> fs::File {
        self.0.try_clone().unwrap()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Closing the file is not enough: a program that this process starts at the same
        // moment has it open as well, until it runs.
        let _ = self.0.unlock();
    }
}

/// Two servers would answer for each other, so there can be only one for each folder.
pub fn serve(store: &Store) -> Result<Running> {
    let failed = |e: io::Error| Error::Invalid(format!("not started: cannot lock: {e}"));
    let file = open(store).map_err(failed)?;
    // `ohand take` holds the lock for a moment when it looks.
    for _ in 0..20 {
        // Both locks at once, so that nobody takes the files of an earlier server
        // for those of this one.
        let state = store.lock(true)?;
        match file.try_lock() {
            Ok(()) => {
                // The background process may have answered in the other one just now.
                if !store.pretends {
                    forget(store, FILE)?;
                }
                for old in [PRETEND_FILE, invite::FILE, view::FILE] {
                    forget(store, old)?;
                }
                return Ok(Running(file));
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
    open_named(store, "serve.lock")
}

fn open_named(store: &Store, name: &str) -> io::Result<fs::File> {
    private::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.dir().join(name))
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
            warn(Line::MayBeHeld, || {
                complain!("warning: cannot remember that a finger may be down: {e}");
            });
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
pub fn checked(dir: &Path) -> Result<()> {
    match fs::remove_file(dir.join(HELD)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(Error::Invalid(format!("cannot delete {HELD}: {e}")))
        }
        _ => Ok(()),
    }
}

/// `released`: nothing from this process is held down.
pub fn answer(store: &Store, take: u64, released: bool) {
    let (file, released) = if store.pretends {
        // Whoever reads it looks whether something may be held down on the real one.
        (PRETEND_FILE, released)
    } else {
        note_released(store.dir(), store.holder, released);
        (FILE, released && !may_be_held(store.dir()))
    };
    let answer = Answer {
        take,
        released,
        id: Uuid::new_v4(),
        marks: Some(store.marks().unwrap_or_default()),
    };
    // Without the lock, which somebody may keep. Only a whole file ever gets its place.
    let new = store.dir().join(format!("{file}.{}.new", answer.id));
    let save = || {
        let mut whole = private::options().write(true).create_new(true).open(&new)?;
        whole.write_all(&serde_json::to_vec(&answer)?)?;
        drop(whole);
        fs::rename(&new, store.dir().join(file)).inspect_err(|_| {
            let _ = fs::remove_file(&new);
        })
    };
    if let Err(e) = save() {
        warn(Line::TakeUnsure, || {
            complain!("warning: cannot tell `ohand take` that everything stopped: {e}");
        });
    }
}

fn read(store: &Store, file: &str) -> Option<Answer> {
    serde_json::from_slice(&store.whole(file).ok()?).ok()
}

/// Right before a take counts. Whoever had to answer an earlier one answers this one too.
pub(super) fn forget_answers(dir: &Path) {
    for file in [FILE, PRETEND_FILE] {
        let _ = fs::remove_file(dir.join(file));
    }
}

/// What is there before a take.
fn earlier(store: &Store) -> Vec<Uuid> {
    let files = [FILE, PRETEND_FILE].into_iter();
    files.filter_map(|f| Some(read(store, f)?.id)).collect()
}

/// The answer that `fits`. The one about the real iPhone goes first.
fn find(store: &Store, fits: impl Fn(&Answer) -> bool) -> Option<Answer> {
    let of = |file| read(store, file).filter(&fits);
    if let Some(answer) = of(FILE) {
        return Some(answer);
    }
    let pretend = of(PRETEND_FILE)?;
    // Only the background process knows when the real iPhone has stopped.
    if is_used_by_commands(store) {
        return None;
    }
    // It may have answered right before it ended.
    of(FILE).or_else(|| {
        let released = pretend.released && !may_be_held(store.dir());
        Some(Answer {
            released,
            ..pretend
        })
    })
}

/// Whether the iPhone confirmed that nothing is held down after this take, which
/// is the latest one, and the owner still has control. `None` until everything has
/// stopped. An older state can come back, so a mark that is there now counts as well.
/// Never `true` when the answer may be about another take with the same number.
pub fn released(store: &Store, take: u64) -> Option<bool> {
    let answer = find(store, |answer| answer.take == take)?;
    // Takes by a mark only add to the number, but each mark is unique too.
    let is_its = |marks: Marks| {
        is_unique(take) || marks.are_there() && store.marks().is_ok_and(|now| now == marks)
    };
    Some(answer.released && answer.marks.is_some_and(is_its) && !may_be_held(store.dir()))
}

/// Whether the answer to this take was that something may still be held down. Unlike
/// [`released`], this is for when the agents have control again: a mark alone is no
/// doubt while one of them taps.
pub fn was_in_doubt(store: &Store, take: u64) -> bool {
    find(store, |answer| answer.take == take).is_some_and(|answer| !answer.released)
}

/// Gives control to the owner, who asks for it on this computer.
pub fn take(store: &Store) -> Result<Take> {
    take_from(store, "owner")
}

/// The same. The activity log shows what it came `from`.
pub fn take_from(store: &Store, from: &str) -> Result<Take> {
    let earlier = earlier(store);
    let taken = store.take().map_err(|why| not_taken(store.dir(), &why))?;
    Ok(note(store, from, earlier, taken))
}

/// The same for a folder that may not be usable for anything else.
pub fn take_in(dir: &Path) -> Result<(Store, Take)> {
    match Store::open_to_take(dir) {
        Ok(store) => take(&store).map(|take| (store, take)),
        Err(why) => {
            let store = Store::unchecked(dir);
            let earlier = earlier(&store);
            let taken = store.take_by_mark(why);
            let taken = taken.map_err(|why| not_taken(dir, &why))?;
            let take = note(&store, "owner", earlier, taken);
            Ok((store, take))
        }
    }
}

/// What an owner who invites an agent has until it is connected.
pub(super) struct Inviting {
    pub take: Take,
    /// What opens the page on the iPhone.
    pub keys: Keys,
    /// The system lets go of it however the command ends. See [`is_inviting`].
    _runs: fs::File,
}

/// Gives control to the owner for as long as an invitation of an agent takes. Unlike
/// [`take`], this needs the settings, because the invitation is in them.
/// Only while the state is for `iphone`.
pub(super) fn take_to_invite(
    store: &Store,
    iphone: &str,
    name: String,
    rights: Rights,
    starts: bool,
) -> Result<Inviting> {
    let failed = |e: io::Error| Error::Invalid(format!("nobody was invited: cannot lock: {e}"));
    let runs = open_named(store, INVITING_LOCK).map_err(failed)?;
    // Before the invitation is there. The server holds it only while it looks.
    let begin = Instant::now();
    loop {
        match runs.try_lock_shared() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if begin.elapsed() < INVITING => sleep(POLL),
            Err(fs::TryLockError::WouldBlock) => {
                return Err(why::INVITING_LOCKED.error(&[&store
                    .dir()
                    .join(INVITING_LOCK)
                    .display()
                    .to_string()]));
            }
            Err(fs::TryLockError::Error(e)) => return Err(failed(e)),
        }
    }
    let earlier = earlier(store);
    let (count, is_new, keys) = store.welcome(iphone, name, rights, starts)?;
    let taken = Taken {
        count: Some(count),
        is_new,
        known: None,
        trouble: None,
    };
    Ok(Inviting {
        take: note(store, "owner", earlier, taken),
        keys,
        _runs: runs,
    })
}

/// Ends the invitation, and the owner keeps control. If it had ended already, control may
/// be with the agents. And while the settings cannot be changed, the server would return
/// it once the command is gone. So this takes it again then, which does not need them.
pub(super) fn keep(store: &Store, inviting: &Inviting) -> Result<()> {
    let count = inviting.take.count;
    if !store
        .update(|s| s.keep_from_welcome(count))
        .unwrap_or(false)
    {
        take(store)?;
    }
    Ok(())
}

/// Whether a command that invites an agent runs. Also when nobody can tell.
pub(super) fn is_inviting(store: &Store) -> bool {
    !open_named(store, INVITING_LOCK).is_ok_and(|file| file.try_lock().is_ok())
}

fn note(store: &Store, from: &str, earlier: Vec<Uuid>, taken: Taken) -> Take {
    if taken.is_new {
        journal::write(
            store,
            journal::Kind::Login,
            "-",
            from,
            "control.taken",
            "ok",
        );
    }
    Take {
        count: taken.count.unwrap_or_default(),
        trouble: taken.trouble,
        returns: taken.known.map(Returns),
        earlier,
    }
}

/// How often the settings are read before this says that they cannot be. While another
/// process replaces the file, Windows does not let anybody read it.
const LOOKS: u32 = 10;
const BETWEEN: Duration = Duration::from_millis(30);

/// Whether the owner has control. `None` when that cannot be read. When there is no
/// state, commands go on with the defaults.
fn has_control(dir: &Path) -> Option<bool> {
    has_control_after(dir, || sleep(BETWEEN))
}

fn has_control_after(dir: &Path, mut pause: impl FnMut()) -> Option<bool> {
    let look = || -> io::Result<bool> {
        let is_marked = Marks::read(dir)?.are_there();
        let read = fs::read(dir.join(STATE)).or_else(|e| Store::check_missing(dir, e));
        let state = match read {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e),
        };
        Ok(is_marked || state.is_taken())
    };
    for _ in 1..LOOKS {
        match look() {
            Ok(known) => return Some(known),
            // The shared lock has already waited for the save.
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return None,
            Err(_) => pause(),
        }
    }
    look().ok()
}

/// Whether nobody can send an input because it cannot be read who has control.
pub fn is_blocked(dir: &Path) -> bool {
    has_control(dir).is_none()
}

/// What the owner has to know when taking control failed because of `why`.
pub fn not_taken(dir: &Path, why: &Error) -> Error {
    let had_control = has_control(dir);
    Error::Invalid(if had_control.is_none() {
        format!(
            "agents can send no input now, but you do not have control yet. Look at the iPhone, \
             because this cannot tell whether something is still pressed. {why}"
        )
    } else if had_control == Some(true) {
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
    given(store, &store.known()?)
}

/// The same for a folder. Opening it may wait, and the owner may take control meanwhile.
pub fn give_in(dir: &Path) -> Result<bool> {
    let (store, returns) = returning(dir)?;
    returns.give(&store)
}

/// Remember the current take before opening the store or waiting for confirmation.
pub fn returning(dir: &Path) -> Result<(Store, Returns)> {
    let known = Store::unchecked(dir).known();
    let store = Store::open(dir)?;
    Ok((store, Returns(known?)))
}

fn given(store: &Store, known: &Known) -> Result<bool> {
    let given = store.give(known)?;
    if given {
        owner_did(store, "control.returned", "ok");
    }
    Ok(given)
}

/// Returns only the control that one take gave the owner, and none that they take later.
pub struct Returns(Known);

impl Returns {
    pub fn give(&self, store: &Store) -> Result<bool> {
        given(store, &self.0)
    }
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
    if take.count == 0 {
        return LetGo::Unknown;
    }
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
        // The owner may have taken control again, also with an older version, and then only
        // the latest take gets an answer. Any other higher number may be from before the
        // state started over.
        let is_latest = |a: &Answer| store.read().is_ok_and(|state| state.takes() == a.take);
        let is_new = |a: &Answer| {
            !take.earlier.contains(&a.id)
                && (a.take == take.count || a.take > take.count && is_latest(a))
        };
        match find(store, is_new) {
            Some(answer) => {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_that_cannot_be_read_for_a_moment_do_not_count_as_blocked() {
        let store = super::super::state::temporary();
        let file = store.dir().join(STATE);
        assert!(!is_blocked(store.dir()));
        let state = fs::read(&file).unwrap();
        fs::write(&file, "{").unwrap();
        assert!(is_blocked(store.dir()));
        let mut looks = 1;
        let known = has_control_after(store.dir(), || {
            looks += 1;
            if looks == LOOKS {
                fs::write(&file, &state).unwrap();
            }
        });
        assert_eq!((known, looks), (Some(false), LOOKS));
        fs::remove_file(&file).unwrap();
        assert!(!is_blocked(store.dir()));
        assert_eq!(has_control(store.dir()), Some(false));
        let marks = store.dir().join("taken");
        fs::create_dir(&marks).unwrap();
        fs::write(marks.join("one"), "").unwrap();
        assert_eq!(has_control(store.dir()), Some(true));
    }

    #[test]
    fn a_take_returns_nothing_that_the_owner_took() {
        let store = super::super::state::temporary();
        let is_taken = || store.read().unwrap().is_taken();
        let returns = take(&store).unwrap().returns.unwrap();
        assert!(returns.give(&store).unwrap());
        assert!(!is_taken());
        // The owner takes it a moment later, or had it a moment before.
        let returns = take(&store).unwrap().returns.unwrap();
        assert!(take(&store).unwrap().returns.is_none());
        assert!(returns.give(&store).is_err());
        assert!(is_taken());
        give(&store).unwrap();
        // The same when their take could not change the settings.
        let returns = take(&store).unwrap().returns.unwrap();
        store.take_by_mark(Error::Invalid("busy".into())).unwrap();
        assert!(returns.give(&store).is_err());
        assert!(is_taken());
    }

    #[cfg(unix)]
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
