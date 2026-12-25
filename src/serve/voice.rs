//! What the owner says to a shortcut on the iPhone, and the answer to be read aloud.
//!
//! Some words always work, such as "stop". The exact name of a preset runs it like
//! `ohand do` without anybody at a terminal, so a step that asks a person is not done.
//! Everything else waits for an agent that the owner chose for this.
//!
//! **A request is never an approval**, and it allows an agent nothing. It can only come
//! through [`routes`] with the key of the shortcut. Nothing that is read from the screen
//! leads here, and no tool for agents makes a request.
//!
//! What was said is only in memory. It is in no log, no event and no error, so nothing
//! here that holds it has a `Debug`.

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

use self::words::{Said, State as Went};
use super::{
    connections::{Claim, read_body},
    handover, journal,
    shortcut::{self, Works},
    state::Store,
};
use crate::{
    cli::{
        answer::{Answer, Ending},
        help::distance,
        own::{self, Own},
        reason::Code,
        saved::{self, Address},
        setup::words::Language,
    },
    notices::{Feed, Kind},
    phone::{Error, Result},
};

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
}

impl Default for Times {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(8),
            kept: Duration::from_secs(5 * 60),
            work: Duration::from_secs(10 * 60),
        }
    }
}

// --- The key and the agents ---

/// Makes a key, which replaces the one before.
pub fn turn_on(store: &Store) -> Result<String> {
    shortcut::make_key(store, FILE)
}

/// `false` when there was no key.
pub fn turn_off(store: &Store) -> Result<bool> {
    shortcut::remove_key(store, FILE)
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

/// Lets this agent hear what the owner asks for. Returns its name.
pub fn allow(store: &Store, id: &str) -> Result<String> {
    let state = store.read()?;
    let connection = state.connections.get(id);
    let connection = connection
        .filter(|connection| connection.is_live(store.now()))
        .ok_or_else(|| Error::Invalid("there is no connection with this ID".into()))?;
    if !connection.rights.control {
        return Err(Error::Invalid(
            "this agent may not control the iPhone, so it cannot do what you ask for".into(),
        ));
    }
    let _lock = saved::lock(store.dir(), CHOSEN)?;
    let mut all = chosen(store.dir())?;
    // Those that are gone need no place.
    all.retain(|id, _| state.connections.contains_key(id));
    all.insert(id.to_owned(), connection.created);
    saved::replace(&store.dir().join(CHOSEN), &all)?;
    Ok(connection.name.clone())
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

#[derive(Debug, Clone, Copy, PartialEq)]
enum Always {
    Stop,
    Status,
    Repeat,
}

/// Only whole sentences, and never one that could mean to do something again.
fn always(plain: &str) -> Option<Always> {
    Some(match plain {
        "stop" | "stopit" | "stopnow" | "멈춰" | "멈춰줘" | "멈추세요" | "그만" | "그만해"
        | "중지" | "정지" | "스톱" => Always::Stop,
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
    /// How often the owner had taken control when it was asked for.
    takes: u64,
    until: Instant,
    by: Option<Taken>,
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

#[derive(Default)]
struct Board {
    count: u64,
    jobs: VecDeque<Job>,
    /// The preset that runs.
    running: Option<String>,
    /// For "repeat".
    last: Option<Reply>,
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

    fn end(&mut self, at: usize, said: Said) {
        if let Some(mut job) = self.jobs.remove(at) {
            let reply = said.reply(job.language);
            self.last = Some(reply.clone());
            if let Some(tell) = job.tell.take() {
                let _ = tell.send(reply);
            }
        }
    }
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
                if !board.jobs.is_empty() {
                    self.tidy(&mut board);
                }
            }
        };
        self.stop.run_until_cancelled(tidying).await;
    }

    /// Drops what is over. A request whose agent was disconnected waits again, but only
    /// when nothing of it can have been done.
    fn tidy(&self, board: &mut Board) {
        let Ok(state) = self.store.read() else {
            // Nobody gets anything meanwhile either.
            return;
        };
        let (now, allowed) = (Instant::now(), allowed(&self.store));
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
                let is_gone = !allowed.contains(&by.connection);
                match (is_gone, by.has_acted) {
                    (true, false) if !is_late => {
                        job.by = None;
                        waits_again = true;
                        None
                    }
                    (true, false) => Some(Said::NobodyCame),
                    (true, true) => Some(Said::Unclear),
                    (false, _) => (now >= by.until).then_some(Said::Unclear),
                }
            } else {
                is_late.then_some(Said::NobodyCame)
            };
            match over {
                Some(said) => board.end(at, said),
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
        self.feed.requests_until(waiting.map(|job| job.until).max());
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

    /// The oldest request, for this agent alone. The same one again while it has done
    /// nothing, because the answer with it may have been lost.
    pub(super) fn next(
        &self,
        connection: &str,
    ) -> std::result::Result<Option<(u64, String)>, &'static str> {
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
                false => Ok(Some((job.id, job.text.clone()))),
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
        let next = (job.id, job.text.clone());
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
            .split(|c: char| c.is_whitespace() || c.is_control())
            .collect();
        let words: Vec<_> = words.into_iter().filter(|word| !word.is_empty()).collect();
        let text = words.join(" ");
        if text.is_empty() || text.chars().count() > LONGEST_ANSWER {
            return Err("an answer has 1 to 400 characters");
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
        board.end(at, Said::Agent(text));
        Ok(())
    }

    // --- For the owner ---

    /// `waits`: whether the answer may take a while.
    async fn hear(&self, text: &str, waits: bool) -> Reply {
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
        match always(&name) {
            Some(Always::Stop) => {
                let reply = self.stop_all(language).await;
                self.board().last = Some(reply.clone());
                return reply;
            }
            Some(Always::Status) => return self.status(language),
            Some(Always::Repeat) => {
                let last = self.board().last.clone();
                return last.unwrap_or_else(|| reply(Said::NoLast));
            }
            None => {}
        }
        let (came, now) = match self.begin(text, &name, language) {
            Ok(begun) => begun,
            Err(said) => {
                let reply = reply(said);
                self.board().last = Some(reply.clone());
                return reply;
            }
        };
        self.board().last = Some(reply(now.clone()));
        let at_most = match waits && !matches!(now, Said::Kept { .. }) {
            true => self.times.answer,
            false => Duration::ZERO,
        };
        match timeout(at_most, came).await {
            Ok(Ok(reply)) => reply,
            _ => reply(now),
        }
    }

    /// Returns where the answer comes, and what to say when that takes too long.
    fn begin(
        &self,
        text: &str,
        name: &str,
        language: Language,
    ) -> std::result::Result<(oneshot::Receiver<Reply>, Said), Said> {
        let state = self.store.read().map_err(|_| Said::NoSettings)?;
        if state.is_taken() {
            return Err(Said::YouHaveControl);
        }
        let dir = self.store.dir();
        let all: Vec<_> = own::list(dir).into_iter().map(|(name, _)| name).collect();
        let mut same = all.iter().filter(|one| plain(one) == name);
        let (tell, came) = oneshot::channel();
        match (same.next(), same.next()) {
            (Some(_), Some(_)) => return Err(Said::Several),
            (Some(preset), None) => {
                self.run(preset, state.takes(), tell, language)?;
                return Ok((came, Said::Running(preset.clone())));
            }
            _ => {}
        }
        // Only said, never run.
        let is_near = |one: &&String| {
            let one = plain(one);
            let most = (one.chars().count().min(name.chars().count()) / 3).min(2);
            distance(&one, name) <= most
        };
        let near = all.iter().find(is_near).cloned();
        if allowed(&self.store).is_empty() {
            self.log("unknown");
            return Err(Said::Unknown { near });
        }
        let mut board = self.board();
        self.tidy(&mut board);
        if board.jobs.len() >= MOST {
            return Err(Said::Full);
        }
        let id = board.next_id();
        board.jobs.push_back(Job {
            id,
            text: text.to_owned(),
            language,
            takes: state.takes(),
            until: Instant::now() + self.times.kept,
            by: None,
            tell: Some(tell),
        });
        self.note_waiting(&board);
        self.feed.tell(Kind::Asked);
        let now = match board.is_heard() {
            true => Said::PassedOn,
            false => Said::Kept { near },
        };
        drop(board);
        self.log("for_an_agent");
        Ok((came, now))
    }

    fn log(&self, result: &str) {
        let kind = journal::Kind::Other;
        journal::write(&self.store, kind, "-", NAME, "asked", result);
    }

    /// The same as `ohand do`, with nobody to agree to anything.
    fn run(
        &self,
        preset: &str,
        takes: u64,
        tell: oneshot::Sender<Reply>,
        language: Language,
    ) -> std::result::Result<(), Said> {
        let dir = self.store.dir().to_owned();
        let own = Own::load(&dir, preset).map_err(|_| Said::Damaged(preset.into()))?;
        if !own.blanks().is_empty() {
            return Err(Said::NeedsValue(preset.into()));
        }
        let address = self.address.clone().ok_or(Said::Pretend)?;
        {
            let mut board = self.board();
            if let Some(name) = &board.running {
                return Err(Said::Busy(name.clone()));
            }
            board.running = Some(preset.to_owned());
        }
        self.log("preset");
        let (voice, name) = (self.clone(), preset.to_owned());
        tokio::spawn(async move {
            let said = tokio::select! {
                biased;
                () = voice.stop.cancelled() => Said::Stopped,
                () = voice.taken_since(takes) => Said::Stopped,
                went = own::run(&dir, &address, &own, &[], false, None) => match went {
                    Ok(answer) => went_like(name, &answer),
                    Err(_) => Said::Failed(name, None),
                },
            };
            let reply = said.reply(language);
            {
                let mut board = voice.board();
                board.running = None;
                // "Stop" had an answer of its own.
                let is_told = board
                    .last
                    .as_ref()
                    .is_some_and(|r| r.state == Went::Stopped);
                if !(is_told && matches!(said, Said::Stopped)) {
                    board.last = Some(reply.clone());
                }
            }
            let _ = tell.send(reply);
        });
        Ok(())
    }

    /// Also when the owner returned it at once. Then nothing from before may go on.
    async fn taken_since(&self, takes: u64) {
        while !self
            .store
            .read()
            .is_ok_and(|state| state.is_taken() || state.takes() != takes)
        {
            sleep(LOOK / 4).await;
        }
    }

    async fn stop_all(&self, language: Language) -> Reply {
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
                (Some(name), _) => Said::Running(name.clone()),
                _ if has_agent => Said::AgentWorks,
                _ if !board.jobs.is_empty() => Said::Waits(board.jobs.len()),
                (None, Some(last)) => Said::Last(last.say.clone()),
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

async fn answer(voice: &Voice, key: &str, claim: &Claim, body: Body) -> (StatusCode, Reply) {
    let refused = |status, said: Said| (status, said.reply(Language::English));
    if !shortcut::is_key(&voice.store, FILE, key) {
        voice.log("wrong_key");
        return refused(StatusCode::UNAUTHORIZED, Said::WrongKey);
    }
    let body = match read_body(body, MAX_BODY).await {
        Ok(body) => body,
        Err(status) => return refused(status, Said::NotUnderstood),
    };
    // What is wrong with it could quote what was said.
    let Ok(asked) = serde_json::from_slice::<Asked>(&body) else {
        return refused(StatusCode::BAD_REQUEST, Said::NotUnderstood);
    };
    claim.hold();
    let place = voice.hearing.try_acquire();
    (StatusCode::OK, voice.hear(&asked.text, place.is_ok()).await)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn only_whole_sentences_always_work() {
        for (said, means) in [
            ("Stop.", Some(Always::Stop)),
            ("멈춰 줘", Some(Always::Stop)),
            ("What are you doing?", Some(Always::Status)),
            ("지금 뭐 해?", Some(Always::Status)),
            ("Repeat", Some(Always::Repeat)),
            ("다시 말해 줘.", Some(Always::Repeat)),
            ("Do it again", None),
            ("다시 해 줘", None),
            ("stop the music", None),
            ("don't stop", None),
        ] {
            assert_eq!(always(&plain(said)), means, "{said}");
        }
    }
}
