//! Hands requests to the iPhone one at a time, and decides for each one whether
//! the owner allows it.
//!
//! An agent that disconnects drops its HTTP request at any moment. Work that
//! already started goes on, so that its result is in the activity log. Only the
//! owner, by taking control, disconnecting or protecting the app, stops started
//! work. The control module then lifts the finger or key that is still down.
//!
//! Taking control also ends everything that waits. Each request belongs to the
//! time between two takes and never runs after it, even when control was returned
//! before anyone here noticed.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    hash::{BuildHasher as _, RandomState},
    net::IpAddr,
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::Serialize;
use tokio::{
    sync::{mpsc, oneshot},
    time::{Instant, sleep, sleep_until, timeout},
};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

use super::{
    access::{
        Access, Caller, DISCONNECTED, NO_PERMISSION, Need, PROTECTED_ANOTHER, TAKEN, Theirs,
        check_kept_out,
    },
    guiding::Guiding,
    health::{Health, Why},
    live::{Live, Working},
    state::{SETTINGS, is_bundle_id},
    timing::{Clock, Timed, Times},
};
use crate::{
    aloud::warn,
    app_link::{self, Checked, Given},
    cli::{
        calls::Calls,
        cause::Cause,
        logins::screens::CLOSED,
        names, picture,
        rules::{self, NO_LINK, Rules},
        runs,
        saved::Address,
        screen_state::ScreenState,
        session::{Session, describe_with_front},
        setup::words::Line,
        status::with_side,
        steps::{Kept, Steps},
        switcher::{Memory, Watch},
        times,
        uses::Version,
        way::{self, Way},
        zones,
    },
    control::{
        Asks, Connect, Control, Direction, Expect, Fault, Field, Front, Halt, Launch, Limits, Link,
        Method, Outcome, Press, Reason, Report, Scroll, Shot, ShotId, SwipeRead, Tap, TapRead,
        Target, Type, TypeRead, Wait, event,
        keys::{Layout, Verdict},
        tree::{ChoiceLayout, Read, Told, Tree, Unread},
    },
    elements::{self, Lists, Named, NoPick, NoSection, Part},
    guide,
    phone::Point,
    vault::{OnePassword, Vault},
};

mod batch;
mod command;
mod learn;
mod logins;

#[cfg(test)]
pub use batch::TOO_MANY_CHECKS;
pub use batch::{Batched, Checked as CheckedSteps, Move, Stopped};
use batch::{Checks, Progress};
pub(super) use command::{Coming, News};
use learn::Tasks;
pub(crate) use logins::Login;
pub use logins::Logins;

/// Requests of all agents together. Those that were given up stay in it until it is their
/// turn.
const QUEUE: usize = 128;
/// Requests of one connection that wait or run.
const QUEUE_OF_ONE: usize = 4;
/// How long the list of apps for the owner's page may take. Mostly it takes less than a
/// second.
const NAMES: Duration = Duration::from_secs(3);
/// How often the longest wait of the control module's own queue a request waits here for
/// its turn. That is a minute, in which a capture gets too old too.
const PATIENCE: u32 = 2;
/// How often a running request looks whether it may still run.
const WATCH: Duration = Duration::from_millis(100);
/// How long the owner may take to agree in the vault. Others give up after twice
/// [`Limits::queue`]. Before that the password has to be typed too, and the login ends about
/// 2 seconds after the last key.
const AGREEING: Duration = Duration::from_secs(30);
/// The control module has its own limits. This one is for when they fail.
const LONGEST: Duration = Duration::from_secs(240);
/// An app needs a moment to draw itself, from when the iPhone was told to open it.
const OPENING: Duration = Duration::from_secs(1);
/// How long letting go of the iPhone may take. One finger or key can take 6
/// seconds, and there are at most two.
const LET_GO: Duration = Duration::from_secs(15);
/// How much longer handing the iPhone over may take, to close the screen stream
/// and the keyboard.
const REST: Duration = Duration::from_secs(4);

/// How the answer shows what is on the screen after an action.
#[derive(Debug, Clone, PartialEq)]
pub enum Then {
    Picture,
    /// The same as [`Order::Read`] of the whole screen, without the identifiers.
    Text,
    /// The same as [`Order::Choices`]. Without a goal, the one of the list that was
    /// picked from.
    Choices(Option<String>),
    Nothing,
}

/// `capture` is the number of the picture that the agent decided on.
#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    Status,
    Screenshot,
    /// The texts and buttons on the screen.
    Read {
        /// Wait for the identifiers, which some apps never send.
        ids: bool,
        /// Also say how large everything is.
        sizes: bool,
        part: Part,
    },
    /// A short list of what can be tapped, with numbers.
    Choices {
        goal: String,
    },
    Tap {
        at: Point,
        press: Press,
        capture: u64,
        then: Then,
    },
    /// Reads the screen right before it, so it needs no picture. What it finds there
    /// is only for agents that may look.
    TapNamed {
        named: Named,
        press: Press,
        then: Then,
    },
    /// The same for a number from a short list that this agent got.
    Pick {
        screen: String,
        number: usize,
        press: Press,
        then: Then,
    },
    Scroll {
        direction: Direction,
        capture: u64,
        then: Then,
    },
    /// On a screen that this agent has read. It is read again right before, so it needs no
    /// picture. Only for agents that may look.
    ScrollRead {
        direction: Direction,
        screen: String,
        then: Then,
    },
    /// Local rules only. Never passed to the phone.
    CheckOpen {
        app: String,
        link: Option<Given>,
    },
    Open {
        /// A bundle ID or the exact name of an installed app.
        app: String,
        /// Only with a bundle ID.
        link: Option<Given>,
        then: Then,
    },
    Type {
        text: String,
        keyboard: Layout,
        keep_words: bool,
        capture: u64,
        then: Then,
    },
    /// Into the field that has the cursor on a screen that this agent has read. It is read
    /// again right before, so it needs no picture. Only for agents that may look.
    TypeRead {
        text: String,
        screen: String,
        /// Only what the agent said, for a draft. The screen says which one is there.
        keyboard: Option<Layout>,
        keep_words: bool,
        then: Then,
    },
    Batch {
        steps: Vec<Move>,
        /// Needed for points and scrolls, and unless the first step is by name or leaves.
        capture: Option<u64>,
        then: Then,
    },
    /// Only says what is wrong with these steps, as far as that is known now. Never sends
    /// anything.
    Check {
        steps: Vec<Move>,
        /// Those that cannot be understood, counted from 0, and why.
        wrong: Vec<(usize, String)>,
        capture: Option<u64>,
    },
    /// The steps that this agent just did, for a draft. Asks the iPhone nothing.
    Draft,
}

impl Then {
    fn choice_goal(&self) -> Option<&str> {
        match self {
            Self::Choices(goal) => Some(goal.as_deref().unwrap_or_default()),
            _ => None,
        }
    }

    /// Until then the control module waits.
    fn wait(&self, quickest: Wait) -> Wait {
        match self {
            Self::Picture => Wait::Settled,
            Self::Text | Self::Choices(_) => Wait::Drawn,
            Self::Nothing => quickest,
        }
    }
}

impl Order {
    /// Whether it may change something on the iPhone.
    pub(super) fn is_input(&self) -> bool {
        match self {
            Self::Status
            | Self::Screenshot
            | Self::Read { .. }
            | Self::Choices { .. }
            | Self::Check { .. }
            | Self::CheckOpen { .. }
            | Self::Draft => false,
            Self::Tap { .. }
            | Self::TapNamed { .. }
            | Self::Pick { .. }
            | Self::Scroll { .. }
            | Self::ScrollRead { .. }
            | Self::Open { .. }
            | Self::Type { .. }
            | Self::TypeRead { .. }
            | Self::Batch { .. } => true,
        }
    }

    /// What can be refused before it waits for its turn.
    fn check_size(&self) -> Result<(), String> {
        match (self, self.then()) {
            (Self::Choices { goal }, _) | (_, Then::Choices(Some(goal))) => {
                elements::check_goal(goal)
            }
            _ => Ok(()),
        }
    }

    /// What the agent asked to see of the result.
    fn then(&self) -> &Then {
        match self {
            Self::Open { then, .. }
            | Self::Tap { then, .. }
            | Self::TapNamed { then, .. }
            | Self::Pick { then, .. }
            | Self::Scroll { then, .. }
            | Self::ScrollRead { then, .. }
            | Self::Type { then, .. }
            | Self::TypeRead { then, .. }
            | Self::Batch { then, .. } => then,
            _ => &Then::Picture,
        }
    }

    /// Its name in the activity log.
    fn name(&self) -> &'static str {
        match self {
            Self::Status => "iphone_status",
            Self::Screenshot => "iphone_screenshot",
            Self::Read { .. } | Self::Choices { .. } => "iphone_read_screen",
            Self::Tap { .. } | Self::TapNamed { .. } | Self::Pick { .. } => "iphone_tap",
            Self::Scroll { .. } | Self::ScrollRead { .. } => "iphone_scroll",
            Self::Open { .. } | Self::CheckOpen { .. } => "iphone_open_app",
            Self::Type { .. } | Self::TypeRead { .. } => "iphone_enter_text",
            Self::Batch { .. } | Self::Check { .. } => "iphone_batch",
            Self::Draft => "iphone_draft_skill",
        }
    }

    fn need(&self) -> Need {
        match self {
            Self::Status
            | Self::Screenshot
            | Self::Read { .. }
            | Self::Choices { .. }
            | Self::Draft => Need::Look,
            _ => Need::Act,
        }
    }

    /// Whether the agent has all the permissions for it, and still its turn.
    fn check(&self, access: &dyn Access, caller: &Caller, takes: u64) -> Result<(), String> {
        check_allowed(access, caller, self.need(), takes)?;
        match self {
            Self::TapNamed { .. }
            | Self::Pick { .. }
            | Self::ScrollRead { .. }
            | Self::TypeRead { .. } => check_allowed(access, caller, Need::Look, takes),
            Self::Draft => check_allowed(access, caller, Need::Act, takes),
            _ => Ok(()),
        }
    }

    /// The answer when it did not work. `sent`: the iPhone may have received
    /// something.
    fn failed(&self, sent: bool, why: impl Into<String>) -> Answer {
        if let Self::Batch { steps, .. } = self {
            return Answer::Batch(Box::new(Batched::failed(steps.len(), sent, why.into())));
        }
        let size = match self {
            Self::Check { steps, .. } => Some(steps.len()),
            Self::CheckOpen { .. } => Some(1),
            _ => None,
        };
        if let Some(size) = size {
            let check = CheckedSteps::failed(size, why.into());
            return Answer::Checked(Box::new(check));
        }
        match self.need() {
            Need::Look => Answer::Failed(why.into()),
            Need::Act => Answer::Acted(Acted {
                outcome: if sent {
                    Outcome::Unknown
                } else {
                    Outcome::NotSent
                },
                is_partial: false,
                detail: Some(why.into()),
                found: None,
                view: None,
                text: None,
                unchanged: None,
                taken_over: false,
                opened: None,
            }),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Answer {
    /// Whether it can be controlled, and what is known about the screen.
    Status(String, Box<ScreenState>, Box<Health>),
    View(View),
    /// The elements on the screen as text. No capture, so an input at a point still
    /// needs a picture.
    Text(Text),
    /// Looking did not work.
    Failed(String),
    Acted(Acted),
    Batch(Box<Batched>),
    /// What is wrong with steps that nobody did.
    Checked(Box<CheckedSteps>),
    Drafted(Box<Kept>),
}

/// What the screen says.
#[derive(Debug, PartialEq)]
pub struct Text {
    pub text: String,
    /// The bundle ID of the app that it is from.
    pub app: Option<String>,
    /// Nothing on the screen is left out.
    pub is_complete: bool,
}

impl Text {
    fn of(self, front: &Front) -> Self {
        let app = learn::app_of(front);
        Self { app, ..self }
    }
}

impl Answer {
    /// Every picture that goes to the agent.
    fn pictures(&mut self) -> Vec<&mut Vec<u8>> {
        match self {
            Self::View(view) => vec![&mut view.png],
            Self::Acted(acted) => acted.view.iter_mut().map(|v| &mut v.png).collect(),
            Self::Batch(batch) => {
                let steps = batch.pictures.iter_mut().map(|(_, png)| png);
                steps
                    .chain(batch.view.iter_mut().map(|v| &mut v.png))
                    .collect()
            }
            Self::Status(..) | Self::Text(_) | Self::Failed(_) => Vec::new(),
            Self::Checked(_) | Self::Drafted(_) => Vec::new(),
        }
    }

    /// Makes them smaller, all at once, on threads that may be busy for a while. One that
    /// cannot be read stays as it is.
    async fn shrink(&mut self, longest: usize) {
        let running: Vec<_> = self
            .pictures()
            .into_iter()
            .map(|png| {
                let from = std::mem::take(png);
                let work = move || picture::shrink(&from, longest).unwrap_or(from);
                (png, tokio::task::spawn_blocking(work))
            })
            .collect();
        for (png, small) in running {
            *png = small.await.unwrap_or_default();
        }
    }

    /// What may have reached the iPhone, for requests that change something.
    fn outcome(&self) -> Option<Outcome> {
        match self {
            Self::Acted(acted) => Some(acted.outcome),
            Self::Batch(batch) => Some(batch.outcome),
            _ => None,
        }
    }

    /// Whether everything that was asked for was done.
    fn is_whole(&self) -> bool {
        match self {
            Self::Status(..) | Self::View(_) | Self::Text(_) | Self::Drafted(_) => true,
            Self::Failed(_) => false,
            Self::Acted(acted) => acted.outcome == Outcome::Sent && !acted.is_partial,
            Self::Batch(batch) => batch.stopped.is_none(),
            Self::Checked(check) => !check.is_cut,
        }
    }

    /// Whether it says what is on the screen, also when it does not count as a look.
    fn shows_anything(&self) -> bool {
        self.shows()
            || self.shows_text()
            || matches!(self, Self::Batch(batch) if !batch.pictures.is_empty())
            || matches!(self, Self::Status(_, screen, _) if screen.says_something())
    }

    /// The app that this shows, or that was opened. As the iPhone says, and never as the
    /// agent asked.
    pub fn app(&self) -> Option<&str> {
        let opened = match self {
            Self::Acted(acted) => acted.opened.as_deref(),
            _ => None,
        };
        let shown = self.view().and_then(|view| view.app.as_deref());
        let read = self.text().and_then(|text| text.app.as_deref());
        shown.or(read).or(opened)
    }

    fn text(&self) -> Option<&Text> {
        match self {
            Self::Text(text) => Some(text),
            Self::Acted(acted) => acted.text.as_deref(),
            Self::Batch(batch) => batch.text.as_deref(),
            _ => None,
        }
    }

    /// Leaves out every picture and text, because the agent may not see it any more.
    fn hide(&mut self, why: &str) {
        let has_picture;
        let (view, detail) = match self {
            Self::View(_) | Self::Text(_) | Self::Status(..) => {
                *self = Self::Failed(why.into());
                return;
            }
            Self::Acted(acted) => {
                acted.unchanged = None;
                acted.opened = None;
                let had_text = acted.found.take().is_some() | acted.text.take().is_some();
                has_picture = acted.view.is_some() || !had_text;
                (&mut acted.view, &mut acted.detail)
            }
            Self::Batch(batch) => {
                batch.unchanged = None;
                if let Some(tap) = &mut batch.stopped_tap {
                    tap.screen = None;
                }
                let had_picture = batch.view.is_some() || !batch.pictures.is_empty();
                has_picture = batch.text.take().is_none() || had_picture;
                batch.pictures.clear();
                (&mut batch.view, &mut batch.detail)
            }
            Self::Failed(_) | Self::Checked(_) | Self::Drafted(_) => return,
        };
        *view = None;
        let before = detail.take().map_or(String::new(), |d| format!("{d}. "));
        let what = if has_picture { "picture" } else { "text" };
        *detail = Some(format!("{before}No {what}: {why}"));
    }

    /// Whether it says what is on the screen.
    fn shows_text(&self) -> bool {
        self.text().is_some() || matches!(self, Self::Acted(acted) if acted.found.is_some())
    }

    fn view(&self) -> Option<&View> {
        match self {
            Self::View(view) => Some(view),
            Self::Acted(acted) => acted.view.as_deref(),
            Self::Batch(batch) => batch.view.as_deref(),
            _ => None,
        }
    }

    fn shows(&self) -> bool {
        self.view().is_some()
    }
}

/// A picture that the agent may see.
#[derive(Debug, PartialEq)]
pub struct View {
    pub png: Vec<u8>,
    pub capture: u64,
    /// The bundle ID of the app in front, when the iPhone says it.
    pub app: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Acted {
    pub outcome: Outcome,
    /// It was sent, but not all of it is there.
    pub is_partial: bool,
    pub detail: Option<String>,
    /// What the screen has instead of the one thing to tap. Only for the agent.
    pub found: Option<String>,
    pub view: Option<Box<View>>,
    /// Instead of the picture.
    pub text: Option<Box<Text>>,
    /// Why it may have had no effect. Only for agents that may look.
    pub unchanged: Option<Unchanged>,
    /// It was stopped or refused because the owner has taken control.
    pub taken_over: bool,
    /// The app that was opened and is in front.
    pub opened: Option<String>,
}

/// What tells that an input may have done nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unchanged {
    /// The agent gets the same picture as the last time, and nobody sent an input since.
    SamePicture,
    /// The same for a text, which does not have everything that a picture shows.
    SameText,
    /// Nothing moved on the screen right after it.
    Still,
}

/// What an agent last saw, to tell whether an input changed it. There is no text or
/// picture in it.
#[derive(Debug, Default, Clone, Copy)]
struct Look {
    /// Only one with the same longest side can be compared.
    picture: Option<(Option<usize>, u64)>,
    text: Option<u64>,
}

/// New each time this program starts, so nobody can try out texts against a hash.
static KEY: LazyLock<RandomState> = LazyLock::new(RandomState::new);

/// Of everything that a reading tells, or `None` when it does not tell everything.
fn text_look(tree: &Tree) -> Option<u64> {
    let is_whole = tree.has_all_elements() && tree.warnings.is_empty();
    let text = is_whole.then(|| tree.short())?;
    // The first line has the number of the reading.
    let (_, elements) = text.split_once('\n')?;
    Some(KEY.hash_one(elements))
}

/// Something that an agent chose from what it read.
struct Chosen {
    named: Named,
    layout: Option<ChoiceLayout>,
    press: Press,
    /// What a short list is for, if the screen changed before the tap. Without one, the
    /// answer has everything.
    again: Option<String>,
}

impl Acted {
    /// Two looks say more than how still the screen was right after the input.
    fn compare(&mut self, is_same: bool, how: Unchanged) {
        self.unchanged = is_same.then_some(how);
    }

    fn add(&mut self, detail: &str) {
        let before = self.detail.take();
        let before = before.map_or(String::new(), |d| format!("{d}. "));
        self.detail = Some(format!("{before}{detail}"));
    }
}

type Reply = oneshot::Sender<(Answer, Times)>;

/// Whether a request that waits begins or is given up. Whoever asks first decides, so
/// nothing begins after its caller heard that nothing was sent.
#[derive(Clone, Default)]
struct Fate(Arc<AtomicBool>);

impl Fate {
    fn decide(&self) -> bool {
        !self.0.swap(true, Ordering::SeqCst)
    }

    fn is_decided(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// The answer, or `None` when its turn did not come in time.
async fn in_time<T>(
    answer: oneshot::Receiver<T>,
    fate: &Fate,
    most: Duration,
) -> Option<Result<T, oneshot::error::RecvError>> {
    let mut answer = std::pin::pin!(answer);
    tokio::select! {
        biased;
        answer = &mut answer => return Some(answer),
        () = sleep(most) => {}
    }
    if fate.decide() {
        return None;
    }
    Some(answer.await)
}

/// To an agent and to a command.
const WAITED: &str =
    "other requests took too long, so this one was given up. It is safe to try again";

struct Job {
    caller: Caller,
    order: Order,
    reply: Reply,
    fate: Fate,
    /// How often the owner had taken control when it was asked for.
    takes: u64,
    came: Instant,
    /// Its number among the events, unless it only looks.
    input: Option<u64>,
    /// How long a side of its pictures may be.
    longest: Option<usize>,
    /// A batch with a name keeps others with that name away.
    run: Option<mpsc::UnboundedSender<runs::State>>,
    place: SharedPlace,
}

/// Whoever gives a request up also frees its place, because its caller may try again.
type SharedPlace = Arc<Mutex<Option<Place>>>;

/// What a request in the queue waits for, and what it lets go of when it gives up.
type Entered = (oneshot::Receiver<(Answer, Times)>, Fate, SharedPlace);

impl Job {
    /// Gives the answer back when the agent has left. `times` is only there when it had
    /// its turn.
    fn finish(self, live: &Live, answer: Answer, times: Option<Times>) -> Result<(), Answer> {
        live.ended(self.input, &answer);
        if let Some(run) = &self.run {
            let _ = run.send(run_state(&answer));
        }
        let waited = || Clock::default().stop(self.came, Instant::now());
        let times = times.unwrap_or_else(waited);
        // Before the answer, because its caller may send the next request at once.
        drop(self.place.lock().unwrap_or_else(|e| e.into_inner()).take());
        self.reply
            .send((answer, times))
            .map_err(|(answer, _)| answer)
    }
}

/// What waits for the iPhone, whoever asked for it.
enum Turn {
    /// Boxed, because it is large.
    Agent(Box<Job>),
    Command(command::Ask),
}

impl Turn {
    /// `false` when it waited too long and was answered.
    fn begins(&self) -> bool {
        match self {
            Self::Agent(job) => {
                let begins = job.fate.decide();
                if let Some(run) = job.run.as_ref().filter(|_| !begins) {
                    let _ = run.send(runs::State::NotSent);
                }
                begins
            }
            Self::Command(ask) => ask.begins(),
        }
    }

    fn is_taken_over(&self, access: &dyn Access) -> bool {
        match self {
            Self::Agent(job) => is_taken_over(access, job.takes),
            Self::Command(ask) => ask.is_taken_over(access),
        }
    }

    fn refuse_taken(self, live: &Live, access: &dyn Access) {
        if !self.begins() {
            return;
        }
        match self {
            Self::Agent(job) => {
                let answer = refuse(access, &job.caller, &job.order, TAKEN, true);
                let _ = job.finish(live, answer, None);
            }
            Self::Command(ask) => ask.refuse_taken(live, access),
        }
    }

    fn refuse_stopping(self, live: &Live, access: &dyn Access) {
        if !self.begins() {
            return;
        }
        match self {
            Self::Agent(job) => {
                let answer = job.order.failed(false, "the server is stopping");
                let _ = job.finish(live, answer, None);
            }
            Self::Command(ask) => ask.refuse_stopping(live, access),
        }
    }
}

const SCREEN_OFF: &str = "the owner turned the screen off with a command";

/// Ends the batch that is running, between two of its steps.
#[derive(Clone, Default)]
struct Halting(Arc<Mutex<Halted>>);

#[derive(Default)]
struct Halted {
    halt: Halt,
    /// Because the screen is to be turned off.
    for_lock: bool,
}

impl Halted {
    fn stop(&mut self) {
        self.for_lock = true;
        self.halt.stop();
    }
}

fn without_turn(e: mpsc::error::TrySendError<Turn>) -> mpsc::error::TrySendError<()> {
    match e {
        mpsc::error::TrySendError::Full(_) => mpsc::error::TrySendError::Full(()),
        mpsc::error::TrySendError::Closed(_) => mpsc::error::TrySendError::Closed(()),
    }
}

impl Halting {
    fn now(&self) -> MutexGuard<'_, Halted> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// For the next batch. `locks` could have come just now.
    fn begin(&self, locks: &mpsc::Receiver<Turn>) -> Halt {
        let mut now = self.now();
        *now = Halted::default();
        if !locks.is_empty() {
            now.stop();
        }
        now.halt.clone()
    }

    fn is_for_lock(&self) -> bool {
        self.now().for_lock
    }

    /// In one go, so that this can only end a batch that began before.
    fn send(
        &self,
        locks: &mpsc::Sender<Turn>,
        turn: Turn,
    ) -> Result<(), mpsc::error::TrySendError<()>> {
        let mut now = self.now();
        locks.try_send(turn).map_err(without_turn)?;
        now.stop();
        Ok(())
    }
}

/// How many requests each connection has here.
#[derive(Clone, Default)]
pub(super) struct Places(Arc<Mutex<HashMap<String, usize>>>);

/// One of them, until it is dropped.
pub(super) struct Place {
    connection: String,
    all: Places,
}

impl Places {
    fn counts(&self) -> MutexGuard<'_, HashMap<String, usize>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn all(&self) -> usize {
        self.counts().values().sum()
    }

    pub(super) fn take(&self, connection: &str) -> Option<Place> {
        let mut counts = self.counts();
        let count = counts.entry(connection.to_owned()).or_default();
        if *count >= QUEUE_OF_ONE {
            return None;
        }
        *count += 1;
        Some(Place {
            connection: connection.to_owned(),
            all: self.clone(),
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut counts = self.all.counts();
        if let Some(count) = counts.get_mut(&self.connection) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.connection);
            }
        }
    }
}

#[derive(Clone)]
pub struct Desk {
    jobs: mpsc::Sender<Turn>,
    /// Commands that turn the screen off. They come before everything else.
    locks: mpsc::Sender<Turn>,
    halting: Halting,
    access: Arc<dyn Access>,
    limits: Limits,
    live: Live,
    places: Places,
    /// The control module, once it is started.
    started: Arc<OnceLock<Control>>,
    /// The owner's page reads this too.
    switcher: Memory,
    /// What the commands did.
    steps: Steps,
    logins: Logins,
    /// How often agents had one checked.
    login_checks: Arc<Mutex<Checks>>,
    /// Where the owner's rules and the entries for logins are.
    folder: Option<PathBuf>,
    closing: CancellationToken,
    /// Whether nothing is held down any more, once it is closed.
    released: Arc<AtomicBool>,
    stopped: CancellationToken,
    /// The iPhone of the commands. `None` for a pretend one.
    iphone: Option<Address>,
}

impl Desk {
    /// Whose times are measured.
    pub(super) fn iphone(&self) -> Option<Address> {
        self.iphone.clone()
    }

    /// The connection that `phone` makes is opened at once and stays open. While
    /// the owner has control, that waits until an agent may ask for something.
    /// `home` is where the commands keep their rules, and the iPhone that they ask for.
    /// `None` for a pretend one, which they do not use.
    pub fn open<C: Connect>(
        phone: impl FnOnce() -> C + Send + 'static,
        access: Arc<dyn Access>,
        limits: Limits,
        home: Option<(PathBuf, Address)>,
    ) -> std::io::Result<Self> {
        Self::open_with(phone, access, limits, home, Arc::new(OnePassword))
    }

    /// With passwords from there.
    pub(in crate::serve) fn open_with<C: Connect>(
        phone: impl FnOnce() -> C + Send + 'static,
        access: Arc<dyn Access>,
        limits: Limits,
        home: Option<(PathBuf, Address)>,
        vault: Arc<dyn Vault>,
    ) -> std::io::Result<Self> {
        let (jobs, queue) = mpsc::channel(QUEUE);
        let (lock, locks) = mpsc::channel(QUEUE_OF_ONE);
        let halting = Halting::default();
        let halts = halting.clone();
        // Asking for permission reads a file. The control module times presses,
        // so it runs on other threads than that.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("iphone")
            .thread_stack_size(crate::STACK_SIZE)
            .enable_all()
            .build()?;
        let closing = CancellationToken::new();
        let stopped = CancellationToken::new();
        let guard = stopped.clone().drop_guard();
        let close = closing.clone();
        let released = Arc::new(AtomicBool::new(false));
        let let_go = released.clone();
        let asked = access.clone();
        let live = Live::default();
        let shown = live.clone();
        let started = Arc::<OnceLock<_>>::default();
        let start = started.clone();
        let switcher = Memory::new(home.as_ref().map(|(folder, _)| folder.clone()));
        let reach = home.as_ref().map(|(_, address)| Reach::of(address));
        let iphone = home.as_ref().map(|(_, address)| address.clone());
        let known = limits.clone();
        let shared = switcher.clone();
        let steps = Steps::default();
        let noted = steps.clone();
        let folder = home.as_ref().map(|(folder, _)| folder.clone());
        let at = folder.clone();
        let logins = Logins::default();
        let typing = logins.clone();
        std::thread::Builder::new()
            .name("desk".into())
            .stack_size(crate::STACK_SIZE)
            .spawn(move || {
                let _guard = guard; // also reports a panic
                runtime.block_on(async {
                    let mut worker = Worker {
                        phone: Some(phone),
                        queue,
                        locks,
                        halting: halts,
                        waiting: VecDeque::new(),
                        access,
                        live,
                        stopped_for: None,
                        handed_over: false,
                        looked: HashMap::new(),
                        lists: HashMap::new(),
                        readers: HashSet::new(),
                        limits,
                        control: None,
                        captures: HashMap::new(),
                        looks: HashMap::new(),
                        must_look: HashSet::new(),
                        guiding: Guiding::default(),
                        _hearing: None,
                        numbers: 0,
                        latest: None,
                        dead: false,
                        clock: Clock::default(),
                        started: start,
                        switcher: Switcher::new(shared),
                        home,
                        reach,
                        session: None,
                        steps: noted,
                        logins: typing,
                        vault,
                        tasks: Tasks::in_folder(at),
                        checks: Checks::default(),
                    };
                    if worker.access.takes().is_ok_and(|(_, taken)| !taken) {
                        worker.control();
                    }
                    while !worker.dead && !close.is_cancelled() {
                        worker.notice_take().await;
                        let turn = tokio::select! {
                            biased;
                            () = close.cancelled() => break,
                            turn = worker.next() => turn,
                            () = sleep(WATCH) => continue,
                        };
                        let Some(turn) = turn else { break };
                        // Control may be back since, which is told before this runs.
                        worker.notice_take().await;
                        if !turn.begins() {
                            continue;
                        }
                        match turn {
                            Turn::Agent(job) => worker.handle(*job, &close).await,
                            Turn::Command(ask) => worker.command(ask, &close).await,
                        }
                    }
                    worker.queue.close();
                    worker.locks.close();
                    while let Ok(turn) = worker.locks.try_recv() {
                        worker.waiting.push_back(turn);
                    }
                    while let Ok(turn) = worker.queue.try_recv() {
                        worker.waiting.push_back(turn);
                    }
                    for turn in worker.waiting.drain(..) {
                        turn.refuse_stopping(&worker.live, &*worker.access);
                    }
                    let_go.store(worker.let_go().await, Ordering::SeqCst);
                });
            })?;
        Ok(Self {
            jobs,
            locks: lock,
            halting,
            access: asked,
            limits: known,
            live: shown,
            places: Places::default(),
            started,
            switcher,
            steps,
            logins,
            login_checks: Arc::default(),
            folder,
            closing,
            released,
            stopped,
            iphone,
        })
    }

    /// Whether a password is being typed.
    pub fn logins(&self) -> &Logins {
        &self.logins
    }

    /// What happens right now.
    pub fn live(&self) -> &Live {
        &self.live
    }

    /// What the commands did, for a draft.
    /// It also remembers the names in the drafts of agents, for the owner.
    pub(super) fn steps(&self) -> &Steps {
        &self.steps
    }

    /// The control module, once it is started.
    pub(super) fn control(&self) -> Option<Control> {
        self.started.get().cloned()
    }

    /// The version of an app in the last list of apps that came. The iPhone is not asked.
    pub(super) fn version_of(&self, app: &str) -> Option<Version> {
        let apps = self.control()?.known_apps();
        let app = apps
            .iter()
            .find(|a| a.bundle_id.eq_ignore_ascii_case(app))?;
        Some(Version(app.version.clone()))
    }

    /// What is known about the screen, for a command on this computer.
    pub(super) fn screen(&self, rules: &Rules) -> ScreenState {
        self.switcher.state(rules)
    }

    /// The same for an agent.
    pub(super) fn screen_for(&self, rules: &Rules, caller: &Caller) -> ScreenState {
        shown_to(&*self.access, caller, self.screen(rules))
    }

    pub(super) fn screen_memory(&self) -> Memory {
        self.switcher.clone()
    }

    /// Whether the screen may be shown while this is in front. `None` when the iPhone
    /// has not told. It asks nothing.
    pub fn may_show(&self, front: Option<&Front>) -> Result<Shows, Hidden> {
        self.started.get().ok_or(Hidden::NotConnected)?;
        if self.logins.is_running() {
            return Err(Hidden::Password);
        }
        match front {
            Some(Front::Locked) => Err(Hidden::Locked),
            // An empty list removes the delay for app changes. It says
            // nothing about whether the iPhone has been unlocked.
            Some(Front::Home | Front::App(_)) if !protects_any(&*self.access) => {
                Ok(Shows::Everything)
            }
            _ if self.switcher.is_open() => Err(Hidden::Switcher),
            None => Err(Hidden::NoAnswer),
            Some(Front::App(id)) => match self.access.is_protected(id) {
                Ok(false) => Ok(Shows::ThisApp),
                Ok(true) => Err(Hidden::Protected),
                Err(_) => Err(Hidden::Unclear),
            },
            Some(Front::Home) => Ok(Shows::ThisApp),
            Some(front) if front.asks().is_some() => Err(Hidden::IosAsks),
            Some(Front::Hidden | Front::Unclear(_)) => Err(Hidden::Unclear),
        }
    }

    /// How late the iPhone may tell of another app.
    pub fn late_news(&self) -> Duration {
        self.limits.news
    }

    /// How many requests wait for their turn.
    pub fn waiting(&self) -> usize {
        let running = usize::from(self.live.working().is_some());
        self.places.all().saturating_sub(running)
    }

    /// Ends when no more requests can be handled.
    pub async fn stopped(&self) {
        self.stopped.cancelled().await;
    }

    /// Stops what is running and disconnects from the iPhone. `false` when it did
    /// not confirm that the last finger or key was lifted.
    pub async fn close(&self) -> bool {
        self.closing.cancel();
        // What was running and then the connection itself.
        let longest = 2 * LET_GO + REST + Duration::from_secs(1);
        let _ = timeout(longest, self.stopped()).await;
        self.released.load(Ordering::SeqCst)
    }

    pub async fn submit(&self, caller: Caller, order: Order) -> Answer {
        self.submit_timed(caller, order, None, None).await.0
    }

    /// Also says where the time went until the answer was ready. The name of `run`
    /// stays taken until the request has ended, also when the agent has left before.
    pub async fn submit_timed(
        &self,
        caller: Caller,
        order: Order,
        longest: Option<usize>,
        run: Option<runs::Kept>,
    ) -> (Answer, Times) {
        let input = self.live.queued(&caller, &order);
        let lost = order.failed(true, "the server stopped while working on this");
        let (run, written) = run.map(|run| (run.news, run.written)).unzip();
        let late = order.failed(false, WAITED);
        let (who, action, came) = (caller.clone(), order.name(), Instant::now());
        let done = match self.enter(caller, order, (input, longest), run) {
            Ok((answer, fate, place)) => match in_time(answer, &fate, self.patience()).await {
                Some(answer) => answer.unwrap_or_else(|_| (lost, Times::default())),
                None => {
                    drop(place.lock().unwrap_or_else(|e| e.into_inner()).take());
                    self.live.ended(input, &late);
                    self.access.record(&who, action, &result_name(&late));
                    // A batch keeps its name until it would have had its turn.
                    return (late, Clock::default().stop(came, Instant::now()));
                }
            },
            Err(refused) => {
                self.live.ended(input, &refused);
                (refused, Times::default())
            }
        };
        // Then the agent can use the name again at once.
        if let Some(written) = written {
            let _ = written.await;
        }
        done
    }

    /// Refuses at once what would be refused anyway, so that it takes no name.
    pub fn check(&self, caller: &Caller, order: &Order) -> Result<(), Answer> {
        let refused = |why: &str, taken| Err(refuse(&*self.access, caller, order, why, taken));
        match self.access.takes() {
            Ok((_, false)) => {}
            Ok((_, true)) => return refused(TAKEN, true),
            Err(why) => return refused(&why, false),
        }
        let allowed = self.access.permit(caller, Need::Act);
        match allowed.and_then(|()| order.check_size()) {
            Ok(()) => Ok(()),
            Err(why) => refused(&why, false),
        }
    }

    fn patience(&self) -> Duration {
        self.limits.queue * PATIENCE
    }

    /// Puts a request into the queue, or says why not.
    fn enter(
        &self,
        caller: Caller,
        order: Order,
        (input, longest): (Option<u64>, Option<usize>),
        run: Option<mpsc::UnboundedSender<runs::State>>,
    ) -> Result<Entered, Answer> {
        let takes = match self.access.takes() {
            Ok((takes, false)) => takes,
            // Not even into the queue, which may be busy letting go.
            Ok((_, true)) => return Err(refuse(&*self.access, &caller, &order, TAKEN, true)),
            Err(why) => return Err(refuse(&*self.access, &caller, &order, &why, false)),
        };
        if let Err(why) = order.check_size() {
            return Err(order.failed(false, why));
        }
        let Some(place) = self.places.take(&caller.connection) else {
            return Err(order.failed(false, TOO_MANY));
        };
        let (reply, answer) = oneshot::channel();
        let fate = Fate::default();
        let place = Arc::new(Mutex::new(Some(place)));
        let job = Job {
            caller,
            order,
            reply,
            fate: fate.clone(),
            takes,
            came: Instant::now(),
            input,
            longest,
            run,
            place: place.clone(),
        };
        let (turn, why) = match self.jobs.try_send(Turn::Agent(Box::new(job))) {
            Ok(()) => return Ok((answer, fate, place)),
            Err(mpsc::error::TrySendError::Full(turn)) => {
                (turn, "too many requests are waiting for the iPhone")
            }
            Err(mpsc::error::TrySendError::Closed(turn)) => (turn, "the server stopped"),
        };
        match turn {
            Turn::Agent(job) => Err(job.order.failed(false, why)),
            Turn::Command(_) => unreachable!("it was an agent's"),
        }
    }
}

/// The newest picture of one agent, which its inputs rely on.
struct Capture {
    number: u64,
    shot: ShotId,
    original: Arc<[u8]>,
    watch: Option<crate::control::PictureWatch>,
    orientation: Option<crate::control::tree::Orientation>,
    front: Front,
    at: Instant,
    /// How often the owner had taken control by then.
    takes: u64,
}

struct Worker<F> {
    /// Until it is used.
    phone: Option<F>,
    queue: mpsc::Receiver<Turn>,
    /// These come before everything else.
    locks: mpsc::Receiver<Turn>,
    halting: Halting,
    /// Taken out of the queue already. They come first.
    waiting: VecDeque<Turn>,
    access: Arc<dyn Access>,
    live: Live,
    /// The take that everything before was stopped for.
    stopped_for: Option<u64>,
    /// The control module was told that the owner has the iPhone.
    handed_over: bool,
    /// After which take each connection last saw the screen.
    looked: HashMap<String, u64>,
    /// Connections that may still name a screen they have read.
    readers: HashSet<String>,
    /// What the numbers of their short lists mean.
    lists: HashMap<String, Lists>,
    limits: Limits,
    control: Option<Control>,
    /// By connection. Nobody sent an input since any of them.
    captures: HashMap<String, Capture>,
    /// What each saw since the last input of anybody.
    looks: HashMap<String, Look>,
    /// Connections that left before they learned how their input ended.
    must_look: HashSet<String>,
    guiding: Guiding,
    /// Ends what it allows when the iPhone tells of another app.
    _hearing: Option<AbortOnDropHandle<()>>,
    numbers: u64,
    /// The only picture that the control module accepts.
    latest: Option<ShotId>,
    /// The control module broke down. Only a restart helps.
    dead: bool,
    started: Arc<OnceLock<Control>>,
    switcher: Switcher,
    clock: Clock,
    /// Until it is used.
    home: Option<(PathBuf, Address)>,
    reach: Option<Reach>,
    /// Carries out the commands, on the same control module.
    session: Option<Session>,
    /// Of the commands.
    steps: Steps,
    logins: Logins,
    /// Where they get passwords.
    vault: Arc<dyn Vault>,
    /// Of the agents.
    tasks: Tasks,
    checks: Checks,
}

/// The app switcher shows other apps, also protected ones, while the app from before
/// still counts as in front.
struct Switcher {
    /// A command or the server before this one may have left it open.
    memory: Memory,
    /// What counted as in front at first, or after the last input.
    under: Option<Front>,
}

impl Switcher {
    fn new(memory: Memory) -> Self {
        Self {
            memory,
            under: None,
        }
    }

    /// Before an input.
    fn begins(&mut self) {
        self.under = None;
        self.memory.watch.begin();
    }

    /// Another app in front means that the owner opened it. The Home Screen does
    /// not, because it can be named while the app switcher is still there.
    fn saw(&mut self, front: &Front) {
        if !self.is_open() {
            return;
        }
        if self.under.is_none() && matches!(front, Front::App(_) | Front::Home) {
            self.under = Some(front.clone());
        }
        let is_new = self.under.as_ref().is_some_and(|under| under != front);
        if is_new && matches!(front, Front::App(_)) {
            self.memory.watch.was_left_by_hand();
        } else {
            self.memory.watch.may_be_back();
        }
    }

    fn is_open(&self) -> bool {
        self.memory.is_open()
    }
}

/// What the owner's page may show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows {
    /// No app is protected.
    Everything,
    /// Only what is in front now.
    ThisApp,
}

/// Why the owner's page may not show the screen. Agents on the same computer could
/// see that page, so it keeps to the same rules as their pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Hidden {
    /// The Lock Screen can show private notifications.
    Locked,
    /// The owner protects the app in front.
    Protected,
    /// `ohand login` is running.
    Password,
    /// After a login, a picture has to say when it was made, and those that come do not.
    Undated,
    /// The app switcher may be open.
    Switcher,
    /// It is not clear which app is in front.
    Unclear,
    /// The same, because iOS asks something.
    IosAsks,
    /// The owner uses the iPhone, so its screen stream is closed.
    Taken,
    /// Nobody asked the iPhone anything yet.
    NotConnected,
    /// The iPhone gave no answer now.
    NoAnswer,
}

/// About the request that is running.
struct Run<'a> {
    caller: &'a Caller,
    order: &'a Order,
    takes: u64,
    input: Option<u64>,
    /// Whether the control module has the input.
    given: &'a Cell<bool>,
    /// Whether [`Access::input_ended`] has to follow.
    marked: &'a Cell<bool>,
    /// How the input ended.
    ended: &'a Cell<Option<Outcome>>,
    /// Only that is still of interest.
    stopping: &'a Cell<bool>,
    /// A finger or key may still be down.
    held: &'a Cell<bool>,
    /// What typing may have left behind, in words.
    left_behind: &'a RefCell<Vec<&'static str>>,
    /// The apps that this is about. The owner can protect one at any time.
    apps: &'a RefCell<Vec<String>>,
    /// The protected app that is being opened, because the owner lets agents do that.
    guided: &'a RefCell<Option<String>>,
    /// The protected apps when a batch began, which could lead to any app.
    keep_out: &'a RefCell<Option<Vec<String>>>,
    /// The screen that is in the answer.
    told: &'a RefCell<Option<Told>>,
    /// What the agent saw before.
    before: &'a Cell<Look>,
    progress: &'a Progress,
}

const HIDDEN: &str = "blocked: this iPhone does not say which app is in front, so it could be one \
that the user protects. Ask the user to turn on Developer Mode";
const UNCLEAR: &str = "blocked: it is not clear which app is in front, and it could be one that \
the user protects. Try again in a moment. If it stays so, ask the user to go to the Home Screen";
const ASKS_LOCATION: &str = "blocked: iOS asks something about the location. Ask the user to answer \
it on the iPhone. Until then nothing can be seen or pressed in any app";
const ASKS: &str = "blocked: iOS asks something. Ask the user to answer it on the iPhone. Until then \
nothing can be seen or pressed in any app";
/// Why nothing can be done while it is not clear which app is in front.
fn unclear(front: &Front) -> &'static str {
    match front.asks() {
        Some(Asks::Location) => ASKS_LOCATION,
        Some(Asks::Something) => ASKS,
        None => UNCLEAR,
    }
}
const PROTECTED: &str =
    "blocked: the user protects the app that is in front. Ask the user to do this step";
const GUIDED: &str = "the user protects this app, and lets you only show them the way in it. iphone_read_screen lists \
the rows that are known, iphone_tap with `name` opens some of them, and iphone_scroll with `screen` shows more. There is \
no picture. Ask the user to do the rest and then to leave the app. You can tap and scroll there and leave it only within 30 seconds after you opened or last read \
it, and read it for 5 minutes after you opened it. All of this also works within 5 minutes after the user gave control \
back in it with `ohand take` and `ohand give`";
const ONLY_ROWS: &str = "only a row that opens another screen, or the way back, can be tapped in this app, when all of it \
is on the screen, and nothing while the user types. Ask the user to do the rest";
const NOT_OPENED: &str = "the user may be busy in Settings, so nothing of it is told or tapped. Ask the user to leave \
                          it, and then open it yourself to begin";
const READ_AGAIN: &str = "you last read Settings more than 30 seconds ago, and the user may be busy there. Read the \
                          screen again before you tap or scroll";
const NO_SWIPE: &str = "in this app, a scroll only begins on a row that is all on the screen, that is known and that is \
                        no switch, and never where there is a slider or while the user types. That is not so here. Ask \
                        the user to scroll";
pub(super) const HELD: &str = "The iPhone did not confirm that the finger or key was lifted";
const LEFT: &str = "your connection ended before you learned what your last action did. Take a new screenshot or read \
                    the screen first";
const CHANGED: &str =
    "the app in front is no longer the one that you looked at. Look at the screen again";

/// Answers a request that never got its turn.
fn refuse(access: &dyn Access, caller: &Caller, order: &Order, why: &str, taken: bool) -> Answer {
    let mut answer = order.failed(false, why);
    let mut result = result_name(&answer);
    if taken {
        mark_taken(&mut answer, &mut result);
    }
    access.record(caller, order.name(), &result);
    answer
}

fn run_state(answer: &Answer) -> runs::State {
    match answer {
        Answer::Batch(batch) => match batch.outcome {
            Outcome::Sent if batch.stopped.is_none() => runs::State::Sent,
            Outcome::Sent => runs::State::Partial,
            Outcome::NotSent => runs::State::NotSent,
            Outcome::Unknown => runs::State::Unknown,
        },
        _ => runs::State::Unknown,
    }
}

fn mark_taken(answer: &mut Answer, result: &mut String) {
    match answer {
        Answer::Acted(acted) => acted.taken_over = true,
        Answer::Batch(batch) => {
            batch.taken_over = true;
            if let Some(tap) = &mut batch.stopped_tap {
                tap.screen = None;
            }
        }
        Answer::Checked(check) => check.taken_over = true,
        _ => {}
    }
    result.push_str(" (taken over)");
}

/// Whether the owner has taken control since this was asked for.
fn is_taken_over(access: &dyn Access, takes: u64) -> bool {
    access
        .takes()
        .is_ok_and(|(now, taken)| taken || now != takes)
}

fn check_allowed(
    access: &dyn Access,
    caller: &Caller,
    need: Need,
    takes: u64,
) -> Result<(), String> {
    access.permit(caller, need)?;
    if is_taken_over(access, takes) {
        return Err(TAKEN.into());
    }
    Ok(())
}

/// Answers everything that was asked for before the owner took control.
fn drop_waiting(
    access: &dyn Access,
    live: &Live,
    queue: &mut mpsc::Receiver<Turn>,
    waiting: &mut VecDeque<Turn>,
) {
    while let Ok(turn) = queue.try_recv() {
        waiting.push_back(turn);
    }
    for turn in std::mem::take(waiting) {
        if turn.is_taken_over(access) {
            turn.refuse_taken(live, access);
        } else {
            waiting.push_back(turn);
        }
    }
}

/// Stops everything that the control module still does. `false` when the iPhone
/// did not confirm that nothing is held down.
pub(crate) async fn stop(control: &Control) -> bool {
    timeout(LET_GO, control.stop()).await == Ok(true)
}

/// Like [`stop`], for the owner. Only once new requests are refused, because the
/// control module would run them.
pub(crate) async fn hand_over(control: &Control) -> bool {
    match timeout(LET_GO + REST, control.hand_over("taken_over")).await {
        Ok(handed) => {
            if !handed.at_rest {
                warn(Line::KeyboardLate, || {
                    complain!("warning: the iPhone may not show its own keyboard for a moment");
                });
            }
            handed.lifted
        }
        Err(_) => false,
    }
}

pub(crate) fn measured(
    connect: impl Connect,
    clock: Clock,
    watch: Watch,
    calls: Calls,
) -> impl Connect {
    crate::cli::session::measured(Timed::new(connect, clock), watch, calls)
}

impl<C: Connect, F: FnOnce() -> C> Worker<F> {
    async fn next(&mut self) -> Option<Turn> {
        if let Ok(turn) = self.locks.try_recv() {
            return Some(turn);
        }
        if let Some(turn) = self.waiting.pop_front() {
            return Some(turn);
        }
        tokio::select! {
            biased;
            Some(turn) = self.locks.recv() => Some(turn),
            turn = self.queue.recv() => turn,
        }
    }

    /// Asks what the apps are called, once, without waiting for the answer.
    fn ask_names(&self, taken: bool) {
        let Some(control) = self.control.as_ref().filter(|c| !taken && is_connected(c)) else {
            return;
        };
        if self.live.should_ask_names() {
            let (control, live) = (control.clone(), self.live.clone());
            tokio::spawn(async move {
                // Everyone else waits meanwhile. The control module goes on with the list.
                let apps = timeout(NAMES, control.apps()).await;
                live.name_apps(apps.ok().and_then(Result::ok));
            });
        }
    }

    /// Stops whatever is left when the owner has taken control, and says so.
    async fn notice_take(&mut self) {
        let link = self.control.as_ref().map(Control::link);
        self.live.linked(link.as_ref());
        let Ok((takes, taken)) = self.access.takes() else {
            // The count may start over.
            self.stopped_for = None;
            return;
        };
        self.live.control(taken);
        self.ask_names(taken);
        if self.stopped_for != Some(takes) {
            self.stop_for(takes, taken).await;
        }
        if !taken
            && std::mem::take(&mut self.handed_over)
            && let Some(control) = &self.control
        {
            control.hand_back();
            if is_guiding(&*self.access) {
                self.guiding.given(takes, control);
            }
        }
        // It began while the owner had control. From now on it is like any other server.
        if !taken && self.control.is_none() {
            self.control();
        }
    }

    async fn stop_for(&mut self, takes: u64, taken: bool) {
        drop_waiting(
            &*self.access,
            &self.live,
            &mut self.queue,
            &mut self.waiting,
        );
        self.captures.clear();
        self.tasks.clear();
        self.looks.clear();
        self.lists.clear();
        self.guiding.end();
        // Without a connection nothing can be held down.
        let released = match &self.control {
            // Before the first request there is nothing to hand over.
            Some(control) if !self.handed_over && (taken || self.stopped_for.is_some()) => {
                self.handed_over = true;
                hand_over(control).await
            }
            Some(control) => stop(control).await,
            None => true,
        };
        self.stopped_for = Some(takes);
        self.access.let_go(takes, released);
    }

    /// Before anything is remembered of a new connection. What the control module knows
    /// too goes with the next reading, see [`Hands::tree`].
    fn forget_gone(&mut self) {
        let known = self.looked.keys().chain(self.captures.keys());
        let known: HashSet<_> = known.chain(&self.must_look).cloned().collect();
        for gone in self.access.ended(&known) {
            self.looked.remove(&gone);
            self.captures.remove(&gone);
            self.must_look.remove(&gone);
        }
    }

    async fn handle(&mut self, job: Job, close: &CancellationToken) {
        let Job {
            caller,
            order,
            reply,
            takes,
            input,
            ..
        } = &job;
        let access: Arc<dyn Access> = Arc::new(Theirs::of(self.access.clone(), caller));
        let takes = *takes;
        let early = if reply.is_closed() {
            Err("the agent left".into())
        } else {
            order.check(&*access, caller, takes)
        };
        if let Err(why) = early {
            let taken = is_taken_over(&*access, takes);
            let answer = refuse(&*access, caller, order, &why, taken);
            let _ = job.finish(&self.live, answer, None);
            return;
        }
        if !self.looked.contains_key(&caller.connection) {
            self.forget_gone();
        }
        if let Some(run) = &job.run {
            let _ = run.send(runs::State::Running);
        }
        let began = Instant::now();
        self.live.work(Some(Working {
            agent: caller.app.clone(),
            is_command: false,
            input: *input,
        }));
        let (given, held) = (Cell::new(false), Cell::new(false));
        let left_behind = RefCell::default();
        let marked = Cell::new(false);
        let (ended, stopping) = (Cell::new(None), Cell::new(false));
        let apps = RefCell::new(Vec::new());
        let (keep_out, progress) = (RefCell::new(None), Progress::default());
        let (told, guided) = (RefCell::new(None), RefCell::new(None));
        let before = Cell::new(Look::default());
        let run = Run {
            caller,
            order,
            takes,
            input: *input,
            given: &given,
            marked: &marked,
            ended: &ended,
            stopping: &stopping,
            held: &held,
            left_behind: &left_behind,
            apps: &apps,
            guided: &guided,
            keep_out: &keep_out,
            told: &told,
            before: &before,
            progress: &progress,
        };
        let control = self.control();
        let (policy, who, memory) = (access.clone(), caller.clone(), self.switcher.memory.clone());
        let control = control.synchronizing(&caller.connection, move || {
            if memory.is_open() || memory.watch.is_leaving() {
                return None;
            }
            let kept = policy.protected().ok()?;
            policy
                .may_begin(&who, &[Need::Look], takes, Some(&kept))
                .ok()?;
            Some(kept)
        });
        let latest = self.latest;
        self.clock.start();
        let refused = async {
            loop {
                self.live.linked(Some(&control.link()));
                if let Err(why) = order.check(&*access, caller, takes) {
                    break why;
                }
                if let Err(why) = check_protected(&*access, &apps.borrow()) {
                    break why;
                }
                if let Err(why) = check_guided(&*access, guided.borrow().as_deref()) {
                    break why;
                }
                // Another protected app ends a batch.
                let is_kept_out =
                    |apps: Vec<_>| check_kept_out(&apps, keep_out.borrow().as_deref());
                if let Err(why) = access.protected().and_then(is_kept_out) {
                    // The list may have changed since check_protected above.
                    break about_the_one_in_use(&*access, &apps.borrow(), why);
                }
                sleep(WATCH).await;
            }
        };
        let mut hands = Hands {
            phone: &control,
            access: &access,
            live: &self.live,
            limits: &self.limits,
            captures: &mut self.captures,
            looks: &mut self.looks,
            looked: &mut self.looked,
            lists: &mut self.lists,
            zones: self.session.as_ref().and_then(Session::zones),
            readers: &mut self.readers,
            must_look: &self.must_look,
            guiding: &self.guiding,
            numbers: &mut self.numbers,
            latest: &mut self.latest,
            dead: &mut self.dead,
            switcher: &mut self.switcher,
            clock: &self.clock,
            locks: &self.locks,
            halting: &self.halting,
            tasks: &mut self.tasks,
            checks: &mut self.checks,
            reach: self.reach,
        };
        let mut work = Box::pin(hands.work(&run, reply));
        let answer = tokio::select! {
            biased;
            why = refused => Err(why),
            () = close.cancelled() => Err("the server is stopping".into()),
            () = sleep(LONGEST) => Err("the iPhone did not answer in time".into()),
            answer = &mut work => Ok(answer),
        };
        let mut answer = match answer {
            Ok(answer) => answer,
            Err(mut why) => {
                // Before letting go, which can take a while.
                self.live
                    .control(access.takes().is_ok_and(|(_, taken)| taken));
                drop_waiting(&*access, &self.live, &mut self.queue, &mut self.waiting);
                if given.get() {
                    stopping.set(true);
                    let let_go = async {
                        if is_taken_over(&*access, takes) {
                            self.handed_over = true;
                            hand_over(&control).await
                        } else {
                            stop(&control).await
                        }
                    };
                    let released = if ended.get().is_some() {
                        let_go.await
                    } else {
                        // Its own report says best whether anything went out.
                        tokio::join!(let_go, timeout(LET_GO, &mut work)).0
                    };
                    if !released {
                        held.set(true);
                        why = format!("{why}. {HELD}");
                    }
                    for left in left_behind.take() {
                        why = format!("{why}. {left}");
                    }
                }
                let mut answer = match order {
                    Order::Batch { steps, .. } if given.get() => {
                        Answer::Batch(Box::new(progress.cut(steps, why)))
                    }
                    order => order.failed(given.get(), why),
                };
                if let (Answer::Acted(acted), Some(outcome)) = (&mut answer, ended.get()) {
                    acted.outcome = outcome;
                }
                answer
            }
        };
        drop(work);
        // What a batch tells is only about its last step.
        let is_batch = matches!(order, Order::Batch { .. });
        let sent = given.get() && (is_batch || ended.get() != Some(Outcome::NotSent));
        if let Some(session) = &mut self.session
            && (sent || self.latest != latest)
        {
            session.others_were_here(sent);
        }
        if sent {
            self.tasks.only(&caller.connection);
        }
        // Otherwise the next take or the end of the server tells.
        let is_known = stopping.get() || answer.outcome() != Some(Outcome::Unknown);
        if marked.get() && is_known && !held.get() {
            access.input_ended();
        }
        if let Some(longest) = job.longest {
            let _shrinking = self.clock.shrinking();
            answer.shrink(longest).await;
        }
        // Only now, because two pictures of the same screen need not be the same file.
        if let Some(view) = answer.view() {
            let look = (job.longest, KEY.hash_one(&view.png));
            let before = before.get().picture.filter(|(size, _)| *size == look.0);
            let is_same = before.map(|before| before == look);
            match (&mut answer, is_same) {
                (Answer::Acted(acted), Some(is_same)) => {
                    acted.compare(is_same, Unchanged::SamePicture);
                }
                (Answer::Batch(batch), Some(true)) => {
                    batch.unchanged = Some(Unchanged::SamePicture);
                }
                _ => {}
            }
            let known = self.looks.entry(caller.connection.clone()).or_default();
            known.picture = Some(look);
        }
        // The whole batch may include earlier taps. It cannot say whether
        // the interrupted step changed the screen.
        if let Answer::Batch(batch) = &mut answer
            && batch.outcome == Outcome::Unknown
        {
            batch.unchanged = None;
        }
        // A withheld or different final view cannot support a comparison.
        if let Order::Batch { then, .. } = order
            && let Answer::Batch(batch) = &mut answer
            && let Some(tap) = &batch.stopped_tap
            && let Some((Front::App(app), _)) = &tap.screen
            && (stopping.get()
                || !batch.shows_result(then, app)
                || check_allowed(&*access, caller, Need::Look, takes).is_err()
                || access.is_protected(app) != Ok(false))
            && let Some(tap) = &mut batch.stopped_tap
        {
            tap.screen = None;
        }
        // The last look at the rules. From here on nothing takes long.
        if answer.shows_anything()
            && let Err(why) = check_allowed(&*access, caller, Need::Look, takes)
                .and_then(|()| check_protected(&*access, &apps.borrow()))
        {
            answer.hide(&why);
            self.captures.remove(&caller.connection);
            self.looks.remove(&caller.connection);
        }
        if stopping.get() {
            self.captures.clear();
            self.looks.clear();
        }
        // Whatever a check found is from before.
        if matches!(answer, Answer::Checked(_)) && is_taken_over(&*access, takes) {
            answer = order.failed(false, TAKEN);
        }
        let mut result = result_name(&answer);
        if !answer.is_whole() && is_taken_over(&*access, takes) {
            mark_taken(&mut answer, &mut result);
        }
        if held.get() {
            result.push_str(" (may still be pressed)");
        }
        self.live.work(None);
        // Reading everything is a look too, for agents that cannot see pictures.
        let is_read = answer.text().is_some_and(|text| text.is_complete);
        let shown = answer.shows() || is_read;
        if is_read {
            self.looked.insert(caller.connection.clone(), takes);
        }
        let told = told.take().filter(|_| answer.shows_text());
        let (caller, action) = (caller.clone(), order.name());
        let connection = caller.connection.clone();
        let times = self.clock.stop(job.came, began);
        if let Err(answer) = job.finish(&self.live, answer, Some(times)) {
            // It has not seen the picture, and does not know about its input.
            self.captures.remove(&connection);
            self.looks.remove(&connection);
            if answer.outcome().is_some_and(|o| o != Outcome::NotSent) {
                self.must_look.insert(connection);
            }
        } else {
            if shown {
                self.must_look.remove(&connection);
            }
            if let Some(told) = told {
                told.set();
            }
        }
        // Only now, because writing can take a while.
        access.record(&caller, action, &result);
        if held.get() {
            warn(Line::MayBeHeld, || {
                complain!("warning: {HELD}. Check its screen, or restart the iPhone")
            });
        }
    }

    /// The control module, which connects as soon as it is started.
    fn control(&mut self) -> Control {
        if let Some(phone) = self.phone.take() {
            let calls = Calls::default();
            let phone = measured(
                phone(),
                self.clock.clone(),
                self.switcher.memory.watch.clone(),
                calls.clone(),
            );
            let control = Control::start(phone, self.limits.clone());
            self._hearing = Some(self.guiding.follow(&self.switcher.memory));
            self.session = self.home.take().map(|(folder, address)| {
                // Agents and commands use the same connection, so this hears both.
                let observer = calls.observer().clone();
                tokio::spawn(times::follow(
                    folder.clone(),
                    address.clone(),
                    observer,
                    control.events(),
                ));
                let (rules, memory) = (Rules::in_folder(folder), self.switcher.memory.clone());
                Session::over(
                    control.clone(),
                    calls,
                    rules,
                    memory,
                    self.limits.seen,
                    self.steps.clone(),
                )
                .with_vault(self.vault.clone())
                .with_zones(&address)
                .guiding_with(self.guiding.clone())
                .agreeing_within(AGREEING)
                .ending_after(self.limits.last_letter)
            });
            let _ = self.started.set(control.clone());
            self.control = Some(control);
        }
        self.control.clone().expect("it was started just now")
    }

    /// Whether nothing is held down any more.
    async fn let_go(&self) -> bool {
        match &self.control {
            Some(control) => timeout(LET_GO, control.close()).await == Ok(true),
            None => true,
        }
    }
}

fn is_connected(control: &Control) -> bool {
    matches!(control.link(), Link::Up | Link::Quiet)
}

fn protects_any(access: &dyn Access) -> bool {
    !access.protected().is_ok_and(|apps| apps.is_empty())
}

/// These apps, but for one that agents may open.
fn without(mut apps: Vec<String>, guided: Option<&str>) -> Vec<String> {
    apps.retain(|app| guided.is_none_or(|guided| !app.eq_ignore_ascii_case(guided)));
    apps
}

fn check_guided(access: &dyn Access, app: Option<&str>) -> Result<(), String> {
    match app {
        Some(app) if !access.may_open(app)? => Err(not_to_open(access, app).into()),
        _ => Ok(()),
    }
}

/// Why an input was refused. `apps` are in use, and when the owner protected one of them,
/// that is no other app.
pub(super) fn about_the_one_in_use(access: &dyn Access, apps: &[String], why: String) -> String {
    match check_protected(access, apps) {
        Err(better) if why == PROTECTED_ANOTHER => better,
        _ => why,
    }
}

fn check_protected(access: &dyn Access, apps: &[String]) -> Result<(), String> {
    for app in apps {
        if access.is_protected(app)? {
            return Err(not_to_use(access, app)?.into());
        }
    }
    Ok(())
}

/// Why an agent may not use this app, which is a protected one for it.
fn not_to_use(access: &dyn Access, app: &str) -> Result<&'static str, String> {
    Ok(match access.may_open(app)? {
        true => GUIDED,
        false if access.is_closed(app) => CLOSED,
        false => PROTECTED,
    })
}

/// The same for one that it wants to open.
fn not_to_open(access: &dyn Access, app: &str) -> &'static str {
    match access.is_closed(app) {
        true => CLOSED,
        false => PROTECTED_TO_OPEN,
    }
}

/// What an agent may know about the screen.
fn shown_to(access: &dyn Access, caller: &Caller, screen: ScreenState) -> ScreenState {
    match access.closed_to(caller) {
        Ok(closed) if closed.is_empty() => screen,
        Ok(closed) => {
            screen.without(|app| closed.iter().any(|closed| closed.eq_ignore_ascii_case(app)))
        }
        Err(_) => ScreenState::nothing(None),
    }
}

impl Run<'_> {
    /// Right before the control module gets the input.
    fn give(&self, access: &dyn Access) {
        self.marked.set(access.input_begins());
        self.given.set(true);
    }
}

/// Whether agents may open Settings and only show the way in it.
fn is_guiding(access: &dyn Access) -> bool {
    access.is_protected(SETTINGS) == Ok(true) && access.may_open(SETTINGS) == Ok(true)
}

/// Carries out one request.
struct Hands<'a> {
    phone: &'a Control,
    access: &'a Arc<dyn Access>,
    live: &'a Live,
    limits: &'a Limits,
    captures: &'a mut HashMap<String, Capture>,
    looks: &'a mut HashMap<String, Look>,
    looked: &'a mut HashMap<String, u64>,
    lists: &'a mut HashMap<String, Lists>,
    zones: Option<(&'a std::path::Path, &'a Address)>,
    readers: &'a mut HashSet<String>,
    must_look: &'a HashSet<String>,
    guiding: &'a Guiding,
    numbers: &'a mut u64,
    latest: &'a mut Option<ShotId>,
    dead: &'a mut bool,
    switcher: &'a mut Switcher,
    clock: &'a Clock,
    locks: &'a mpsc::Receiver<Turn>,
    halting: &'a Halting,
    tasks: &'a mut Tasks,
    checks: &'a mut Checks,
    reach: Option<Reach>,
}

/// What Tailscale is asked about.
#[derive(Clone, Copy)]
pub(super) enum Reach {
    Tailscale(IpAddr),
    Proxy,
}

impl Reach {
    pub(super) fn of(address: &Address) -> Self {
        match address.proxy {
            Some(_) => Self::Proxy,
            None => Self::Tailscale(address.host),
        }
    }

    pub(super) async fn way(self) -> Way {
        match self {
            Self::Tailscale(host) => way::find(host).await,
            Self::Proxy => Way {
                kind: Some(way::Kind::Proxy),
                ..Way::default()
            },
        }
    }
}

/// Whether an agent may have this link opened in this app now. `app` has to be the bundle ID.
fn check_link(access: &dyn Access, app: &str, link: &str) -> Result<Checked, String> {
    if access.is_protected(app)? {
        return Err(if access.is_closed(app) {
            CLOSED
        } else {
            NO_LINK
        }
        .into());
    }
    let allowed = access.links();
    let checked = allowed.and_then(|allowed| app_link::check(app, link, &allowed));
    checked.map_err(|why| why.to_string())
}

impl Hands<'_> {
    async fn work(&mut self, run: &Run<'_>, reply: &Reply) -> Answer {
        let result = match run.order {
            Order::Status => {
                let (status, health) = self.status(run).await;
                let screen = self.switcher.memory.known();
                let screen = shown_to(&**self.access, run.caller, screen);
                // Asked for once more before the answer goes out.
                run.apps.borrow_mut().extend(screen.names().map(Into::into));
                Ok(Answer::Status(status, Box::new(screen), Box::new(health)))
            }
            Order::Screenshot => self.screenshot(run).await.map(Answer::View),
            Order::Read { ids, sizes, part } => self.read(run, (*ids, *sizes), part).await,
            Order::Choices { goal } => self.choices(run, goal).await.map(Answer::Text),
            Order::Batch {
                steps,
                capture,
                then,
            } => Box::pin(self.batch(run, reply, (steps, *capture, then)))
                .await
                .map(|batch| Answer::Batch(Box::new(batch))),
            Order::CheckOpen { app, link } => self
                .check_open(run, app, link.as_ref())
                .map(|check| Answer::Checked(Box::new(check))),
            Order::Check {
                steps,
                wrong,
                capture,
            } => Box::pin(self.check(run, reply, (steps, wrong, *capture)))
                .await
                .map(|check| Answer::Checked(Box::new(check))),
            Order::Draft => self.draft(run).map(|kept| Answer::Drafted(Box::new(kept))),
            _ => self.act(run, reply).await.map(Answer::Acted),
        };
        result.unwrap_or_else(|why| run.order.failed(false, why))
    }

    /// Asks only what is in front and for the battery, and never for the list of apps.
    async fn status(&mut self, run: &Run<'_>) -> (String, Health) {
        let mut way = Box::pin(async {
            match self.reach {
                Some(reach) => reach.way().await,
                None => Way::default(),
            }
        });
        let phone = self.phone;
        let ((found, front), known) = with_side(describe_with_front(phone), &mut way).await;
        let way = match known {
            Some(way) => way,
            // Then it can say why, and nobody waits for the iPhone.
            None if !found.connected => way.await,
            None => Way::default(),
        };
        let is_connected = found.connected;
        let answered = self.clock.answered().map(|at| at.elapsed());
        let health = Health::new(found, way, answered);
        let cause = health
            .cause
            .as_ref()
            .map_or("not connected", |why| why.message.as_str());
        let status = match front {
            None if is_connected => format!("connected, but not ready: {cause}"),
            None => format!("not connected: {cause}"),
            Some(Err(reason)) => {
                *self.dead = reason == Reason::Stopped;
                match is_connected {
                    true => explain(&reason),
                    false => format!("not connected: {cause}"),
                }
            }
            Some(Ok(front)) => {
                self.switcher.saw(&front);
                match self.may_use(run, front) {
                    Ok(Front::Locked) => LOCKED.into(),
                    Ok(_) if phone.are_apps_silent() => explain(&Reason::AppsSilent),
                    Ok(_) => "ready".into(),
                    Err(why) => why,
                }
            }
        };
        (status, health)
    }

    /// What is in front, unless it is or could be a protected app.
    async fn front(&mut self, run: &Run<'_>) -> Result<Front, String> {
        let front = self.phone.front().await.map_err(|reason| {
            *self.dead = reason == Reason::Stopped;
            explain(&reason)
        })?;
        self.switcher.saw(&front);
        self.may_use(run, front)
    }

    /// Like [`Self::front`], for an input that names a capture. What was in front in
    /// that capture has to be there now, and the control module asks for it right
    /// before the input. So asking here too would only take time.
    async fn front_for(&mut self, run: &Run<'_>, capture: Option<u64>) -> Result<Front, String> {
        let named = self.captures.get(&run.caller.connection).filter(|c| {
            // An open app switcher and a new picture both need an answer first.
            Some(c.number) == capture
                && c.takes == run.takes
                && !self.switcher.is_open()
                && *self.latest == Some(c.shot)
                && self.phone.holds_image(c.shot)
        });
        match named.map(|c| c.front.clone()) {
            Some(front @ (Front::App(_) | Front::Home)) => self.may_use(run, front),
            _ => self.front(run).await,
        }
    }

    /// Like [`Self::front`], but it can also be the protected app that agents may open.
    /// Then it is named, because [`guide`] says what may be told and pressed there.
    async fn front_there(&mut self, run: &Run<'_>) -> Result<(Front, Option<String>), String> {
        let front = self.phone.front().await.map_err(|reason| {
            *self.dead = reason == Reason::Stopped;
            explain(&reason)
        })?;
        self.switcher.saw(&front);
        match &front {
            Front::App(id) if self.access.is_protected(id)? && self.access.may_open(id)? => {
                run.apps.borrow_mut().clear();
                let guided = id.clone();
                Ok((front, Some(guided)))
            }
            _ => Ok((self.may_use(run, front)?, None)),
        }
    }

    /// The same, for a reading or a tap. The owner may have opened that app, and then it is
    /// not for this agent, see [`Guiding`].
    async fn front_to_guide(
        &mut self,
        run: &Run<'_>,
        only_reads: bool,
    ) -> Result<(Front, Option<String>), String> {
        let (front, guided) = self.front_there(run).await?;
        let (connection, takes) = (&run.caller.connection, run.takes);
        if guided.is_some() && !self.guiding.may_read(connection, takes).await {
            return Err(NOT_OPENED.into());
        }
        if guided.is_some() && !only_reads && !self.guiding.may_act(connection, takes).await {
            return Err(READ_AGAIN.into());
        }
        Ok((front, guided))
    }

    /// For an input that only leaves what is in front. Also says whether that is the app
    /// that agents may only open, see [`Guiding`].
    async fn front_to_leave(&mut self, run: &Run<'_>) -> Result<(Front, bool), String> {
        let (front, guided) = self.front_there(run).await?;
        if guided.is_some()
            && !self
                .guiding
                .may_act(&run.caller.connection, run.takes)
                .await
        {
            return Err(GUIDED.into());
        }
        Ok((front, guided.is_some()))
    }

    /// The same, unless it is or could be a protected app.
    fn may_use(&self, run: &Run<'_>, front: Front) -> Result<Front, String> {
        run.apps.borrow_mut().clear();
        self.guiding.saw(&front);
        match &front {
            Front::App(id) => {
                check_protected(&**self.access, std::slice::from_ref(id))?;
                run.apps.borrow_mut().push(id.clone());
                Ok(front)
            }
            Front::Home | Front::Locked => Ok(front),
            Front::Hidden => Err(HIDDEN.into()),
            Front::Unclear(_) => Err(unclear(&front).into()),
        }
    }

    async fn read(
        &mut self,
        run: &Run<'_>,
        (ids, sizes): (bool, bool),
        part: &Part,
    ) -> Result<Answer, String> {
        let (front, tree) = self.tree(run, ids, *part != Part::All).await?;
        self.saw(run, &tree);
        let text = elements::part_for_agent(&tree, part, sizes).map_err(|none| match none {
            NoSection::Unknown => "no section has this name now. Ask for the outline",
            NoSection::Incomplete => {
                "a part of the screen did not arrive, and what did has no section with this name. \
                 Read it again"
            }
        })?;
        run.told.replace(Some(tree.told.clone()));
        Ok(Answer::Text(Text {
            text,
            app: learn::app_of(&front),
            // A dialog may be in another section.
            is_complete: *part == Part::All && tree.has_all_elements(),
        }))
    }

    async fn choices(&mut self, run: &Run<'_>, goal: &str) -> Result<Text, String> {
        // Most of the screen is left out.
        let (front, tree) = self.tree_of(run, false, true, None).await?;
        self.saw(run, &tree);
        self.list(run, &tree, goal).map(|list| list.of(&front))
    }

    /// The agent gets this reading, or a part of it.
    fn saw(&mut self, run: &Run<'_>, tree: &Tree) -> Option<u64> {
        let look = text_look(tree);
        let known = self.looks.entry(run.caller.connection.clone());
        known.or_default().text = look;
        look
    }

    /// Only this agent can use its numbers.
    fn list(&mut self, run: &Run<'_>, tree: &Tree, goal: &str) -> Result<Text, String> {
        let allowed =
            zones::for_choices(self.zones, tree.front.as_ref()).map_err(|why| explain(&why))?;
        let lists = self.lists.entry(run.caller.connection.clone());
        let list = lists
            .or_default()
            .add_where(tree, goal, allowed)
            .map_err(|why| why.to_string())?;
        run.told.replace(Some(tree.told.clone()));
        Ok(Text {
            text: list.text(
                "iphone_read_screen",
                "its `name` in iphone_tap, or its `type` for a field without a name",
            ),
            app: None,
            is_complete: false,
        })
    }

    /// A refusal must apply the same disclosure rules as a successful look.
    fn changed_screen(
        &mut self,
        run: &Run<'_>,
        tree: Tree,
        guided: bool,
        goal: Option<&str>,
    ) -> String {
        if let Some(goal) = goal {
            if guided {
                return GUIDED.into();
            }
            return self
                .list(run, &tree, goal)
                .map(|list| list.text)
                .unwrap_or_else(|why| why);
        }
        let tree = if guided { guide::told(&tree) } else { tree };
        run.told.replace(Some(tree.told.clone()));
        elements::text_for_agent(&tree)
    }

    fn picked(
        &self,
        run: &Run<'_>,
        screen: &str,
        number: usize,
    ) -> Result<(Named, String, ChoiceLayout), String> {
        let lists = self.lists.get(&run.caller.connection);
        let picked = lists.map_or(Err(NoPick::OldScreen), |lists| {
            lists.resolve(screen, number)
        });
        picked.map_err(|none| {
            match none {
                NoPick::NoneOfThese => NONE_OF_THESE,
                NoPick::OldScreen => OLD_SCREEN,
                NoPick::NoSuchNumber => NO_SUCH_NUMBER,
                NoPick::NeedsName => NEEDS_NAME,
            }
            .into()
        })
    }

    /// Everything on the screen after an action, or a short list for `goal`, if `expected`
    /// is still in front. After a batch, any app may be. Also whether it is the same as before, if that can be told.
    async fn read_result(
        &mut self,
        run: &Run<'_>,
        expected: Option<&Front>,
        goal: Option<&str>,
    ) -> Result<(Text, Option<bool>), String> {
        let is_opened = matches!(run.order, Order::Open { .. } | Order::Batch { .. });
        // An app shows a picture of its own at first.
        if let Some(launched) = self.clock.launched().filter(|_| is_opened) {
            sleep_until(launched + OPENING).await;
        }
        let reading = match goal {
            Some(_) => self.tree_of(run, false, true, None).await,
            None => self.tree(run, false, false).await,
        };
        let (front, tree) = match reading {
            // Not to try the action again.
            Err(why) if why == CHANGED_WHILE_READING => return Err(OTHER_APP.into()),
            read => read?,
        };
        if expected.is_some_and(|expected| front != *expected) {
            return Err(OTHER_APP.into());
        }
        let looks = run.before.get().text.zip(self.saw(run, &tree));
        let is_same = looks.map(|(before, now)| before == now);
        if let Some(goal) = goal {
            let list = self.list(run, &tree, goal)?;
            return Ok((list.of(&front), is_same));
        }
        let text = elements::text_for_agent(&tree);
        run.told.replace(Some(tree.told.clone()));
        let text = Text {
            text,
            app: learn::app_of(&front),
            is_complete: tree.has_all_elements(),
        };
        Ok((text, is_same))
    }

    /// What is on the screen, and the app that was in front all the time. The same
    /// rules as for a picture, but [`guide`] tells a part of an app that agents may open.
    async fn tree(
        &mut self,
        run: &Run<'_>,
        ids: bool,
        is_part: bool,
    ) -> Result<(Front, Tree), String> {
        match self.tree_of(run, ids, is_part, None).await {
            Err(why) if why == GUIDED => {}
            read => return read,
        }
        let (_, guided) = self.front_to_guide(run, true).await?;
        let guided = guided.ok_or(CHANGED_WHILE_READING)?;
        let asked = Instant::now();
        let (front, tree) = self.tree_of(run, true, true, Some(&guided)).await?;
        self.guiding
            .read(&run.caller.connection, run.takes, asked, &tree);
        Ok((front, guide::told(&tree)))
    }

    /// With `guided`, only that protected app is read, and all of it.
    async fn tree_of(
        &mut self,
        run: &Run<'_>,
        ids: bool,
        is_part: bool,
        guided: Option<&str>,
    ) -> Result<(Front, Tree), String> {
        // The switcher can still be open after a restart or a partial reading.
        if self.switcher.is_open() || self.switcher.memory.watch.is_leaving() {
            let before = match guided {
                Some(_) => self.front_there(run).await?.0,
                None => self.front(run).await?,
            };
            if self.switcher.memory.watch.is_leaving() {
                self.wait_for_switcher(&before).await;
            }
        }
        if self.may_be_in_switcher() {
            return Err(SWITCHER.into());
        }
        let keep_out = self.access.protected()?;
        *run.keep_out.borrow_mut() = Some(keep_out.clone());
        let gone = self.access.ended(self.readers);
        let how = Read {
            keep_out: without(keep_out, guided),
            gone: gone.clone(),
            quick: !ids,
            reader: run.caller.connection.clone(),
            is_part,
            is_result: matches!(
                run.order,
                Order::Tap { .. }
                    | Order::TapNamed { .. }
                    | Order::Pick { .. }
                    | Order::Type { .. }
                    | Order::TypeRead { .. }
                    | Order::Batch { .. }
            ),
        };
        let asked = self.switcher.memory.asks();
        let inspect = is_part
            && guided.is_none()
            && matches!(run.order, Order::Read { .. } | Order::Choices { .. });
        let (tree, cover) = self.phone.read_for_state(how, inspect).await;
        if tree.is_ok() {
            // Only now the control module has heard of them.
            self.readers.retain(|reader| !gone.contains(reader));
            self.lists.retain(|reader, _| !gone.contains(reader));
            self.looks.retain(|reader, _| !gone.contains(reader));
            self.readers.insert(run.caller.connection.clone());
        }
        let tree = match tree {
            Ok(tree) => tree,
            Err(Unread::Refused(reason)) => {
                if let Some(front) = reason.front() {
                    self.guiding.saw(front);
                }
                // What is in front now says more.
                let front = match guided {
                    Some(_) => self.front_there(run).await?.0,
                    None => self.front(run).await?,
                };
                if guided.is_none() {
                    self.switcher.memory.was_refused(cover, &front, asked);
                }
                return Err(match &reason {
                    Reason::ScreenMoved | Reason::KeptOut(_) | Reason::NotInFront(_) => {
                        CHANGED_WHILE_READING.into()
                    }
                    reason => explain(reason),
                });
            }
            Err(Unread::Locked) => return Err(LOCKED.into()),
            Err(unread) => return Err(unread.to_string()),
        };
        let front = tree.front.clone().ok_or(CHANGED_WHILE_READING)?;
        self.switcher.saw(&front);
        self.guiding.saw(&front);
        let front = match guided {
            Some(app) if matches!(&front, Front::App(id) if id.eq_ignore_ascii_case(app)) => {
                check_guided(&**self.access, Some(app))?;
                front
            }
            Some(_) => return Err(CHANGED_WHILE_READING.into()),
            None => self.may_use(run, front)?,
        };
        if guided.is_none() {
            self.switcher.memory.was_told(&tree, asked);
        }
        Ok((front, tree))
    }

    async fn screenshot(&mut self, run: &Run<'_>) -> Result<View, String> {
        let before = self.front(run).await?;
        if before == Front::Locked {
            return Err(LOCKED.into());
        }
        // The screen may have kept moving when an app was opened.
        if self.switcher.memory.watch.is_leaving() {
            self.wait_for_switcher(&before).await;
        }
        let at = Instant::now();
        let shot = self.picture(run, Some(before.clone())).await?;
        self.view_checked(run, before, shot, at)
    }

    /// The control module, which leaves the protected apps alone. From here on,
    /// protecting another one ends the request. `guided` is the one that is being opened.
    fn apart(&self, run: &Run<'_>, guided: Option<&str>) -> Result<Control, String> {
        let apps = self.access.protected()?;
        *run.keep_out.borrow_mut() = Some(apps.clone());
        Ok(self.phone.keeping_out(without(apps, guided)))
    }

    /// Asks for all of the owner's rules again right before every input.
    fn asking(&self, run: &Run<'_>, control: &Control) -> Control {
        let (access, caller, takes) = (self.access.clone(), run.caller.clone(), run.takes);
        let needs: &[Need] = match run.order {
            Order::TapNamed { .. }
            | Order::Pick { .. }
            | Order::ScrollRead { .. }
            | Order::TypeRead { .. } => &[Need::Act, Need::Look],
            _ => &[Need::Act],
        };
        let kept_out = run.keep_out.borrow().clone();
        let apps = run.apps.borrow().clone();
        let guided = run.guided.borrow().clone();
        let link = match &run.order {
            Order::Open { app, link, .. } => link.clone().map(|link| (app.clone(), link)),
            _ => None,
        };
        control
            .asking_first(move || {
                check_guided(&*access, guided.as_deref())?;
                if let Some((app, link)) = &link {
                    check_link(&*access, app, &link.0)?;
                }
                let may = access.may_begin(&caller, needs, takes, kept_out.as_deref());
                may.map_err(|why| about_the_one_in_use(&*access, &apps, why))
            })
            .learning(if run.guided.borrow().is_none() {
                self.tasks.scope(run.caller, run.takes)
            } else {
                None
            })
    }

    /// A picture, or what the agent may know about why there is none.
    /// With `front`, it is one to show. Without, nobody sees it.
    async fn picture(&mut self, run: &Run<'_>, front: Option<Front>) -> Result<Shot, String> {
        let reason = match self.capture(run, front).await? {
            Ok(shot) => return Ok(shot),
            Err(reason) => reason,
        };
        // A protected app could have come to the front.
        self.front(run).await?;
        Err(match reason {
            // The iPhone's own words could quote the screen.
            Reason::Phone(Fault::Failed(_)) => {
                "the iPhone did not show its screen. Try again".into()
            }
            reason => explain(&reason),
        })
    }

    fn may_be_in_switcher(&self) -> bool {
        self.switcher.is_open() && protects_any(&**self.access)
    }

    /// Right after something that left the app switcher, whoever asked for it.
    /// Forgets it once it is surely gone from the screen.
    async fn leave_switcher(&mut self, front: Option<&Front>) {
        self.switcher.memory.watch.has_left();
        // Not by hand.
        self.switcher.under = front.cloned();
        if let Some(front) = front {
            self.wait_for_switcher(front).await;
        }
    }

    /// Without protected apps nobody waits, but it is not forgotten either, because
    /// the user could protect one at any time.
    async fn wait_for_switcher(&mut self, front: &Front) {
        let keep_out = match self.access.protected() {
            Ok(apps) if self.switcher.is_open() && !apps.is_empty() => apps,
            _ => return,
        };
        let gone = self
            .switcher
            .memory
            .watch
            .gone(self.phone, front, keep_out)
            .await;
        if let Ok(shot) = gone {
            *self.latest = shot.map(|shot| shot.id);
            self.switcher.memory.is_gone();
            self.switcher.under = None;
        }
    }

    async fn capture(
        &mut self,
        run: &Run<'_>,
        front: Option<Front>,
    ) -> Result<Result<Shot, Reason>, String> {
        if self.may_be_in_switcher() {
            return Ok(Err(Reason::AppSwitcher));
        }
        let shot = match front {
            Some(front) => self.apart(run, None)?.capture_of(front).await,
            None => self.phone.capture().await,
        };
        if let Ok(shot) = &shot {
            *self.latest = Some(shot.id);
        }
        Ok(shot)
    }

    /// Lets the agent see a picture, if the same allowed app was in front before
    /// and after it was taken.
    async fn view(
        &mut self,
        run: &Run<'_>,
        before: Front,
        shot: Shot,
        at: Instant,
    ) -> Result<View, String> {
        self.captures.remove(&run.caller.connection);
        if self.may_be_in_switcher() {
            return Err(SWITCHER.into());
        }
        let after = self.front(run).await?;
        if after != before {
            return Err("the app in front changed while the picture was taken. Try again".into());
        }
        self.show(run, after, shot, at)
    }

    /// Like [`Self::view`], when the control module has already asked again after the
    /// picture, and the same app was still in front.
    fn view_checked(
        &mut self,
        run: &Run<'_>,
        front: Front,
        shot: Shot,
        at: Instant,
    ) -> Result<View, String> {
        self.captures.remove(&run.caller.connection);
        let front = self.may_use(run, front)?;
        self.show(run, front, shot, at)
    }

    fn show(
        &mut self,
        run: &Run<'_>,
        after: Front,
        shot: Shot,
        at: Instant,
    ) -> Result<View, String> {
        // This also covers pictures returned with an action or a batch.
        if after == Front::Locked {
            return Err(LOCKED.into());
        }
        self.phone.accept_image(&shot);
        *self.numbers += 1;
        let app = match &after {
            Front::App(id) => Some(id.clone()),
            Front::Home => Some("the Home Screen".into()),
            _ => None,
        };
        let capture = Capture {
            number: *self.numbers,
            shot: shot.id,
            original: Arc::from(shot.png.as_slice()),
            watch: self.phone.picture_watch(shot.id),
            orientation: shot.orientation,
            front: after,
            at,
            takes: run.takes,
        };
        self.captures
            .retain(|_, c| c.at.elapsed() < self.limits.seen);
        self.captures.insert(run.caller.connection.clone(), capture);
        self.looked.insert(run.caller.connection.clone(), run.takes);
        Ok(View {
            png: shot.png,
            capture: *self.numbers,
            app,
        })
    }

    async fn act(&mut self, run: &Run<'_>, reply: &Reply) -> Result<Acted, String> {
        let must_look = self.must_look.contains(&run.caller.connection);
        if must_look && !matches!(run.order, Order::Open { .. }) {
            return Err(LEFT.into());
        }
        let mut then = run.order.then().clone();
        let chosen = match run.order.clone() {
            Order::TapNamed { named, press, .. } => Some(Chosen {
                named,
                layout: None,
                press,
                again: then.choice_goal().map(str::to_owned),
            }),
            Order::Pick {
                screen,
                number,
                press,
                ..
            } => {
                let (named, before, layout) = self.picked(run, &screen, number)?;
                let goal = match &mut then {
                    Then::Choices(goal) => goal.get_or_insert(before).clone(),
                    _ => before,
                };
                Some(Chosen {
                    named,
                    layout: Some(layout),
                    press,
                    again: Some(goal),
                })
            }
            _ => None,
        };
        // Before asking what is in front, so that the answer is new when it is used.
        let (mut opened, link) = match run.order {
            Order::Open { app, link, .. } => {
                let link = link.as_ref().map(|link| self.link_for(app, link));
                (Some(self.app_called(app).await?), link.transpose()?)
            }
            _ => (None, None),
        };
        // Agents may open it, and then only show the way in it.
        let mut guided = match &opened {
            Some(app) if !self.access.may_open(app)? => {
                return Err(not_to_open(&**self.access, app).into());
            }
            Some(app) if self.access.is_protected(app)? => Some(app.clone()),
            _ => None,
        };
        let named = match run.order {
            Order::Tap { capture, .. }
            | Order::Scroll { capture, .. }
            | Order::Type { capture, .. } => Some(*capture),
            _ => None,
        };
        let (front, in_guided) = match opened {
            Some(_) => self.front_to_leave(run).await?,
            None if matches!(run.order, Order::TapNamed { .. } | Order::ScrollRead { .. }) => {
                let (front, app) = self.front_to_guide(run, false).await?;
                guided = app;
                (front, false)
            }
            None => (self.front_for(run, named).await?, false),
        };
        // It is left without a look, see [`Guiding`].
        if must_look && !in_guided {
            return Err(LEFT.into());
        }
        if front == Front::Locked {
            return Err(LOCKED.into());
        }
        let mut hides_picture = false;
        if guided.is_some() {
            if chosen.as_ref().is_some_and(|c| c.press != Press::Once) {
                return Err(ONLY_ROWS.into());
            }
            hides_picture = then == Then::Picture;
            if hides_picture {
                then = Then::Nothing;
            }
            *run.guided.borrow_mut() = guided.clone();
        } else {
            run.apps.borrow_mut().extend(opened.clone());
        }
        let seen = match run.order {
            Order::Tap { capture, .. }
            | Order::Scroll { capture, .. }
            | Order::Type { capture, .. } => Some(self.seen(run, *capture, &front).await?),
            // Nobody can look before something was opened.
            Order::Open { .. } if in_guided || self.may_be_in_switcher() => None,
            _ => {
                self.check_looked(run)?;
                None
            }
        };
        match (&opened, &front) {
            (Some(app), _) | (None, Front::App(app)) => self.live.aim(run.input, app),
            _ => {}
        }
        // The control module compares this again right before every input.
        let expect = Some(match &front {
            Front::App(id) => Expect::App(id.clone()),
            _ => Expect::Home,
        });
        let types_by_reading = matches!(run.order, Order::TypeRead { .. });
        let scrolls_by_reading = matches!(run.order, Order::ScrollRead { .. });
        if chosen.is_some() || types_by_reading || scrolls_by_reading {
            if self.switcher.memory.watch.is_leaving() {
                self.wait_for_switcher(&front).await;
            }
            if self.may_be_in_switcher() {
                return Err(SWITCHER.into());
            }
        }
        if reply.is_closed() {
            return Err("the agent left".into());
        }
        run.order.check(&**self.access, run.caller, run.takes)?;
        // An app that is opened again looks the same, and that is no failure.
        if opened.is_none() {
            let look = self.looks.get(&run.caller.connection);
            let mut look = look.copied().unwrap_or_default();
            if types_by_reading || matches!(run.order, Order::Type { .. }) {
                // What is in most fields is withheld, so a text says the same then.
                look.text = None;
            }
            run.before.set(look);
        }
        let mut events = self.phone.events();
        let control = self.asking(run, &self.apart(run, guided.as_deref())?);
        let task = self
            .tasks
            .begin(&**self.access, run.caller, run.takes, &front);
        let grants = match guided {
            Some(_) if opened.is_some() => None,
            Some(_) => {
                self.guiding.tapped(&run.caller.connection);
                None
            }
            None => Some(self.guiding.end()),
        };
        run.give(&**self.access);
        let mut found = None;
        let report = match (run.order.clone(), chosen) {
            (Order::Tap { at, press, .. }, _) => {
                let tap = Tap {
                    expect,
                    seen,
                    target: Target::Point(at),
                    press,
                    wait: then.wait(Wait::Checked),
                };
                control.tap(tap).await
            }
            (
                _,
                Some(Chosen {
                    named,
                    layout,
                    press,
                    again,
                }),
            ) => {
                let keep_out = run.keep_out.borrow().clone().unwrap_or_default();
                let is_guided = guided.is_some();
                let tap = TapRead {
                    how: Read {
                        keep_out: without(keep_out, guided.as_deref()),
                        quick: !is_guided,
                        reader: run.caller.connection.clone(),
                        ..Read::default()
                    },
                    seen: named.screen.clone(),
                    expect,
                    press,
                    wait: then.wait(Wait::Checked),
                };
                let (key, pick, why) = elements::with_hint(elements::Wanted::Named(named));
                let key = key.filter(|_| !is_guided);
                let (steps, app) = (task.clone(), learn::app_of(&front));
                let is_typing = Arc::new(AtomicBool::new(false));
                let typing = is_typing.clone();
                let pick = move |tree: &Tree, hint| {
                    typing.store(is_guided && guide::is_typing(tree), Ordering::Relaxed);
                    let known = is_guided.then(|| guide::told(tree));
                    let mut picked = pick.choose(known.as_ref().unwrap_or(tree), hint)?;
                    let named = elements::named(known.as_ref().unwrap_or(tree), &picked);
                    if is_guided {
                        picked = guide::to_press(tree, &picked).ok_or(ONLY_ROWS)?;
                    }
                    steps.note(|trail| trail.aims(app.clone(), named));
                    Ok(picked)
                };
                let mut report = control.tap_with_hint(tap, key, layout, pick).await;
                // When nothing was tapped, it can come with a newer reading.
                let newer = report.tree.as_ref().filter(|_| is_guided);
                if is_typing.load(Ordering::Relaxed) || newer.is_some_and(guide::is_typing) {
                    self.guiding.typing();
                }
                if is_guided && report.outcome == Outcome::NotSent && newer.is_none() {
                    // Its reason need not say that another app came to the front.
                    self.front_there(run).await?;
                }
                if is_guided {
                    // They could show more than is told.
                    (report.screen, report.capture) = (None, None);
                    if matches!(report.reason, Some(Reason::Overlapped(_))) {
                        report.reason = Some(Reason::Covered);
                    }
                }
                if report.outcome == Outcome::NotSent && report.reason == Some(Reason::ScreenMoved)
                {
                    // Its own words are about a picture.
                    report.reason = Some(Reason::Moved);
                }
                found = match (&report.reason, report.tree.take()) {
                    (Some(Reason::NotPicked(_)), _) => match why.take() {
                        Some(why) => Some((NOT_ONE, why.to_string())),
                        None => return Err(ONLY_ROWS.into()),
                    },
                    (_, Some(tree)) => {
                        let text = self.changed_screen(run, tree, is_guided, again.as_deref());
                        Some((CHOOSE_AGAIN, text))
                    }
                    _ => None,
                };
                report
            }
            (Order::Scroll { direction, .. }, _) => {
                let scroll = Scroll {
                    expect,
                    seen,
                    direction,
                    until: None,
                    max_steps: 1,
                };
                control.scroll(scroll).await
            }
            (
                Order::ScrollRead {
                    direction, screen, ..
                },
                _,
            ) => {
                let keep_out = run.keep_out.borrow().clone().unwrap_or_default();
                let is_guided = guided.is_some();
                let swipe = SwipeRead {
                    how: Read {
                        keep_out: without(keep_out, guided.as_deref()),
                        quick: !is_guided,
                        reader: run.caller.connection.clone(),
                        ..Read::default()
                    },
                    seen: screen,
                    direction,
                    wait: then.wait(Wait::Drawn),
                };
                let mut report = if is_guided {
                    let guiding = self.guiding.clone();
                    let may_start = move |tree: &Tree, point| {
                        if guide::is_typing(tree) {
                            guiding.typing();
                        }
                        guide::may_swipe_from(tree, point)
                    };
                    control.swipe_read_from(swipe, may_start).await
                } else {
                    control.swipe_read(swipe).await
                };
                let newer = report.tree.take();
                if is_guided {
                    if newer.as_ref().is_some_and(guide::is_typing) {
                        self.guiding.typing();
                    }
                    if report.outcome == Outcome::NotSent && newer.is_none() {
                        // Its reason need not say that another app came to the front.
                        self.front_there(run).await?;
                    }
                    if matches!(report.reason, Some(Reason::NotPicked(_))) {
                        return Err(NO_SWIPE.into());
                    }
                    // They could show more than is told.
                    (report.screen, report.capture) = (None, None);
                }
                found = newer.map(|tree| {
                    let text = self.changed_screen(run, tree, is_guided, then.choice_goal());
                    (SCROLL_AGAIN, text)
                });
                report
            }
            (
                Order::Type {
                    text,
                    keyboard,
                    keep_words,
                    ..
                },
                _,
            ) => {
                let text = Type {
                    expect,
                    seen,
                    text,
                    field: Field::Vouched(keyboard),
                    method: match keep_words {
                        true => Method::KeepWords,
                        false => Method::Keys,
                    },
                    clear: false,
                    submit: false,
                };
                // Always lets go of the keyboard, which hides the one on the screen.
                control.type_text_and(text, then.wait(Wait::Drawn)).await
            }
            (
                Order::TypeRead {
                    text,
                    screen,
                    keep_words,
                    ..
                },
                _,
            ) => {
                let typed = TypeRead {
                    how: Read {
                        keep_out: run.keep_out.borrow().clone().unwrap_or_default(),
                        quick: true,
                        reader: run.caller.connection.clone(),
                        ..Read::default()
                    },
                    seen: screen,
                    text,
                    keep_words,
                    wait: then.wait(Wait::Checked),
                };
                let mut report = control.type_read(typed).await;
                found = report.tree.take().map(|tree| {
                    let text = self.changed_screen(run, tree, false, then.choice_goal());
                    (TYPE_AGAIN, text)
                });
                report
            }
            (Order::Open { app, .. }, _) => {
                let mut launch = Launch {
                    app: opened.clone().unwrap_or(app),
                    // From then on the iPhone tells when the owner leaves Settings.
                    ready: then == Then::Picture || guided.is_some(),
                    link,
                    ..Launch::default()
                };
                if self.switcher.is_open() {
                    self.switcher.begins();
                }
                let report = control.open(launch.clone()).await;
                // A link is only for the app that was named by its bundle ID.
                let meant = match launch.link {
                    None => control.app_meant(&launch.app, &report).await,
                    Some(_) => None,
                };
                match meant {
                    None => report,
                    Some(id) => {
                        if self.access.is_protected(&id).unwrap_or(true) {
                            run.ended.set(Some(Outcome::NotSent));
                            if let Some(grants) = grants {
                                self.guiding.go_on(grants);
                            }
                            return Err(not_to_open(&**self.access, &id).into());
                        }
                        run.apps.borrow_mut().push(id.clone());
                        self.live.aim(run.input, &id);
                        opened = Some(id.clone());
                        launch.app = id;
                        control.open(launch).await
                    }
                }
            }
            _ => {
                return Err("this is not an action".into());
            }
        };
        run.ended.set(Some(report.outcome));
        run.left_behind.replace(report.left_behind().collect());
        let is_opened = opened.is_some();
        task.note(|trail| learn::ended(trail, run.order, &report, opened));
        let seen = [
            report.reason.as_ref().and_then(Reason::front),
            report.front.as_ref(),
        ];
        let seen: Vec<Front> = seen.into_iter().flatten().cloned().collect();
        if run.stopping.get() {
            seen.iter().for_each(|front| self.guiding.saw(front));
            return Err("it was stopped".into());
        }
        let is_still = is_still_after(&mut events, report.input).await;
        match (report.outcome, grants) {
            (Outcome::NotSent, Some(grants)) => self.guiding.go_on(grants),
            (Outcome::Sent, None) if is_opened && !in_guided => {
                self.guiding.opened(&run.caller.connection, run.takes)
            }
            _ => {}
        }
        seen.iter().for_each(|front| self.guiding.saw(front));
        let mut acted = self.outcome(run, report, &front, &then, is_still).await;
        if guided.is_some() && (is_opened || hides_picture) && acted.outcome == Outcome::Sent {
            acted.add(GUIDED);
        }
        // A draft needs this permission too.
        if acted.outcome == Outcome::Sent
            && self.access.permit(run.caller, Need::Look).is_ok()
            && let Some(offer) = self.tasks.offer(&task)
        {
            acted.add(&offer);
        }
        if let Some((why, found)) = found {
            // A protected app could have come to the front.
            self.front_there(run).await?;
            acted.detail = Some(why.into());
            acted.found = Some(found);
        }
        Ok(acted)
    }

    /// Once the owner had control, the iPhone may look different, so an agent has to
    /// look before it does anything. One that may not look cannot do that.
    fn check_looked(&self, run: &Run<'_>) -> Result<(), String> {
        let looked = run.takes == 0 || self.looked.get(&run.caller.connection) == Some(&run.takes);
        if looked || self.access.permit(run.caller, Need::Look).is_err() {
            return Ok(());
        }
        Err(NOT_LOOKED.into())
    }

    /// Checks the picture that the agent decided on, and returns the one to name
    /// to the control module.
    async fn seen(&mut self, run: &Run<'_>, number: u64, front: &Front) -> Result<ShotId, String> {
        let shot = self.own_picture(run, number, front)?;
        if *self.latest == Some(shot) {
            return Ok(shot);
        }
        // Another agent has looked since, but nobody sent an input. The control
        // module accepts only the newest picture of all, so it needs one.
        let original = &self.captures[&run.caller.connection];
        let (expected, watch, png) = (
            original.orientation,
            original.watch,
            original.original.clone(),
        );
        let fresh = self.picture(run, None).await?;
        if fresh.orientation != expected
            || watch.is_some() && self.phone.picture_watch(fresh.id) != watch
        {
            return Err(CHANGED.into());
        }
        let same = tokio::task::spawn_blocking(move || {
            crate::control::picture::Image::new(png)
                .same(&crate::control::picture::Image::new(fresh.png))
        })
        .await
        .unwrap_or(false);
        if !same {
            return Err(CHANGED.into());
        }
        self.own_picture(run, number, front)?;
        Ok(fresh.id)
    }

    /// The picture that the agent decided on, if it may still count.
    fn own_picture(&self, run: &Run<'_>, number: u64, front: &Front) -> Result<ShotId, String> {
        let capture = self
            .captures
            .get(&run.caller.connection)
            .filter(|c| c.number == number && c.takes == run.takes)
            .ok_or(NOT_NEWEST)?;
        if capture.front != *front {
            return Err(CHANGED.into());
        }
        if capture.at.elapsed() > self.limits.seen {
            return Err(OLD.into());
        }
        Ok(capture.shot)
    }

    /// The bundle ID, also of an app that the owner protects.
    async fn app_called(&self, app: &str) -> Result<String, String> {
        match self.phone.resolve(app).await {
            Ok(id) if is_bundle_id(&id) => Ok(id),
            Err(Reason::AppChoice(same)) if same.is_empty() => self.app_at_home(app).await,
            Ok(_) | Err(Reason::AppChoice(_)) => Err(NO_SUCH_APP.into()),
            Err(reason) => Err(explain(&reason)),
        }
    }

    /// The bundle ID of the one app with exactly this name on the Home Screen. A protected
    /// app is not found that way, so that no answer tells its name.
    async fn app_at_home(&self, app: &str) -> Result<String, String> {
        if !names::may_be_at_home(app) {
            return Err(NO_SUCH_APP.into());
        }
        let home = self.phone.home_names().await;
        let home = home.map_err(|reason| explain(&reason))?;
        let ids: HashSet<String> = home
            .into_iter()
            .filter(|one| one.name == app)
            .map(|one| one.bundle_id)
            .collect();
        let mut ids = ids.into_iter();
        match (ids.next(), ids.next()) {
            (Some(id), None) if !self.access.is_protected(&id)? => Ok(id),
            _ => Err(NO_SUCH_APP.into()),
        }
    }

    /// The bundle ID, unless the owner protects that app. For what goes on in that app.
    async fn app_to_use(&mut self, run: &Run<'_>, app: &str) -> Result<String, String> {
        let id = self.app_called(app).await?;
        if self.access.is_protected(&id)? {
            return Err(not_to_open(&**self.access, &id).into());
        }
        run.apps.borrow_mut().push(id.clone());
        Ok(id)
    }

    /// The link itself, if an agent may have it opened in this app.
    fn link_for(&self, app: &str, link: &Given) -> Result<String, String> {
        check_link(&**self.access, app, &link.0).map(Checked::into_link)
    }

    /// Like the function, but says when the other app in front is a protected one or
    /// the lock screen.
    fn explain(&self, reason: &Reason) -> String {
        match reason {
            Reason::WrongApp { actual, .. }
            | Reason::NotInFront(actual)
            | Reason::KeptOut(actual) => match actual {
                Front::Locked => LOCKED.into(),
                Front::Unclear(_) => unclear(actual).into(),
                Front::App(app) if self.access.is_protected(app).unwrap_or(true) => {
                    not_to_use(&**self.access, app).unwrap_or(PROTECTED).into()
                }
                _ => explain(reason),
            },
            _ => explain(reason),
        }
    }

    /// What the agent learns about an input, with a picture where possible.
    /// `before` was in front then.
    async fn outcome(
        &mut self,
        run: &Run<'_>,
        report: Report,
        before: &Front,
        then: &Then,
        is_still: bool,
    ) -> Acted {
        let why = report.reason.as_ref().map(|r| self.explain(r));
        let detail: Vec<_> = why
            .into_iter()
            .chain(report.left_behind().map(Into::into))
            .collect();
        let mut acted = Acted {
            outcome: report.outcome,
            is_partial: report.is_partial(),
            detail: (!detail.is_empty()).then(|| detail.join(". ")),
            found: None,
            view: None,
            text: None,
            unchanged: None,
            taken_over: false,
            opened: None,
        };
        if acted.is_partial {
            acted.add(PARTLY);
        }
        if matches!(run.order, Order::TypeRead { .. }) {
            let is_not_sent = report.outcome == Outcome::NotSent;
            let is_exact = report.outcome == Outcome::Sent
                && report.reason.is_none()
                && (report.typed.as_ref()).is_some_and(|t| t.verdict == Verdict::Exact);
            match &report.reason {
                None if is_exact => acted.add(TEXT_IS_THERE),
                Some(Reason::FieldUnclear) if is_not_sent => acted.add(TAP_FIELD),
                // Its own words are about a tap or a picture.
                Some(Reason::Moved | Reason::ScreenMoved) if is_not_sent => {
                    acted.detail = Some(MOVED_BEFORE_TEXT.into());
                }
                _ => {}
            }
        }
        if matches!(run.order, Order::ScrollRead { .. })
            && report.outcome == Outcome::NotSent
            && matches!(report.reason, Some(Reason::Moved | Reason::ScreenMoved))
        {
            acted.detail = Some(MOVED_BEFORE_SCROLL.into());
        }
        if report.reason == Some(Reason::StillDown) {
            run.held.set(true);
        }
        if report.outcome == Outcome::NotSent {
            return acted;
        }
        // They show the screen as it was before this.
        self.captures.clear();
        self.looks.clear();
        let opened = matches!(run.order, Order::Open { .. }) && report.outcome == Outcome::Sent;
        // From before it was gone.
        let early = self.may_be_in_switcher();
        if opened && report.reason.is_none() {
            acted.opened = report.front.as_ref().and_then(learn::app_of);
            self.leave_switcher(report.front.as_ref()).await;
        }
        let may_look = self.access.permit(run.caller, Need::Look).is_ok();
        if may_look && is_still && report.outcome == Outcome::Sent {
            acted.unchanged = Some(Unchanged::Still);
        }
        let (goal, what) = match then {
            Then::Picture => (None, None),
            Then::Text => (None, Some("text")),
            Then::Choices(goal) => (Some(goal.as_deref().unwrap_or_default()), Some("list")),
            Then::Nothing => return acted,
        };
        if let Some(what) = what {
            if may_look && report.outcome == Outcome::Sent {
                let front = if opened { report.front.as_ref() } else { None };
                let front = front.unwrap_or(before);
                match self.read_result(run, Some(front), goal).await {
                    Ok((text, is_same)) => {
                        acted.text = Some(Box::new(text));
                        if let Some(is_same) = is_same {
                            acted.compare(is_same, Unchanged::SameText);
                        }
                    }
                    Err(why) => acted.add(&format!("No {what}: {why}")),
                }
            }
            return acted;
        }
        let at = Instant::now();
        // With a reading, the front could be from another moment.
        let has_apps = run
            .keep_out
            .borrow()
            .as_ref()
            .is_some_and(|k| !k.is_empty());
        let is_checked = has_apps && report.screen.is_none();
        let shot = report.capture.filter(|_| !early);
        if let Some(shot) = &shot {
            *self.latest = Some(shot.id);
        }
        let view = match (shot, report.front) {
            _ if !may_look => return acted,
            (Some(shot), Some(front)) if is_checked => self.view_checked(run, front, shot, at),
            (Some(shot), Some(front)) => self.view(run, front, shot, at).await,
            (None, Some(front)) if opened => {
                let opened = self.clock.launched().unwrap_or(at);
                sleep_until(opened + OPENING).await;
                match self.picture(run, Some(front.clone())).await {
                    Ok(shot) => self.view_checked(run, front, shot, at),
                    Err(why) => Err(why),
                }
            }
            _ if report.outcome != Outcome::Sent => return acted,
            _ => Err(
                "the screen kept moving, or another app came to the front. Take a new \
                      screenshot"
                    .into(),
            ),
        };
        match view {
            Ok(view) => acted.view = Some(Box::new(view)),
            Err(why) => acted.add(&format!("No picture: {why}")),
        }
        acted
    }
}

/// Whether the screen was watched after this tap, and nothing on it changed. When that is
/// not known yet, nobody waits for it.
async fn is_still_after(events: &mut event::Events, input: Option<u64>) -> bool {
    let mut is_still = false;
    while let Ok(Some(event)) = timeout(Duration::ZERO, events.next()).await {
        if input.is_some() && event.input == input {
            is_still = event.state == Some(event::State::NoChange);
        }
    }
    is_still
}

const PARTLY: &str = "Look at the field. If all of the text is there, go on. If not, correct what is \
different, and do not enter the whole text again. The iPhone may have corrected words by itself. If \
iphone_read_screen lists the delete key of the keyboard on the screen, you can tap it by its name, once for each \
character. If not, ask the user to correct the text";
const PICTURE_MOVED: &str = "the screen moved while the picture was taken. You can take a new screenshot \
right away. There is none while the screen keeps moving, such as in a film";
const SWITCHER: &str = "the app switcher may be open. Open an app first, and another one if that is not enough. \
                        Going home only counts when an app was in front before";
const CHANGED_WHILE_READING: &str = "the app in front changed while the screen was read. Try again";
const OTHER_APP: &str = "another app came to the front. Look at the screen before you go on";
const LOCKED: &str = "the iPhone is locked. Ask the user to unlock it";
const OLD: &str = "that capture is too old or was already used. Take a new screenshot";
const NOT_NEWEST: &str = "that is not your newest capture. Take a new screenshot";
const NOT_LOOKED: &str =
    "the user had control of the iPhone. Take a new screenshot or read the screen first";
const LOOK_FIRST: &str =
    "an earlier input may or may not have arrived. Take a new screenshot or read the screen first";
/// The agent also gets what was found. The owner's page and the log do not.
const NOT_ONE: &str = "nothing was tapped, because it is not clear what to tap";
const MOVED: &str = "nothing was tapped, because the screen changed before the tap or keeps moving. Look \
at it again";
const CHOOSE_AGAIN: &str = "nothing was tapped, because the screen changed before the tap or keeps moving. \
Choose again from the screen below, with its number";
const TYPE_AGAIN: &str = "nothing was typed, because the screen changed before the text or keeps moving. \
Decide again from the screen below, with its number";
const MOVED_BEFORE_TEXT: &str = "nothing was typed, because the screen changed before the text or keeps moving. \
Read it again";
const SCROLL_AGAIN: &str = "nothing was scrolled, because the screen changed before it or keeps moving. \
Decide again from the screen below, with its number";
const MOVED_BEFORE_SCROLL: &str = "nothing was scrolled, because the screen changed before it or keeps moving. \
Read it again";
const TEXT_IS_THERE: &str = "The field was read afterwards, and all of the text is there";
const TAP_FIELD: &str = "If no field has the cursor, tap one by its name with `answer` \"text\", and use the \
number of that screen. If this one may be for a password, ask the user to type there";
const OLD_SCREEN: &str = "nothing was sent, because that screen is not one of the last 8 that you read. When \
many agents use the iPhone, fewer are known. Read it again and choose from that";
const NONE_OF_THESE: &str = "0 is none of these, so nothing was tapped. Read the whole screen";
const NO_SUCH_NUMBER: &str = "nothing was tapped, because that list does not have this number. \
Choose a number from it, or ask iphone_read_screen for new choices";
const NEEDS_NAME: &str = "nothing was tapped, because this may be hard to undo, so a number is not enough. Ask the user \
first, then tap it by its name, or by its type if it has none";
const OVERLAPPED: &str = "nothing was tapped, because something else on the screen is in the same place. Take a \
screenshot and tap a point";
const NO_SUCH_APP: &str = "no single installed app has this name. iphone_names lists short names. If the app is \
not there, ask the user for its exact name or its bundle ID, which `ohand apps` shows them";
const NOT_IN_FRONT: &str = "the app was opened, but something else is in front. Take a screenshot or read the \
screen to see what it is";
const NO_DIRECTION: &str =
    "the iPhone did not confirm a supported direction. Read the screen again before input";
const PROTECTED_TO_OPEN: &str = "blocked: the user protects this app. Ask the user to do this";
const NO_EARLIER_APP: &str = "no earlier app is known. Open the one you mean instead";
pub(super) const TOO_MANY: &str = "too many of your requests are waiting. Send one after the other";

/// Reasons that tell the agent what to do, and what the owner reads instead.
const FOR_OWNER: [(&str, &str); 38] = [
    (DISCONNECTED, "You disconnected this agent."),
    (
        NO_PERMISSION,
        "You did not give this agent that permission.",
    ),
    (CHANGED, "The screen had changed to another app."),
    (OLD, "The agent's picture of the screen was too old."),
    (
        NOT_NEWEST,
        "The agent's picture of the screen was out of date.",
    ),
    (
        NOT_LOOKED,
        "The agent had not looked at the screen since you gave control back.",
    ),
    (
        LOOK_FIRST,
        "The agent had not checked whether its last action arrived.",
    ),
    (
        LEFT,
        "The agent left before it learned what its last action did, and has not looked since.",
    ),
    (
        NOT_ONE,
        "The screen did not have exactly one thing with the name that the agent gave.",
    ),
    (MOVED, "The screen changed before the tap."),
    (CHOOSE_AGAIN, "The screen changed before the tap."),
    (TYPE_AGAIN, "The screen changed before the text."),
    (MOVED_BEFORE_TEXT, "The screen changed before the text."),
    (SCROLL_AGAIN, "The screen changed before the scroll."),
    (MOVED_BEFORE_SCROLL, "The screen changed before the scroll."),
    (
        OLD_SCREEN,
        "The agent chose from a screen that it had read too long ago.",
    ),
    (
        OVERLAPPED,
        "Two things on the screen are in the same place, so it was not clear which one a tap would reach.",
    ),
    (NO_SUCH_APP, "No single installed app has this name."),
    (PROTECTED, "You protect the app that is in front."),
    (PROTECTED_TO_OPEN, "You protect this app."),
    (
        CLOSED,
        "Somebody else logged in to this app, so this agent may not use it.",
    ),
    (
        GUIDED,
        "Agents may only show you the way in the app that is in front.",
    ),
    (
        ONLY_ROWS,
        "You protect this app, and this would do more than open another screen.",
    ),
    (
        NO_SWIPE,
        "You protect this app, and scrolling there could change a setting.",
    ),
    (
        READ_AGAIN,
        "You protect this app, and the agent has not read it for a while.",
    ),
    (
        NOT_OPENED,
        "You protect this app, and it may be you who opened it.",
    ),
    (HIDDEN, "The iPhone does not say which app is in front."),
    (UNCLEAR, "It is not clear which app is in front."),
    (ASKS_LOCATION, "iOS asked something about the location."),
    (ASKS, "iOS asked something."),
    (
        NOT_IN_FRONT,
        "The app was opened, but something else is in front.",
    ),
    (
        NO_SUCH_NUMBER,
        "The agent chose a number that its list does not have.",
    ),
    (
        NO_DIRECTION,
        "The iPhone did not say which way its screen is turned.",
    ),
    (LOCKED, "The iPhone is locked."),
    (TOO_MANY, "The agent sent too many requests at once."),
    (NO_EARLIER_APP, "It is not known which app was open before."),
    (batch::NOTHING, "The agent's steps did nothing."),
    (
        batch::NO_CAPTURE,
        "The agent did not say which picture of the screen it used.",
    ),
];

/// The same reason in words for the owner.
pub fn for_owner(why: &str) -> String {
    let said = FOR_OWNER.iter().find_map(|(agent, owner)| {
        // Something about the finger may follow.
        let rest = why.strip_prefix(agent)?.trim_start_matches(". ");
        Some(format!("{owner} {rest}").trim_end().to_owned())
    });
    said.unwrap_or_else(|| why.to_owned())
}

/// Every reason that [`for_owner`] has words for.
#[cfg(test)]
pub fn said_to_the_owner() -> impl Iterator<Item = &'static str> {
    FOR_OWNER.iter().map(|(_, owner)| *owner)
}

fn result_name(answer: &Answer) -> String {
    let name = match answer {
        Answer::Batch(batch) => return batch.log(),
        Answer::Checked(check) => return check.log(),
        Answer::Status(..) | Answer::View(_) | Answer::Text(_) | Answer::Drafted(_) => "ok",
        Answer::Failed(_) => "failed",
        Answer::Acted(acted) => match acted.outcome {
            Outcome::Sent if acted.is_partial => "sent in part",
            Outcome::Sent => "sent",
            Outcome::NotSent => "not_sent",
            Outcome::Unknown => "unknown",
        },
    };
    name.into()
}

/// For the agent. The control module's own words may name the app in front,
/// which could be a protected one.
fn explain(reason: &Reason) -> String {
    match reason {
        Reason::WrongApp { .. } => CHANGED.into(),
        Reason::NotInFront(_) => NOT_IN_FRONT.into(),
        Reason::MayBeCovered => OLD.into(),
        Reason::AppHidden => HIDDEN.into(),
        Reason::KeptOut(_) => PROTECTED.into(),
        Reason::AppSwitcher => SWITCHER.into(),
        Reason::NoEarlierApp => NO_EARLIER_APP.into(),
        Reason::LookFirst => LOOK_FIRST.into(),
        Reason::Moved => MOVED.into(),
        // What it is, but nothing of its text.
        Reason::Overlapped(what) => format!("{OVERLAPPED}. It is a {what}"),
        Reason::Covered => OVERLAPPED.into(),
        Reason::OldMark => OLD_SCREEN.into(),
        Reason::UsedScreen => format!("{reason}. Read it again"),
        Reason::OrientationUnknown => NO_DIRECTION.into(),
        Reason::ScreenMoved => PICTURE_MOVED.into(),
        Reason::NotConnected(why) => {
            let cause = Cause::of(why);
            let why = Why::from(cause);
            // Only the agent has to wait for the others.
            let whose = if cause.is_failure() {
                "Tell the user: "
            } else {
                ""
            };
            format!(
                "not connected to the iPhone. {} {whose}{}",
                why.message, why.next
            )
        }
        // Device messages can quote the screen. An input may have arrived, so
        // nothing is said about trying again.
        Reason::Phone(Fault::Failed(_)) => "the iPhone could not complete the request".into(),
        Reason::Phone(Fault::Lost(_)) => "the connection to the iPhone was lost".into(),
        Reason::Phone(Fault::Slow) => {
            let next = Why::from(Cause::NoAnswer).next;
            format!("{reason}. If this stays so, tell the user: {next}")
        }
        reason => reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            handover::{self, LetGo},
            state::{Rights, Store, temporary},
            tests::*,
        },
        *,
    };
    use crate::{
        control::event::{Event, Events, Kind},
        fake::{Fake, Trouble},
    };

    fn worker(phone: Fake, access: &Switch) -> (Worker<impl FnOnce() -> Fake>, mpsc::Sender<Turn>) {
        let (jobs, queue) = mpsc::channel(QUEUE);
        let worker = Worker {
            phone: Some(|| phone),
            queue,
            locks: mpsc::channel(1).1,
            halting: Halting::default(),
            waiting: VecDeque::new(),
            access: Arc::new(access.clone()),
            live: Live::default(),
            started: Arc::default(),
            switcher: Switcher::new(Memory::new(None)),
            stopped_for: None,
            handed_over: false,
            looked: HashMap::new(),
            lists: HashMap::new(),
            readers: HashSet::new(),
            limits: Limits::default(),
            control: None,
            captures: HashMap::new(),
            looks: HashMap::new(),
            must_look: HashSet::new(),
            guiding: Guiding::default(),
            _hearing: None,
            numbers: 0,
            latest: None,
            dead: false,
            clock: Clock::default(),
            home: None,
            reach: None,
            session: None,
            steps: Steps::default(),
            logins: Logins::default(),
            vault: Arc::new(OnePassword),
            tasks: Tasks::default(),
            checks: Checks::default(),
        };
        (worker, jobs)
    }

    async fn told(events: &mut Events) -> Vec<Kind> {
        let mut kinds = Vec::new();
        while let Ok(Some(Event { kind, .. })) = timeout(WATCH / 10, events.next()).await {
            kinds.push(kind);
        }
        kinds
    }

    #[tokio::test]
    async fn tells_once_that_the_owner_has_the_iphone_and_that_it_is_back() {
        let access = Switch::default();
        let (mut worker, _jobs) = worker(Fake::default(), &access);
        let mut events = worker.control().events();
        worker.notice_take().await;
        assert_eq!(told(&mut events).await, [], "nobody took it");

        access.take();
        worker.notice_take().await;
        worker.notice_take().await;
        // `ohand take` again changes nothing.
        access.take();
        worker.notice_take().await;
        assert_eq!(told(&mut events).await, [Kind::Taken]);
        access.give();
        worker.notice_take().await;
        worker.notice_take().await;
        assert_eq!(told(&mut events).await, [Kind::Returned]);

        // Both before anyone looked.
        access.take();
        access.give();
        worker.notice_take().await;
        let both = [Kind::Taken, Kind::Returned];
        assert_eq!(told(&mut events).await, both);
    }

    #[tokio::test]
    async fn tells_it_once_when_an_input_was_running() {
        let (access, phone) = (Switch::default(), Fake::with(Trouble::Slow));
        let (mut worker, _jobs) = worker(phone.clone(), &access);
        let mut events = worker.control().events();
        worker.notice_take().await;
        let (reply, _answer) = oneshot::channel();
        let job = Job {
            caller: caller(),
            order: open("com.example.app"),
            reply,
            fate: Fate::default(),
            takes: 0,
            came: Instant::now(),
            input: None,
            longest: None,
            run: None,
            place: SharedPlace::default(),
        };
        let close = CancellationToken::new();
        tokio::join!(worker.handle(job, &close), async {
            in_use(&phone).await;
            access.take();
        });
        worker.notice_take().await;
        assert_eq!(told(&mut events).await, [Kind::Taken]);
    }

    async fn ask_as(worker: &mut Worker<impl FnOnce() -> Fake>, id: &str, order: Order) -> Answer {
        let (reply, answer) = oneshot::channel();
        let job = Job {
            caller: Caller {
                connection: id.into(),
                ..caller()
            },
            order,
            reply,
            fate: Fate::default(),
            takes: 0,
            came: Instant::now(),
            input: None,
            longest: None,
            run: None,
            place: SharedPlace::default(),
        };
        worker.handle(job, &CancellationToken::new()).await;
        answer.await.unwrap().0
    }

    // Use the test runtime for the desk so we can advance its clock between requests.
    #[tokio::test]
    async fn scrolling_in_settings_needs_a_reading_from_the_last_thirty_seconds() {
        let phone = Fake::default();
        phone.shows(long_settings_tree());
        let store = temporary();
        store.update(|s| s.guide(SETTINGS)).unwrap();
        let (id, _) = connect(&store, Rights::ALL, "test");
        let switch = Switch::default();
        let (mut worker, _jobs) = worker(phone.clone(), &switch);
        worker.access = Arc::new(store);
        worker.control();
        worker.notice_take().await;
        let mut ask = async |order| ask_as(&mut worker, &id, order).await;
        assert_eq!(ask(open(SETTINGS)).await.outcome(), Some(Outcome::Sent));
        let read = Order::Read {
            ids: false,
            sizes: false,
            part: Part::All,
        };
        let scroll = |answer: Answer| {
            let Answer::Text(text) = answer else {
                panic!("{answer:?}")
            };
            Order::ScrollRead {
                direction: Direction::Down,
                screen: screen_number(&text.text),
                then: Then::Text,
            }
        };
        let old = scroll(ask(read.clone()).await);
        let before = phone.actions();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(31)).await;
        tokio::time::resume();
        let refused = ask(old).await;
        assert_eq!(refused.outcome(), Some(Outcome::NotSent));
        assert!(
            matches!(&refused, Answer::Acted(a) if a.detail.as_deref() == Some(READ_AGAIN)),
            "{refused:?}"
        );
        assert!(!refused.shows_anything());
        assert_eq!(phone.actions(), before);
        let fresh = scroll(ask(read).await);
        assert_eq!(ask(fresh).await.outcome(), Some(Outcome::Sent));
    }

    /// A server can run for months, and agents may come with a new connection each time.
    #[tokio::test]
    async fn nothing_is_kept_of_connections_that_ended() {
        let store = temporary();
        let phone = Fake::default();
        let switch = Switch::default();
        let (mut worker, _jobs) = worker(phone, &switch);
        worker.access = Arc::new(store.clone());
        worker.control();
        worker.notice_take().await;
        let connect = || connect(&store, Rights::ALL, "test").0;
        let stays = connect();
        for n in 0..5 {
            let goes = connect();
            for (id, leaves) in [(&stays, false), (&goes, n % 2 == 0)] {
                let answer = ask_as(&mut worker, id, Order::Screenshot).await;
                assert!(matches!(answer, Answer::View(_)));
                if leaves {
                    // As if it had left before it learned what its input did.
                    worker.must_look.insert(id.clone());
                }
            }
            store.update(|s| s.disconnect(&goes)).unwrap();
        }
        let is_left = |id: &String| *id == stays;
        assert!(worker.looked.keys().filter(|id| !is_left(id)).count() <= 1);
        assert!(worker.captures.keys().filter(|id| !is_left(id)).count() <= 1);
        assert!(worker.must_look.len() <= 1);
        assert!(worker.looked.contains_key(&stays), "it is still there");
    }

    #[tokio::test]
    async fn text_that_is_ready_when_the_owner_takes_control_stays_here() {
        let (access, phone) = (Switch::default(), Fake::default());
        let (mut worker, _jobs) = worker(phone.clone(), &access);
        worker.control();
        worker.notice_take().await;
        // The app in front is checked after the reading.
        access.take_after(1);
        let (reply, answer) = oneshot::channel();
        let job = Job {
            caller: caller(),
            order: Order::Read {
                ids: false,
                sizes: false,
                part: Part::All,
            },
            reply,
            fate: Fate::default(),
            takes: 0,
            came: Instant::now(),
            input: None,
            longest: None,
            run: None,
            place: SharedPlace::default(),
        };
        worker.handle(job, &CancellationToken::new()).await;
        assert_eq!(answer.await.unwrap().0, Answer::Failed("taken".into()));
    }

    #[tokio::test]
    async fn a_picture_that_is_ready_when_the_owner_takes_control_stays_here() {
        let (access, phone) = (Switch::default(), Fake::default());
        let (mut worker, _jobs) = worker(phone.clone(), &access);
        worker.control();
        worker.notice_take().await;
        // The app in front is checked before and after the picture.
        access.take_after(2);
        let (reply, answer) = oneshot::channel();
        let job = Job {
            caller: caller(),
            order: Order::Screenshot,
            reply,
            fate: Fate::default(),
            takes: 0,
            came: Instant::now(),
            input: None,
            longest: None,
            run: None,
            place: SharedPlace::default(),
        };
        worker.handle(job, &CancellationToken::new()).await;
        assert_eq!(phone.looks(), 1, "it was taken");
        assert_eq!(answer.await.unwrap().0, Answer::Failed("taken".into()));
        assert!(worker.captures.is_empty());
    }

    #[test]
    fn withholding_a_comparison_keeps_the_delivery_status() {
        for taken in [false, true] {
            let mut batch = Batched::failed(1, true, String::new());
            batch.stopped_tap = Some(crate::control::StoppedTap {
                sent: true,
                screen: Some((
                    Front::App("com.example.app".into()),
                    crate::control::Change::Changed,
                )),
            });
            let mut answer = Answer::Batch(Box::new(batch));
            if taken {
                mark_taken(&mut answer, &mut String::new());
            } else {
                answer.hide("no permission");
            }
            let Answer::Batch(batch) = answer else {
                panic!()
            };
            let tap = batch.stopped_tap.unwrap();
            assert!(tap.sent && tap.screen.is_none());
        }
    }

    #[test]
    fn hides_every_picture_and_keeps_what_was_done() {
        let view = || {
            Some(Box::new(View {
                png: vec![1],
                capture: 1,
                app: None,
            }))
        };
        let acted = |view| {
            Answer::Acted(Acted {
                outcome: Outcome::Sent,
                is_partial: false,
                detail: Some("Before".into()),
                found: None,
                view,
                text: Some(Box::new(Text {
                    text: "a".into(),
                    app: None,
                    is_complete: true,
                })),
                unchanged: None,
                taken_over: false,
                opened: None,
            })
        };
        let (mut acted, mut only_text) = (acted(view()), acted(None));
        let mut batch = Answer::Batch(Box::new(Batched {
            outcome: Outcome::Sent,
            stopped: None,
            pictures: vec![(0, vec![1])],
            view: view(),
            text: Some(Box::new(Text {
                text: "a".into(),
                app: None,
                is_complete: true,
            })),
            unchanged: Some(Unchanged::SamePicture),
            ..Batched::failed(1, true, String::new())
        }));
        for answer in [&mut acted, &mut only_text, &mut batch] {
            assert!(answer.shows_anything());
            answer.hide("why");
            assert!(!answer.shows_anything());
            assert_eq!(answer.outcome(), Some(Outcome::Sent));
        }
        assert!(matches!(batch, Answer::Batch(batch) if batch.unchanged.is_none()));
        for (answer, what) in [(acted, "picture"), (only_text, "text")] {
            let Answer::Acted(acted) = answer else {
                panic!()
            };
            assert_eq!(acted.detail.unwrap(), format!("Before. No {what}: why"));
        }
    }

    #[tokio::test]
    async fn answers_again_when_the_count_starts_over() {
        let store =
            Store::open(&std::env::temp_dir().join(format!("ohand-{}", uuid::Uuid::new_v4())))
                .unwrap();
        let (_jobs, queue) = mpsc::channel(QUEUE);
        let switch = Switch::default();
        let mut worker = Worker {
            queue,
            access: Arc::new(store.clone()),
            ..self::worker(Fake::default(), &switch).0
        };
        worker.control();
        let longest = Duration::from_millis(300);
        let _serving = handover::serve(&store).unwrap();
        let take = handover::take(&store).unwrap();
        worker.notice_take().await;
        assert_eq!(handover::wait(&store, &take, longest), LetGo::Released);

        // The owner deletes the damaged file while the server runs.
        std::fs::remove_file(store.dir().join("state.json")).unwrap();
        worker.notice_take().await;
        let store = Store::open(store.dir()).unwrap();
        let again = handover::take(&store).unwrap();
        assert_eq!(again.count, take.count);
        assert_eq!(handover::wait(&store, &again, longest), LetGo::NoAnswer);
        worker.notice_take().await;
        assert_eq!(handover::wait(&store, &again, longest), LetGo::Released);
        std::fs::remove_dir_all(store.dir()).unwrap();
    }
}
