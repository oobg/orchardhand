//! What the owner says to a shortcut on the iPhone, and the answer to be read aloud.
//!
//! Some words always work, such as "stop". A preset name, with one text if needed, runs it like
//! `ohand do` without anybody at a terminal, so a step that asks a person is not done.
//! Everything else waits for an agent that the owner chose for this.
//!
//! **A request is never an approval**, and it allows an agent nothing. It can only come
//! through [`routes`] with the key of the shortcut. Nothing that is read from the screen
//! leads here, and no tool for agents makes a request.
//!
//! What was said is only in memory. It is in no log, no event and no error, so nothing
//! here that holds it has a `Debug`.
//!
//! **What was asked for is done at most once.** Whoever hears no answer says it again. So
//! the same words lead to what goes on already, or to the answer that nobody heard.
//!
//! Everything here belongs to the key that it came with, and ends when that is removed or
//! replaced.

use std::{
    collections::{BTreeMap, VecDeque},
    fs, io,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{self, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Semaphore, oneshot},
    time::{Instant, sleep, timeout},
};
use tokio_util::sync::CancellationToken;
use unicode_normalization::UnicodeNormalization;

use self::{
    stop::Stop,
    words::{Said, State as Went},
};
use super::{
    connections::{Claim, read_body},
    handover, journal,
    shortcut::{self, Works},
    state::{self, Store},
};
use crate::{
    check::is_hidden,
    cli::{
        answer::{Answer, Ending},
        help::distance,
        own::{self, Own, Person},
        reason::Code,
        saved::{self, Address},
        setup::words::Language,
        why,
    },
    notices::{Feed, Kind},
    phone::{Error, Result},
};

mod rounds;
mod stop;
mod words;

pub const PATH: &str = "/ask";
/// The hash of the key.
pub const FILE: &str = "ask.key";
/// The agents that the owner chose.
const CHOSEN: &str = "ask-agents.json";
/// Its name in the activity log.
const NAME: &str = "voice";
const MAX_BODY: usize = 4 * 1024;
/// Nobody says more in one go.
const LONGEST: usize = 500;
/// To be read aloud.
const LONGEST_ANSWER: usize = 400;
/// How many requests wait for agents, or are being done by them.
const MOST: usize = 3;
/// How many answers that nobody heard are kept.
const MOST_UNHEARD: usize = 20;
/// How many shortcuts wait for an answer. The others get one at once, so that there are
/// always connections left to stop everything.
const MOST_HEARING: usize = 4;
/// How long agents wait at a time, and a little more.
const LISTENED: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy)]
pub(super) struct Times {
    /// Until the shortcut gets an answer, whatever it is. Siri was reported to give up
    /// after about 10 seconds.
    pub answer: Duration,
    /// How long a request waits for an agent.
    pub kept: Duration,
    /// How long the agent may take.
    pub work: Duration,
    /// How long an answer can be heard.
    pub known: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(8),
            kept: Duration::from_secs(5 * 60),
            work: Duration::from_secs(10 * 60),
            known: Duration::from_secs(10 * 60),
        }
    }
}

// --- The key and the agents ---

/// Makes a key, which replaces the one before. What came with that one ends.
pub fn turn_on(store: &Store) -> Result<String> {
    shortcut::make_key(store, FILE)
}

/// `false` when there was no key. What came with it ends, and no agent is chosen any more.
pub fn turn_off(store: &Store) -> Result<bool> {
    let had_key = shortcut::remove_key(store, FILE)?;
    let _lock = saved::lock(store.dir(), CHOSEN)?;
    match fs::remove_file(store.dir().join(CHOSEN)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(Error::Invalid(format!("cannot remove {CHOSEN}: {e}")))
        }
        _ => Ok(had_key),
    }
}

pub fn is_on(store: &Store) -> bool {
    shortcut::has_key(store.dir(), FILE)
}

/// Whether the iPhone can reach the server for this. `None` when it is off.
pub fn works(store: &Store) -> Option<Works> {
    is_on(store).then(|| Works::at_the_door(store))
}

/// What the owner has to know when it does not work.
pub fn closed(why: &str) -> String {
    format!(
        "the shortcut that asks by voice does not work now. Do not rely on it, whatever it says, \
         also not on \"stop\": {why}"
    )
}

/// What the shortcut has in its address. `take` is the address that takes control.
pub fn address(take: &str, key: &str) -> String {
    let site = take.strip_suffix(shortcut::PATH).unwrap_or(take);
    format!("{site}{PATH}/{key}")
}

/// By ID, with when it was connected, so that it is not another one with this ID.
type Chosen = BTreeMap<String, u64>;

fn chosen(dir: &Path) -> Result<Chosen> {
    match fs::read(dir.join(CHOSEN)) {
        Ok(data) => serde_json::from_slice(&data).map_err(|_| {
            Error::Invalid(format!(
                "{CHOSEN} is damaged, so no agent gets spoken requests; delete it to start over"
            ))
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Chosen::new()),
        Err(e) => Err(Error::Invalid(format!("cannot read {CHOSEN}: {e}"))),
    }
}

/// Its name, when this agent can be chosen.
fn can_be_chosen(store: &Store, id: &str) -> Result<(String, u64)> {
    let state = store.read()?;
    let connection = state.connections.get(id);
    let connection = connection
        .filter(|connection| connection.is_live(store.now()))
        .ok_or_else(|| why::NO_CONNECTION.error(&[]))?;
    if !connection.rights.control {
        return Err(why::CANNOT_CONTROL.error(&[]));
    }
    Ok((connection.name.clone(), connection.created))
}

/// Lets this agent hear what the owner asks for, if the person at the terminal agrees.
/// Returns its name, or `None` when they do not.
pub async fn allow(
    store: &Store,
    id: &str,
    person: Option<&Person>,
    question: impl Fn(&str) -> String,
) -> Result<Option<String>> {
    let person = person.ok_or_else(|| why::ASKING_ALLOWED_AT_TERMINAL.error(&[]))?;
    let is_shown = |c: &char| !c.is_control() && !is_hidden(*c);
    let name: String = can_be_chosen(store, id)?.0;
    let name: String = name.chars().filter(is_shown).collect();
    let answer = person.ask(question(&name)).await;
    if answer.as_deref().map(str::trim) != Some("yes") {
        return Ok(None);
    }
    choose(store, id)?;
    Ok(Some(name))
}

pub(super) fn choose(store: &Store, id: &str) -> Result<()> {
    let (_, created) = can_be_chosen(store, id)?;
    let state = store.read()?;
    let _lock = saved::lock(store.dir(), CHOSEN)?;
    let mut all = chosen(store.dir())?;
    // Those that are gone need no place.
    all.retain(|id, _| state.connections.contains_key(id));
    all.insert(id.to_owned(), created);
    saved::replace(&store.dir().join(CHOSEN), &all)
}

/// `false` when it was not allowed.
pub fn deny(store: &Store, id: &str) -> Result<bool> {
    let _lock = saved::lock(store.dir(), CHOSEN)?;
    let mut all = chosen(store.dir())?;
    let was_there = all.remove(id).is_some();
    if was_there {
        saved::replace(&store.dir().join(CHOSEN), &all)?;
    }
    Ok(was_there)
}

/// The agents that may take requests now. When in doubt, none.
pub fn allowed(store: &Store) -> Vec<String> {
    let (Ok(chosen), Ok(state)) = (chosen(store.dir()), store.read()) else {
        return Vec::new();
    };
    let now = store.now();
    let is_same = |(id, created): &(String, u64)| {
        let connection = state.connections.get(id);
        connection.is_some_and(|c| c.is_live(now) && c.created == *created && c.rights.control)
    };
    chosen.into_iter().filter(is_same).map(|c| c.0).collect()
}

// --- What was said ---

/// Only spaces, letter case and the mark at the end can differ. A name has no spaces, so
/// `-` and `_` stand for them.
fn plain(text: &str) -> String {
    let text: String = text.nfkc().flat_map(char::to_lowercase).collect();
    let end = |c: char| c.is_whitespace() || matches!(c, '.' | '!' | '?' | ',' | '。' | '…');
    let is_space = |c: &char| c.is_whitespace() || matches!(c, '-' | '_');
    let text = text.trim_end_matches(end);
    text.chars().filter(|c| !is_space(c)).collect()
}

/// Keep the original value, including case, punctuation and spaces inside it. Never
/// split a normalized string at a byte offset in the dictation, or parse it as steps.
struct Preset {
    name: String,
    own: Own,
    values: Vec<String>,
}

impl Preset {
    /// A retry must type exactly the same text. `plain` removes every space, so
    /// the first space separates the name from the value without ambiguity.
    fn request(&self) -> String {
        let name = plain(&self.name);
        match self.values.first() {
            Some(value) => format!("{name} {value}"),
            None => name,
        }
    }
}

fn preset(
    dir: &Path,
    all: &[String],
    heard: Heard<'_>,
) -> std::result::Result<Option<Preset>, Said> {
    let load = |name: &String| Own::load(dir, name).map_err(|_| Said::Damaged(name.clone()));
    // A whole name takes precedence over a shorter name followed by text.
    let mut exact = all.iter().filter(|name| plain(name) == heard.name);
    if let Some(name) = exact.next() {
        if exact.next().is_some() {
            return Err(Said::Several);
        }
        return Ok(Some(Preset {
            name: name.clone(),
            own: load(name)?,
            values: vec![],
        }));
    }
    if stop::means(heard.text) == Some(Stop::Unclear) {
        return Err(Said::StopWhat);
    }
    let mut prefixes = BTreeMap::new();
    for (at, _) in heard.text.match_indices(char::is_whitespace) {
        let (before, after) = heard.text.split_at(at);
        if !before.ends_with(char::is_whitespace) {
            prefixes
                .entry(plain(before))
                .or_insert_with(|| after.trim_start());
        }
    }
    let mut found = None;
    for name in all {
        let Some(&text) = prefixes.get(&plain(name)) else {
            continue;
        };
        let own = load(name)?;
        if own.blanks().is_empty() {
            continue;
        }
        // Neither a longer name nor the order on disk should decide what gets typed.
        if found.is_some() {
            return Ok(None);
        }
        found = Some(Preset {
            name: name.clone(),
            own,
            values: vec![text.to_owned()],
        });
    }
    Ok(found)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Always {
    Stop,
    Status,
    Repeat,
}

/// Only whole sentences, and never one that could mean to do something again.
fn always(text: &str) -> Option<Always> {
    if stop::means(text) == Some(Stop::Yes) {
        return Some(Always::Stop);
    }
    // Dictation puts commas where it likes.
    Some(match plain(text).replace(',', "").as_str() {
        "status"
        | "whatareyoudoing"
        | "상태"
        | "뭐해"
        | "지금뭐해"
        | "뭐하고있어"
        | "지금뭐하고있어" => Always::Status,
        "repeat" | "repeatthat" | "sayitagain" | "sayagain" | "다시말해" | "다시말해줘"
        | "다시들려줘" => Always::Repeat,
        _ => return None,
    })
}

fn language(text: &str) -> Language {
    // Dictation gives whole syllables.
    match text.nfc().any(|c| ('가'..='힣').contains(&c)) {
        true => Language::Korean,
        false => Language::English,
    }
}

// --- The requests ---

/// For the shortcut.
#[derive(Clone, Serialize)]
pub(super) struct Reply {
    pub state: Went,
    pub say: String,
}

struct Job {
    id: u64,
    text: String,
    language: Language,
    /// The hash of the key that it came with.
    key: String,
    /// How often the owner had taken control when it was asked for.
    takes: u64,
    until: Instant,
    by: Option<Taken>,
    /// The agent that has it got it before.
    was_given: bool,
    /// The shortcut, while it waits.
    tell: Option<oneshot::Sender<Reply>>,
}

/// By one agent.
struct Taken {
    connection: String,
    until: Instant,
    /// It may have sent something to the iPhone since.
    has_acted: bool,
}

/// An answer that can be heard again for a while.
struct Known {
    /// What it is the end of. 0 is nothing.
    of: u64,
    /// See [`plain`] and [`Preset::request`].
    name: String,
    language: Language,
    reply: Reply,
    key: String,
    until: Instant,
}

struct Running {
    id: u64,
    preset: String,
    /// The normalized name and any verbatim value. Never read aloud.
    request: String,
    cancel: CancellationToken,
}

#[derive(Default)]
struct Board {
    count: u64,
    session: Option<rounds::Session>,
    jobs: VecDeque<Job>,
    running: Option<Running>,
    /// For "repeat".
    last: Option<Known>,
    /// Ends of what may have been done, which nobody heard yet.
    unheard: VecDeque<Known>,
    /// How many agents wait for a request, and when the last one stopped.
    listening: usize,
    listened: Option<Instant>,
}

impl Board {
    fn next_id(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    fn is_heard(&self) -> bool {
        self.listening > 0 || self.listened.is_some_and(|at| at.elapsed() < LISTENED)
    }

    /// Until the owner hears it, saying the same again does nothing again.
    fn keep(&mut self, known: Known) {
        self.unheard.retain(|one| one.name != known.name);
        if self.unheard.len() >= MOST_UNHEARD {
            self.unheard.pop_front();
        }
        self.unheard.push_back(known);
    }

    fn was_heard(&mut self, id: u64) {
        self.unheard.retain(|one| one.of != id);
    }

    fn end(&mut self, at: usize, said: &Said, until: Instant) {
        if let Some(mut job) = self.jobs.remove(at) {
            let reply = said.reply(job.language);
            if let Some(tell) = job.tell.take() {
                let _ = tell.send(reply.clone());
            }
            if self.finish_round(job.id, &reply) {
                return;
            }
            let known = || Known {
                of: job.id,
                name: plain(&job.text),
                language: job.language,
                reply: reply.clone(),
                key: job.key.clone(),
                until,
            };
            self.last = Some(known());
            // The others say that nothing was done, or that the owner stopped it.
            if matches!(said, Said::Agent(_) | Said::Unclear) {
                self.keep(known());
            }
        }
    }
}

/// What the owner said, and with which key.
#[derive(Clone, Copy)]
struct Heard<'a> {
    text: &'a str,
    /// See [`plain`].
    name: &'a str,
    language: Language,
    key: &'a str,
}

/// Something that goes on now.
struct Begun {
    id: u64,
    /// Also identifies a retry from the other shortcut.
    request: String,
    came: oneshot::Receiver<Reply>,
    /// When the end takes too long.
    now: Said,
}

#[derive(Clone)]
pub struct Voice {
    store: Store,
    /// Where the commands of this computer reach the iPhone. `None` for a pretend one.
    address: Option<Address>,
    feed: Feed,
    stop: CancellationToken,
    pub(super) times: Times,
    board: Arc<Mutex<Board>>,
    hearing: Arc<Semaphore>,
}

/// An agent waits for a request until this is dropped.
pub(super) struct Listening(Arc<Mutex<Board>>);

impl Drop for Listening {
    fn drop(&mut self) {
        let mut board = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        board.listening -= 1;
        board.listened = Some(Instant::now());
    }
}

impl Voice {
    pub fn new(
        store: Store,
        address: Option<Address>,
        feed: Feed,
        stop: CancellationToken,
    ) -> Self {
        feed.requests_until(None);
        Self {
            store,
            address,
            feed,
            stop,
            times: Times::default(),
            board: Arc::default(),
            hearing: Arc::new(Semaphore::new(MOST_HEARING)),
        }
    }

    fn board(&self) -> MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends what waited too long, until the server stops.
    pub async fn tend(&self) {
        let tidying = async {
            loop {
                sleep(LOOK).await;
                let mut board = self.board();
                if board.session.is_some()
                    || !board.jobs.is_empty()
                    || board.last.is_some()
                    || !board.unheard.is_empty()
                {
                    self.tidy(&mut board);
                }
            }
        };
        self.stop.run_until_cancelled(tidying).await;
    }

    /// The hash of the key that counts now.
    fn key(&self) -> Option<String> {
        fs::read_to_string(self.store.dir().join(FILE)).ok()
    }

    /// Drops what came with another key, and answers that are too old.
    fn forget(&self, board: &mut Board) {
        let (now, key) = (Instant::now(), self.key());
        let is_ours = |of: &String| key.as_ref() == Some(of);
        board
            .last
            .take_if(|one| !is_ours(&one.key) || now >= one.until);
        let is_known = |one: &Known| is_ours(&one.key) && now < one.until;
        board.unheard.retain(is_known);
        board.jobs.retain_mut(|job| {
            let stays = is_ours(&job.key);
            if !stays && let Some(tell) = job.tell.take() {
                let _ = tell.send(Said::TurnedOff.reply(job.language));
            }
            stays
        });
    }

    /// Drops what is over. A request whose agent was disconnected waits again, but only
    /// when nothing of it can have been done. An agent that may only get no more requests
    /// can still use the iPhone, so nobody else gets the one that it has.
    fn tidy(&self, board: &mut Board) {
        self.check_session(board);
        self.forget(board);
        if board.jobs.is_empty() {
            return self.note_waiting(board);
        }
        let Ok(state) = self.store.read() else {
            // Nobody gets anything meanwhile either.
            return self.note_waiting(board);
        };
        let (now, allowed) = (Instant::now(), allowed(&self.store));
        let is_there = |id: &str| {
            let connection = state.connections.get(id);
            connection.is_some_and(|c| c.is_live(self.store.now()))
        };
        let mut at = 0;
        let mut waits_again = false;
        while let Some(job) = board.jobs.get_mut(at) {
            let is_late = now >= job.until;
            let over = if state.is_taken() || state.takes() != job.takes {
                Some(match &job.by {
                    Some(by) if by.has_acted => Said::Stopped,
                    _ => Said::YouHaveControl,
                })
            } else if let Some(by) = &job.by {
                if allowed.contains(&by.connection) {
                    (now >= by.until).then_some(Said::Unclear)
                } else if by.has_acted || is_there(&by.connection) {
                    Some(Said::Unclear)
                } else if is_late {
                    Some(Said::NobodyCame)
                } else {
                    job.by = None;
                    job.was_given = false;
                    waits_again = true;
                    None
                }
            } else {
                is_late.then_some(Said::NobodyCame)
            };
            match over {
                Some(said) => board.end(at, &said, now + self.times.known),
                None => at += 1,
            }
        }
        self.note_waiting(board);
        if waits_again {
            self.feed.tell(Kind::Asked);
        }
    }

    fn note_waiting(&self, board: &Board) {
        let waiting = board.jobs.iter().filter(|job| job.by.is_none());
        self.feed
            .requests_until(waiting.map(|job| board.deadline(job)).max());
    }

    // --- For agents ---

    pub(super) fn may_answer(&self, connection: &str) -> bool {
        allowed(&self.store).iter().any(|id| id == connection)
    }

    pub(super) fn listen(&self) -> Listening {
        self.board().listening += 1;
        Listening(self.board.clone())
    }

    #[cfg(test)]
    pub(super) fn is_heard(&self) -> bool {
        self.board().listening > 0
    }

    #[cfg(test)]
    pub(super) fn runs(&self) -> bool {
        self.board().running.is_some()
    }

    /// The oldest request, for this agent alone, and whether it was given before. The same
    /// one again while it has done nothing, because the answer with it may have been lost.
    pub(super) fn next(
        &self,
        connection: &str,
    ) -> std::result::Result<Option<(u64, String, bool)>, &'static str> {
        const TAKEN: &str = "the user has control. Wait for control.returned";
        if !self.store.read().is_ok_and(|state| !state.is_taken()) {
            return Err(TAKEN);
        }
        let mut board = self.board();
        self.tidy(&mut board);
        let own = |by: &Taken| by.connection == connection;
        let mut jobs = board.jobs.iter();
        if let Some(job) = jobs.find(|job| job.by.as_ref().is_some_and(own)) {
            return match job.by.as_ref().is_some_and(|by| by.has_acted) {
                true => Err("answer the request that you have first, with iphone_answer_request"),
                false => Ok(Some((job.id, job.text.clone(), true))),
            };
        }
        let Some(job) = board.jobs.iter_mut().find(|job| job.by.is_none()) else {
            return Ok(None);
        };
        job.by = Some(Taken {
            connection: connection.to_owned(),
            until: Instant::now() + self.times.work,
            has_acted: false,
        });
        let next = (job.id, job.text.clone(), job.was_given);
        job.was_given = true;
        self.note_waiting(&board);
        Ok(Some(next))
    }

    /// This agent is about to send something to the iPhone.
    pub(super) fn acts(&self, connection: &str) {
        for job in &mut self.board().jobs {
            if let Some(by) = &mut job.by
                && by.connection == connection
            {
                by.has_acted = true;
            }
        }
    }

    pub(super) fn answer(
        &self,
        connection: &str,
        id: u64,
        text: &str,
    ) -> std::result::Result<(), &'static str> {
        let words: Vec<_> = text
            .split(|c: char| c.is_whitespace() || c.is_control() || is_hidden(c))
            .collect();
        let words: Vec<_> = words.into_iter().filter(|word| !word.is_empty()).collect();
        let text = words.join(" ");
        if text.is_empty() || text.chars().count() > LONGEST_ANSWER {
            return Err("an answer has 1 to 400 characters");
        }
        if words::has_mark(&text) {
            return Err("leave out the words that ohand puts around your answer");
        }
        let mut board = self.board();
        self.tidy(&mut board);
        let is_own = |job: &Job| {
            job.id == id
                && job
                    .by
                    .as_ref()
                    .is_some_and(|by| by.connection == connection)
        };
        let Some(at) = board.jobs.iter().position(is_own) else {
            return Err("this request is over, or it is not yours. Do not go on with it");
        };
        board.end(at, &Said::Agent(text), Instant::now() + self.times.known);
        Ok(())
    }

    // --- For the owner ---

    fn note(&self, board: &mut Board, heard: Heard<'_>, reply: &Reply) {
        board.last = Some(self.known(0, heard, reply.clone()));
    }

    fn known(&self, of: u64, heard: Heard<'_>, reply: Reply) -> Known {
        Known {
            of,
            name: heard.name.to_owned(),
            language: heard.language,
            reply,
            key: heard.key.to_owned(),
            until: Instant::now() + self.times.known,
        }
    }

    /// `waits`: whether the answer may take a while. `key` is the hash of the right one.
    async fn hear(&self, text: &str, waits: bool, key: &str) -> Reply {
        let text = text.trim();
        let language = language(text);
        let reply = |said: Said| said.reply(language);
        let name = plain(text);
        if name.is_empty() {
            return reply(Said::Nothing);
        }
        if text.chars().count() > LONGEST {
            return reply(Said::TooLong);
        }
        let heard = Heard {
            text,
            name: &name,
            language,
            key,
        };
        match always(text) {
            Some(Always::Stop) => {
                let reply = self.stop_all(language).await;
                self.note(&mut self.board(), heard, &reply);
                return reply;
            }
            Some(Always::Status) => return self.status(language),
            Some(Always::Repeat) => return self.repeat(language),
            None => {}
        }
        let mut begun = match self.begin(heard) {
            Ok(begun) => begun,
            Err(reply) => return reply,
        };
        let at_most = match waits && !matches!(begun.now, Said::Kept { .. }) {
            true => self.times.answer,
            false => Duration::ZERO,
        };
        let ended = timeout(at_most, &mut begun.came).await;
        // It can also have come right after the time was over.
        begun.came.close();
        let ended = ended.ok().and_then(std::result::Result::ok);
        match ended.or_else(|| begun.came.try_recv().ok()) {
            Some(reply) => {
                self.board().was_heard(begun.id);
                reply
            }
            None => reply(begun.now),
        }
    }

    fn repeat(&self, language: Language) -> Reply {
        let mut board = self.board();
        self.tidy(&mut board);
        let Some(last) = &board.last else {
            return Said::NoLast.reply(language);
        };
        let (of, say) = (last.of, last.reply.say.clone());
        board.was_heard(of);
        Reply {
            state: Went::Told,
            say,
        }
    }

    /// What is said about it is noted under the same lock that it starts or is looked at.
    /// Its end can come at once, and has to stay the last answer.
    fn begin(&self, heard: Heard<'_>) -> std::result::Result<Begun, Reply> {
        let mut logs = None;
        let begun = {
            let mut board = self.board();
            self.tidy(&mut board);
            let begun = match self.decide(&mut board, heard, &mut logs, None) {
                Ok(begun) => Ok(begun),
                Err(Refused::Said(said)) => Err(said.reply(heard.language)),
                Err(Refused::Before(reply)) => Err(reply),
                Err(Refused::Elsewhere) => return Err(Said::Elsewhere.reply(heard.language)),
            };
            let reply = match &begun {
                Ok(begun) => begun.now.reply(heard.language),
                Err(reply) => reply.clone(),
            };
            self.note(&mut board, heard, &reply);
            begun
        };
        if let Some(result) = logs {
            self.log(result);
        }
        begun
    }

    fn decide(
        &self,
        board: &mut Board,
        heard: Heard<'_>,
        logs: &mut Option<&'static str>,
        session_takes: Option<u64>,
    ) -> std::result::Result<Begun, Refused> {
        let state = self.store.read().map_err(|_| Said::NoSettings)?;
        if state.is_taken() || session_takes.is_some_and(|takes| state.takes() != takes) {
            return Err(Said::YouHaveControl.into());
        }
        let dir = self.store.dir();
        let all = own::names(dir);
        let selected = preset(dir, &all, heard);
        let request = match &selected {
            Ok(Some(preset)) => preset.request(),
            _ => heard.name.to_owned(),
        };
        let name = request.as_str();
        // Each shortcut can hear only its own result. Leave both histories alone
        // if the same request is still owed to the other shortcut.
        if session_takes.is_some() {
            // A round reaches this decision only after its previous work ended.
            if board.unheard.iter().any(|one| one.name == name)
                || board.jobs.iter().any(|job| plain(&job.text) == name)
                || board
                    .running
                    .as_ref()
                    .is_some_and(|run| run.request == name)
            {
                return Err(Refused::Elsewhere);
            }
        } else if board.awaits_in_session(name) {
            return Err(Refused::Elsewhere);
        } else if let Some(at) = board.unheard.iter().position(|one| one.name == name)
            && let Some(before) = board.unheard.remove(at)
        {
            return Err(Refused::Before(words::before(
                before.reply,
                before.language,
            )));
        }
        if let Some(job) = board.jobs.iter().find(|job| plain(&job.text) == name) {
            return Err(Refused::Said(match job.by {
                Some(_) => Said::AgentWorks,
                None => Said::StillWaits,
            }));
        }
        if let Some(preset) = selected? {
            let begun = self.run(board, preset, state.takes(), heard, request)?;
            *logs = Some("preset");
            return Ok(begun);
        }
        // Only said, never run.
        let is_near = |one: &&String| {
            let one = plain(one);
            let most = (one.chars().count().min(name.chars().count()) / 3).min(2);
            distance(&one, name) <= most
        };
        let near = all.iter().find(is_near).cloned();
        if session_takes.is_some()
            && let Some(name) = near
        {
            return Err(Said::Similar(name).into());
        }
        if allowed(&self.store).is_empty() {
            *logs = Some("unknown");
            return Err(Said::Unknown { near }.into());
        }
        if board.jobs.len() >= MOST {
            return Err(Said::Full.into());
        }
        let (tell, came) = oneshot::channel();
        let id = board.next_id();
        board.jobs.push_back(Job {
            id,
            text: heard.text.to_owned(),
            language: heard.language,
            key: heard.key.to_owned(),
            takes: state.takes(),
            until: Instant::now() + self.times.kept,
            by: None,
            was_given: false,
            tell: Some(tell),
        });
        self.note_waiting(board);
        self.feed.tell(Kind::Asked);
        *logs = Some("for_an_agent");
        let now = match board.is_heard() {
            true => Said::PassedOn,
            false => Said::Kept { near },
        };
        Ok(Begun {
            id,
            request,
            came,
            now,
        })
    }

    fn log(&self, result: &str) {
        let kind = journal::Kind::Other;
        journal::write(&self.store, kind, "-", NAME, "asked", result);
    }

    /// The same as `ohand do`, with nobody to agree to anything.
    fn run(
        &self,
        board: &mut Board,
        preset: Preset,
        takes: u64,
        heard: Heard<'_>,
        request: String,
    ) -> std::result::Result<Begun, Said> {
        let dir = self.store.dir().to_owned();
        let Preset {
            name: preset,
            own,
            values,
        } = preset;
        let blanks = own.blanks().len();
        if blanks > 1 {
            return Err(Said::SeveralValues(preset));
        }
        if blanks != values.len() {
            return Err(Said::NeedsValue(preset));
        }
        if !values.is_empty() && heard.text.contains(is_hidden) {
            return Err(Said::NotUnderstood);
        }
        // The run would refuse it too, but could not say why.
        if own::is_doubted(&dir, &preset, &own) {
            return Err(Said::NotFitting(preset));
        }
        let address = self.address.clone().ok_or(Said::Pretend)?;
        if let Some(running) = &board.running {
            let name = running.preset.clone();
            return Err(match running.request == request {
                true => Said::Running(name),
                false => Said::Busy(name),
            });
        }
        let id = board.next_id();
        let cancel = CancellationToken::new();
        board.running = Some(Running {
            cancel: cancel.clone(),
            id,
            preset: preset.clone(),
            request: request.clone(),
        });
        let (tell, came) = oneshot::channel();
        let voice = self.clone();
        let now = Said::Running(preset.clone());
        let (name, key) = (request.clone(), heard.key.to_owned());
        let language = heard.language;
        tokio::spawn(async move {
            let said = tokio::select! {
                biased;
                () = cancel.cancelled() => Said::Stopped,
                () = voice.stop.cancelled() => Said::Stopped,
                () = voice.over_since(takes, &key) => Said::Stopped,
                went = own::run(&dir, &address, &own, &values, false, None) => match went {
                    Ok(answer) => went_like(preset, &answer),
                    Err(_) => Said::Failed(preset, None),
                },
            };
            // The preset can notice first that the owner stopped it.
            let said = match said {
                Said::Done(_) => said,
                _ if voice.is_over(takes, &key) => Said::Stopped,
                _ => said,
            };
            let reply = said.reply(language);
            let heard = Heard {
                text: "",
                name: &name,
                language,
                key: &key,
            };
            let mut board = voice.board();
            voice.check_session(&mut board);
            board.running.take_if(|running| running.id == id);
            if cancel.is_cancelled() {
                return;
            }
            if board.finish_round(id, &reply) {
                if matches!(
                    said,
                    Said::Failed(_, Some(Code::NotConnected))
                        | Said::Partly(_, Some(Code::NotConnected))
                ) {
                    voice.end_session(&mut board);
                }
            } else {
                voice.ended(&mut board, id, heard, &said, &reply);
            }
            let _ = tell.send(reply);
        });
        Ok(Begun {
            id,
            request,
            came,
            now,
        })
    }

    fn ended(&self, board: &mut Board, id: u64, heard: Heard<'_>, said: &Said, reply: &Reply) {
        let is_stopped = matches!(said, Said::Stopped);
        // "Stop" had an answer of its own.
        let last = board.last.as_ref();
        let is_told = last.is_some_and(|last| last.reply.state == Went::Stopped);
        if !(is_told && is_stopped) {
            board.last = Some(self.known(id, heard, reply.clone()));
        }
        // Who stopped it knows that.
        if !is_stopped {
            board.keep(self.known(id, heard, reply.clone()));
        }
    }

    /// The owner took control, also when they returned it at once, or the key is another
    /// one. Then nothing from before may go on.
    fn is_over(&self, takes: u64, key: &str) -> bool {
        let state = self.store.read();
        self.key().as_deref() != Some(key)
            || state.is_ok_and(|state| state.is_taken() || state.takes() != takes)
    }

    async fn over_since(&self, takes: u64, key: &str) {
        while !self.is_over(takes, key) {
            sleep(LOOK / 4).await;
        }
    }

    async fn stop_all(&self, language: Language) -> Reply {
        self.end_session(&mut self.board());
        let (store, longest) = (self.store.clone(), self.times.answer);
        let stopping =
            tokio::task::spawn_blocking(move || match handover::take_from(&store, NAME) {
                Ok(take) => Said::Control(handover::wait(&store, &take, longest)),
                Err(_) => Said::NoControl {
                    is_blocked: handover::is_blocked(store.dir()),
                },
            });
        let said = stopping.await;
        let said = said.unwrap_or(Said::NoControl { is_blocked: false });
        self.tidy(&mut self.board());
        said.reply(language)
    }

    fn status(&self, language: Language) -> Reply {
        let state = self.store.read();
        let mut board = self.board();
        self.tidy(&mut board);
        let has_agent = board.jobs.iter().any(|job| job.by.is_some());
        let said = match state {
            Err(_) => Said::NoSettings,
            Ok(state) if state.is_taken() => Said::YouHaveControl,
            Ok(_) => match (&board.running, &board.last) {
                (Some(running), _) => Said::Running(running.preset.clone()),
                _ if has_agent => Said::AgentWorks,
                _ if !board.jobs.is_empty() => Said::Waits(board.jobs.len()),
                (None, Some(last)) => {
                    let (of, say) = (last.of, last.reply.say.clone());
                    board.was_heard(of);
                    Said::Last(say)
                }
                (None, None) => Said::Idle,
            },
        };
        let mut reply = said.reply(language);
        if !matches!(reply.state, Went::Started | Went::Failed) {
            reply.state = Went::Told;
        }
        reply
    }
}

/// Why nothing new begins.
enum Refused {
    Said(Said),
    /// Neither shortcut should replace its last answer with this message.
    Elsewhere,
    /// The answer to the same words, which nobody heard.
    Before(Reply),
}

impl From<Said> for Refused {
    fn from(said: Said) -> Self {
        Self::Said(said)
    }
}

fn went_like(name: String, answer: &Answer) -> Said {
    // The message can quote the screen, so only the code counts.
    let code = answer.reason.as_ref().and_then(|why| {
        let known = Code::ALL.iter().find(|code| code.as_str() == why.code);
        known.copied()
    });
    match answer.outcome {
        Ending::Ok | Ending::Sent => Said::Done(name),
        Ending::Partial => Said::Partly(name, code),
        Ending::Unknown => Said::Unsure(name),
        Ending::Failed | Ending::NotSent => Said::Failed(name, code),
    }
}

// --- The way in ---

pub(super) fn routes(voice: Voice) -> Router {
    Router::new()
        .route(&format!("{PATH}/{{key}}"), post(text))
        .route(&format!("{PATH}/{{key}}/json"), post(json))
        .route(&format!("{PATH}/{{key}}/rounds"), post(rounds::respond))
        .with_state(voice)
}

#[derive(Deserialize)]
struct Asked {
    text: String,
}

/// Only the words, because most shortcuts read out whatever comes.
async fn text(
    State(voice): State<Voice>,
    extract::Path(key): extract::Path<String>,
    Extension(claim): Extension<Claim>,
    body: Body,
) -> Response {
    let (status, reply) = answer(&voice, &key, &claim, body).await;
    (status, reply.say).into_response()
}

async fn json(
    State(voice): State<Voice>,
    extract::Path(key): extract::Path<String>,
    Extension(claim): Extension<Claim>,
    body: Body,
) -> Response {
    let (status, reply) = answer(&voice, &key, &claim, body).await;
    (status, Json(reply)).into_response()
}

/// The same key, limit and generic errors for both kinds of shortcut.
async fn receive<T: serde::de::DeserializeOwned>(
    voice: &Voice,
    key: &str,
    claim: &Claim,
    body: Body,
) -> std::result::Result<T, (StatusCode, Reply)> {
    let refused = |status, said: Said| (status, said.reply(Language::English));
    if !shortcut::is_key(&voice.store, FILE, key) {
        voice.log("wrong_key");
        return Err(refused(StatusCode::UNAUTHORIZED, Said::WrongKey));
    }
    let body = read_body(body, MAX_BODY)
        .await
        .map_err(|status| refused(status, Said::NotUnderstood))?;
    // What is wrong with it could quote what was said.
    let request = serde_json::from_slice(&body)
        .map_err(|_| refused(StatusCode::BAD_REQUEST, Said::NotUnderstood))?;
    claim.hold();
    Ok(request)
}

async fn answer(voice: &Voice, key: &str, claim: &Claim, body: Body) -> (StatusCode, Reply) {
    let asked = match receive::<Asked>(voice, key, claim, body).await {
        Ok(asked) => asked,
        Err(refusal) => return refusal,
    };
    let place = voice.hearing.try_acquire();
    let key = state::hash(key);
    let reply = voice.hear(&asked.text, place.is_ok(), &key).await;
    (StatusCode::OK, reply)
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;
    use crate::serve::state::{Rights, temporary};

    #[test]
    fn a_name_is_the_same_only_without_spaces_case_and_the_last_mark() {
        for (said, name) in [
            ("Good night.", "good-night"),
            ("GOODNIGHT", "Good_Night"),
            ("  가족 전화! ", "가족전화"),
            // As a Mac may write the letters of a file name.
            ("가족", "\u{1100}\u{1161}\u{110c}\u{1169}\u{11a8}"),
        ] {
            assert_eq!(plain(said), plain(name), "{said}");
        }
        for (said, name) in [
            ("good nights", "good-night"),
            ("good, night", "good-night"),
            ("가족 전화해", "가족전화"),
        ] {
            assert_ne!(plain(said), plain(name), "{said}");
        }
    }

    #[test]
    fn only_the_name_is_normalized_when_the_dictation_has_a_value() {
        let store = temporary();
        let dir = store.dir();
        let steps = "tap --type button --name New\ntype {body} --name Body --keyboard english";
        let own = Own::read("com.example.notes", steps).unwrap();
        own.save(dir, "장-보기").unwrap();
        let all = own::names(dir);
        let text = "장 보기   우유  두 팩, A-B_2!";
        let heard = Heard {
            text,
            name: &plain(text),
            language: Language::Korean,
            key: "",
        };
        let found = preset(dir, &all, heard).ok().flatten().unwrap();
        assert_eq!(found.name, "장-보기");
        assert_eq!(found.values, ["우유  두 팩, A-B_2!"]);
    }

    #[test]
    fn only_whole_sentences_always_work() {
        for (said, means) in [
            ("Stop.", Some(Always::Stop)),
            ("멈춰 줘", Some(Always::Stop)),
            ("음악 멈춰", None),
            ("What are you doing?", Some(Always::Status)),
            ("지금 뭐 해?", Some(Always::Status)),
            ("Repeat", Some(Always::Repeat)),
            ("다시 말해 줘.", Some(Always::Repeat)),
            ("Do it again", None),
            ("다시 해 줘", None),
            ("stop the music", None),
            ("don't stop", None),
        ] {
            assert_eq!(always(said), means, "{said}");
        }
    }

    /// The end of something can come before the shortcut is told that it goes on.
    #[tokio::test]
    async fn what_ended_at_once_stays_the_last_answer() {
        let store = temporary();
        let steps = "tap --type button --name 'Mina Park'";
        let own = Own::read("com.example.app", steps).unwrap();
        own.save(store.dir(), "lamp").unwrap();
        // Nobody is there, so the preset fails at once.
        let nobody = Address {
            host: Ipv4Addr::LOCALHOST.into(),
            port: 1,
            pairing_file: store.dir().join("none"),
            proxy: None,
        };
        let stop = CancellationToken::new();
        let feed = Feed::new(store.dir(), stop.clone());
        let voice = Voice::new(store.clone(), Some(nobody), feed, stop);
        store
            .update(|s| s.protected.insert(shortcut::APP.into()))
            .unwrap();
        let key = state::hash(&turn_on(&store).unwrap());
        let last = |voice: &Voice| voice.board().last.as_ref().map(|last| last.reply.state);
        let said = |name| Heard {
            text: name,
            name,
            language: Language::English,
            key: &key,
        };

        let came = voice.begin(said("lamp")).ok().unwrap().came;
        assert_eq!(last(&voice), Some(Went::Started), "noted as it starts");
        let reply = came.await.unwrap();
        assert_eq!(reply.state, Went::Failed, "{}", reply.say);
        assert_eq!(last(&voice), Some(Went::Failed));
        let repeated = voice.hear("repeat", false, &key).await;
        assert_eq!(repeated.say, reply.say);
        assert!(voice.status(Language::English).say.contains(&reply.say));

        let now = store.now();
        let (id, _) = store
            .update(|s| s.connect(now, "Test".into(), "test".into(), Rights::ALL, "r".into()))
            .unwrap();
        choose(&store, &id).unwrap();
        let came = voice.begin(said("water")).ok().unwrap().came;
        assert_eq!(last(&voice), Some(Went::Kept), "noted as it is passed on");
        let (request, ..) = voice.next(&id).unwrap().unwrap();
        voice.answer(&id, request, "Watered").unwrap();
        assert_eq!(came.await.unwrap().state, Went::Answered);
        assert_eq!(last(&voice), Some(Went::Answered));

        let mut board = voice.board();
        board.last.as_mut().unwrap().until = Instant::now();
        voice.tidy(&mut board);
        assert!(board.last.is_none(), "too old");
    }
}
