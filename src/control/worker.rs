//! The one task that owns the connection and runs requests in order.

use std::{
    collections::{HashMap, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use tokio::{
    sync::{Mutex, mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, sleep, sleep_until, timeout},
};

use super::{
    App, Ask, Avoid, Basis, Button, CalculatorSkip, Candidate, Change, Changes, Connect, Device,
    Direction, Expect, Fault, Field, Fingers, Front, Fronts, Gate, Gesture, Go, Halt, Input, Job,
    Key, KeyPress, KnownApps, Launch, LaunchTrace, Limits, Link, Listing, Look, MAX_FINGERS,
    MOST_SCREENS, MapDiffers, MapKept, MapStop, MapTrace, MapUnused, Method, Moves, NoUse, Outcome,
    PadGone, Permit, Pick, Power, Powering, Press, Reason, Report, ResultIssue, RowWhy,
    SCREENS_KEPT, Scene, Scroll, Scrolled, Shot, ShotId, SkipReason, StopKind, StopStage, Swipe,
    Tap, TapRead, TapsStop, Target, Ticket, Touch, Tracks, TreeReading, TreeUse, Turn, Type, Typed,
    UnsureWhy, VideoSkip, Wait,
    event::{Evidence, Hub, Kind as EventKind, State, Track},
    keys::{self, Layout, Stroke, Verdict},
    pace::Pace,
    screen::{Element, Mark, RawScreen, Screen, Selector},
    tree::{self, Holds, Orientation, RawTree, Read, Says, Told, Tree, Unread},
    watching::{Film, Wanted},
};
use crate::{elements::is_read_twice, phone::Point};

use checking::{Armed, Found, Planned};

const MAX_STEPS: u32 = 50;
const MAX_LONG_PRESS: Duration = Duration::from_secs(10);
const DOUBLE_TAP_GAP: Duration = Duration::from_millis(100);
/// The most to wait between the two for news about the app in front. Any later,
/// iOS may take the second tap for a new one. On a real iPhone a change showed at
/// most 212 ms after the touch, so a screen that is still the same then has not
/// reacted to the first.
const DOUBLE_TAP_LATEST: Duration = Duration::from_millis(250);
/// The most to wait for a still screen before the first.
const DOUBLE_TAP_CALM: Duration = Duration::from_secs(2);
/// How soon a request that is no longer wanted is given up.
const NOTICE: Duration = Duration::from_millis(20);
/// How old an answer may be that came while the phone got ready for a touch, or right
/// before the request to open an app.
const WHILE_OPENING: Duration = Duration::from_millis(1500);
/// How old the question from after the last tap may be for the next one to use it.
const STILL_GOOD: Duration = Duration::from_millis(500);
/// No change is from a tap sooner than this after the touch, as long as nobody
/// knows how fast the phone answers. On a real one it took at least 132 ms.
const SOONEST: Duration = Duration::from_millis(100);
/// From a tap until the phone says for certain that it opened another app. On a real one
/// that took up to 190 ms.
const APP_KNOWN: Duration = Duration::from_millis(500);
/// How often to look again while waiting for the screen or an app.
const POLL: Duration = Duration::from_millis(300);
/// Without a readable screen, the most to wait until it shows what an input did.
const BEFORE_CAPTURE: Duration = Duration::from_secs(1);
/// How long the screen has to stay still before that, because a button may light up
/// before what it opens appears. A first guess, to be measured on a phone.
const DRAWN: Duration = Duration::from_millis(300);
/// With apps to keep out of: how often to try for a picture of a still screen, how
/// long to wait for it to be still, and how long it has to stay so afterwards,
/// because news of a change comes later than the change.
const PICTURE_TRIES: u32 = 3;
const PICTURE_CALM: Duration = Duration::from_secs(1);
/// How long a picture waits for the first news after connecting. The phone has to list its
/// processes for that.
const FIRST_NEWS: Duration = Duration::from_secs(6);
const PICTURE_AFTER: Duration = Duration::from_millis(300);
/// The same for text: how often to read a screen that does not stay still.
const TEXT_READINGS: u32 = 3;
/// How often [`Worker::tap_read`] reads the screen at most, because it changed.
const TAP_READINGS: u32 = 3;
/// What a caller has read counts as the first of two readings before a swipe up or down for
/// this long. The second one is always new.
const READ_BEFORE: Duration = Duration::from_secs(10);
/// One scroll step, as positions down the screen. It ends with a pause, so the
/// list stops with the finger instead of gliding on.
const SWIPE: (f64, f64) = (0.70, 0.35);
/// How far lower or higher a swipe may begin when it may not begin just anywhere.
const SWIPE_SHIFTS: [f64; 4] = [0.0, 0.04, 0.08, 0.12];
const SWIPE_FRAMES: u32 = 24;
const SWIPE_FRAME: Duration = Duration::from_millis(16);
/// How far apart two fingers can be, as a part of the width.
const APART: std::ops::RangeInclusive<f64> = 0.1..=1.0;
/// The height of an iPhone with a notch divided by its width, for when the screen could
/// not be read.
const TALL: f64 = 2.16;
/// Without the Home Screen after this long, press Home once more.
const HOME_AGAIN: Duration = Duration::from_millis(1200);
/// Between two presses that each mean the Home Screen, or iOS takes them for one
/// double press and opens the app switcher.
const HOME_APART: Duration = Duration::from_millis(600);
/// Two short presses of the Home button open the app switcher.
const DOUBLE_PRESS_HOLD: Duration = Duration::from_millis(80);
const DOUBLE_PRESS_GAP: Duration = Duration::from_millis(120);
const SWIPE_REST: Duration = Duration::from_millis(150);

/// What happens to the element that [`Worker::tap_read`] finds.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    Press,
    /// The next batch step reads the field with the keyboard up.
    BeforeText,
    /// To this percentage.
    Slide(f64),
    /// It is not touched.
    Focus,
}

/// Only a freshly checked control can be tapped in the notification strip.
#[derive(Clone, Copy)]
enum TapPoint {
    Direct(Point),
    Checked(Point),
}

impl TapPoint {
    fn point(self) -> Point {
        match self {
            Self::Direct(point) | Self::Checked(point) => point,
        }
    }
}

/// How closely to look at the screen after an input.
#[derive(Clone, Copy, PartialEq)]
enum After {
    /// Not at all. The rest goes on in the background.
    Nothing,
    /// Only for the first change.
    Change,
    /// Only at the app in front. The next step of a batch looks for itself.
    Front,
    /// Check the foreground directly before reading the newly focused field.
    BeforeText,
    Once,
    /// Until it is still, but without a picture.
    Drawn,
    Settled,
}

impl After {
    /// Whoever asked looks at the screen next, or gets to see it.
    fn is_shown(self) -> bool {
        matches!(self, Self::Drawn | Self::Settled)
    }
}

/// Runs one call with a time limit and keeps track of the connection's health.
macro_rules! call {
    ($self:ident, $limit:expr, $method:ident($($arg:expr),*)) => {{
        let result = match $self.device.as_mut() {
            None => Err(Fault::Lost("not connected".into())),
            // Whatever the code above forgot, a check only asks.
            Some(_) if $self.reached.is_some() && stringify!($method) != "ask_front" => {
                Err(Fault::Failed("a check sends nothing".into()))
            }
            Some(device) => match timeout($limit, device.$method($($arg),*)).await {
                Ok(result) => result,
                Err(_) => Err(Fault::Slow),
            },
        };
        $self.note(&result);
        result
    }};
}

/// Like `call!`, but given up at once when nobody wants the request any more.
/// That says nothing about the connection.
macro_rules! ask {
    ($self:ident, $limit:expr, $method:ident($($arg:expr),*)) => {{
        let over = over($self.turn.clone(), $self.closing.clone());
        tokio::select! {
            biased;
            () = over => Err(Fault::Slow),
            result = async { call!($self, $limit, $method($($arg),*)) } => result,
        }
    }};
}

/// Whoever hands the phone over to its owner hears when it is at rest.
pub(super) type Rests = mpsc::UnboundedReceiver<oneshot::Sender<bool>>;

/// Stop being ready for input. False when that took too long. Whatever is still
/// open then is closed before the next input.
async fn rest<D: Device>(
    armed_at: &mut Option<Instant>,
    shows: &mut bool,
    device: &mut Option<D>,
    limit: Duration,
) -> bool {
    let was_armed = armed_at.take().is_some();
    let is_open = std::mem::take(shows) || was_armed;
    match device {
        // In a box, because many layers hold this and add its size to their stack.
        Some(device) if is_open || device.front_revision().is_some() => {
            timeout(limit, Box::pin(device.release())).await.is_ok()
        }
        _ => true,
    }
}

/// Ends when somebody begins or stops watching.
async fn heard_of(wanted: &mut Option<watch::Receiver<Wanted>>) {
    if let Some(wanted) = wanted
        && wanted.changed().await.is_ok()
    {
        return;
    }
    std::future::pending().await
}

/// Ends when control is closed or every handle is gone.
async fn closed(mut closing: watch::Receiver<bool>) {
    let _ = closing.wait_for(|closing| *closing).await;
}

/// Ends when the request is no longer wanted, and never without a request.
async fn over(turn: Option<Arc<Turn>>, closing: watch::Receiver<bool>) {
    let wanted = || !*closing.borrow() && turn.as_ref().is_none_or(|t| !t.is_over());
    while wanted() {
        sleep(NOTICE).await;
    }
}

// After the macros, because they are used there too.
mod again;
mod batch;
mod by_reading;
mod checking;
mod display;
mod given;
mod launch;
mod layout;
mod pads;
mod password;
mod practice;
mod quick;
mod reader;
mod rotation;
mod row;
mod seen;
mod slide;
mod snapshot;
mod told;
mod typing;

pub(super) use reader::Images;
use reader::Reader;
use told::Guard;

/// A question about the app in front that goes on while touches go out. When
/// nobody waits any more it still runs to its end, because cutting it off costs
/// the open service.
type Question = JoinHandle<Result<Front, Fault>>;

enum ForegroundCheck<'a> {
    Direct,
    /// Already running alongside the post-permission direction check.
    Permit(Question),
    Observation(Option<(&'a Front, Instant)>),
    BeforeSequence,
    Confirmation,
}

/// Whoever loads the page again is back by then.
const SHOWS_ON: Duration = Duration::from_secs(3);
/// How often to make sure that the stream for people who watch is still open, and how
/// long to wait after it could not be opened.
const SHOWN: Duration = Duration::from_secs(5);
const SHOW_RETRY: Duration = Duration::from_secs(10);
/// How long a list of apps may take in all before the end of a connection cancels it.
/// On a phone it took less than a second.
const LAST_LISTING: Duration = Duration::from_secs(2);

/// How long to leave the phone alone after a list of apps that was cut off. It doubles
/// up to the second. Until then a caller hears that there is no answer about apps.
const APPS_AGAIN: Duration = Duration::from_secs(30);
const APPS_AGAIN_MOST: Duration = Duration::from_secs(300);

/// When the new connection for a reading gives no more readings either, callers hear why
/// for so long, before there is another one.
const RENEWED: Duration = Duration::from_secs(60);

/// From there until the connection is closed.
const HEARS_CANCEL: Duration = Duration::from_millis(100);

/// The apps are being read. This goes on when nobody waits any more, because on one
/// phone nothing about apps was answered any more after a connection ended in the
/// middle of it.
struct ListingApps {
    for_places: bool,
    began: Instant,
    task: JoinHandle<Result<Vec<App>, Fault>>,
}

impl ListingApps {
    fn begin(listing: Listing, silent: Arc<AtomicBool>) -> Self {
        let task = tokio::spawn(async move {
            let apps = listing.await;
            note_apps(&silent, &apps);
            apps
        });
        let began = Instant::now();
        Self {
            began,
            task,
            for_places: false,
        }
    }

    /// Waits this long for its end, and then cancels it. Nothing of it runs after this.
    /// True when it was cancelled.
    async fn end(mut self, wait: Duration) -> bool {
        let is_late = timeout(wait, &mut self.task).await.is_err();
        if is_late {
            self.task.abort();
            let _ = (&mut self.task).await;
        }
        is_late
    }
}

impl Drop for ListingApps {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Any answer shows that the phone still talks about its apps, also a refusal.
fn note_apps<T>(silent: &AtomicBool, answer: &Result<T, Fault>) {
    if !matches!(answer, Err(Fault::Slow | Fault::Lost(_))) {
        silent.store(false, Ordering::Release);
    }
}
/// The answer once it has come, for everyone who needs it.
type Answered = watch::Receiver<Option<Result<Front, Fault>>>;

struct BatchWatch {
    changes: Changes,
    first: Instant,
    was_still: bool,
    /// Only this input can be compared, and only if it began on a still screen.
    last_clear: Option<usize>,
}

/// What the screen was doing when a finger went down.
struct Watched {
    changes: Option<Changes>,
    /// Sampled at the first contact, after permission and the final direction check.
    baseline: Option<seen::Baseline>,
    /// Even a spike too early to attribute can settle back to the original pixels.
    compare: Option<oneshot::Sender<(Instant, oneshot::Sender<bool>)>>,
    down: Instant,
    /// It was still, and no earlier tap can be the cause of a change from now on.
    is_clear: bool,
    /// Only a new onset can be attributed while the requested key is missing.
    waiting_for_key: bool,
}

impl Watched {
    /// Nobody can tell on a phone without a screen stream.
    fn may_have_changed(&self) -> bool {
        self.changes.is_some() && !self.is_unmoved()
    }

    /// The screen has been still, and somebody watched it, since the touch.
    fn is_unmoved(&self) -> bool {
        self.is_clear
            && self.changes.as_ref().is_some_and(|changes| {
                let scene = *changes.borrow();
                changes.has_changed().is_ok()
                    && scene.is_still
                    && scene.changed.is_none_or(|at| at < self.down)
            })
    }
}

/// A screen that a caller got.
struct Known {
    id: String,
    reader: String,
    told: Told,
    front: Option<Front>,
    /// Only what the caller got. `None` once nobody knows what an input did since, so
    /// it has to be read again before anything is chosen from it.
    shows: Option<Says>,
    /// Also what the caller did not get. Only a text is refused for it.
    holds: Holds,
    /// All of it, and when it was begun to be read. For a swipe up or down it can be the
    /// first of two readings.
    says: Says,
    began: Instant,
    is_quick: bool,
    /// Something was sent since. Nobody has to see that a list did not move.
    is_used: bool,
    /// Which element has the cursor.
    cursor: Option<usize>,
}

impl Known {
    fn expect(&self) -> Result<Expect, Reason> {
        match &self.front {
            Some(Front::App(app)) => Ok(Expect::App(app.clone())),
            Some(Front::Home) => Ok(Expect::Home),
            _ => Err(Reason::NoExpectedApp),
        }
    }
}

/// Foreground checks around one AX dump.
struct Observation {
    front: Option<Front>,
    ended: Instant,
    said: Option<told::Said>,
    /// The same reconciled app and layout covered the whole read.
    unchanged: bool,
}

/// A reading that a caller may get if `is_sure`.
struct Glance {
    tree: Tree,
    // A full result can also supply the next quick read. Construct this
    // independently, before identifier-dependent redaction loses information.
    quick: Option<Box<Tree>>,
    front: Option<Front>,
    is_sure: bool,
    ended: Option<Instant>,
}

/// One comparison for the very next screen request. No screen text is retained.
struct Sample {
    visible: u64,
    told: Told,
    at: Instant,
}

/// One result request can consume the row's display evidence.
struct SequenceEnd {
    display: Result<Option<Box<display::Display>>, Box<Unread>>,
    way: Option<Orientation>,
    expect: Expect,
    app_mark: u64,
    view: Option<snapshot::View>,
    pending: Option<batch::TapEvents>,
    /// From before the last tap of the row.
    since: Option<super::FrontRevision>,
    /// The reading begins while the screen may still move.
    early: Option<display::Early>,
}

/// A reading to tap on.
struct Shown {
    /// A reconciled listener covered this whole scan without a change.
    monitored: bool,
    tree: Tree,
    front: Front,
    began: Instant,
    arrived: Instant,
    /// Only of a screen that was still when it began.
    changes: Option<Changes>,
    /// The input stream had not yet established its first still scene.
    starting: Option<Changes>,
    said: Option<told::Said>,
}

/// A numbered tap must keep the evidence from before its first reading
/// through arming, permission callbacks and the actual finger down.
struct ChoiceWatch {
    events: batch::TapEvents,
    legacy: Option<(Fronts, Option<Instant>)>,
    video: Option<Changes>,
}

/// Preserve the listener and its history across permission and dispatch.
/// Never keep a watch borrow live while calling the owner's code.
struct BeforeDown {
    revision: Option<super::FrontRevision>,
    legacy: Option<(Fronts, Option<Instant>)>,
}

fn legacy_front(rx: Fronts) -> (Fronts, Option<Instant>) {
    let since = rx.borrow().as_ref().map(|h| h.since);
    (rx, since)
}

fn same_front((old, since): &(Fronts, Option<Instant>), now: &Fronts) -> bool {
    old.same_channel(now)
        && now.has_changed().is_ok()
        && now.borrow().as_ref().map(|h| h.since) == *since
}

/// What the screen did since a reading began.
enum Since {
    Same,
    /// It last began to change then.
    Changed(Instant),
    /// Nobody watched it all the time, or it was moving already.
    Unknown,
}

pub(super) struct Worker<C: Connect> {
    hub: Arc<Hub>,
    connect: C,
    device: Option<C::Device>,
    limits: Limits,
    link: watch::Sender<Link>,
    closing: watch::Receiver<bool>,
    /// Held while a request runs. Says whether the last finger and key that went
    /// down are known to be up again.
    released: Arc<Mutex<bool>>,
    /// What may still be down, because no release got through.
    held: Vec<Event>,
    /// When to try again to let go of it, and how often that failed.
    lift_at: Instant,
    lift_failures: u32,
    /// Only during a [`Batch`] that is checked and not run: whether a step got as far as
    /// sending something. Nothing is sent then.
    reached: Option<bool>,
    /// Requests that did something and whose callers may not know it yet.
    unread: Vec<Arc<Turn>>,
    waiting: VecDeque<Job>,
    /// Advances on a lost connection or when a silent one is replaced.
    pub(super) connection: Arc<AtomicU64>,

    failures: u32,
    retry_at: Instant,
    last_call: Instant,
    /// The device is ready for input, since this last request that needed it.
    armed_at: Option<Instant>,
    /// The video for people who watch. [`Control::watch`] hands it out.
    film: Option<Film>,
    /// The screen stream may be open for them, also while this is ready for input.
    shows: bool,
    /// When to make sure of that again.
    show_at: Instant,
    /// A keyboard of ours may be connected, and then the one on screen is hidden.
    has_keyboard: bool,
    /// The phone may be busy with the last keys until then.
    keys_until: Option<Instant>,
    /// The last release of Caps Lock on this keyboard, even across a field check.
    caps_up: Option<Instant>,
    /// Typing was stopped, and the phone may still be writing.
    letters_follow: bool,
    /// See [`Report::cursor_left`].
    cursor_left: bool,
    /// A key that changes the keyboard went down, and nobody has seen what it did.
    keyboard_left: bool,
    text_deleted: bool,
    /// The field of the last text, until the next input.
    written: Option<checking::Written>,
    /// The owner had the iPhone since the last request.
    handed_over: bool,
    /// When the connection stopped answering.
    quiet_since: Option<Instant>,
    /// When the last one was replaced because it gave no more readings.
    renewed: Option<Instant>,
    listing: Option<ListingApps>,
    /// See [`Control::are_apps_silent`].
    apps_silent: Arc<AtomicBool>,
    /// When the apps may be asked for again.
    apps_pace: Pace,
    known_apps: KnownApps,
    versions_at: Option<Instant>,
    versions_tried: Option<Instant>,
    practice: practice::Practice,

    reader: Box<Reader>,
    direct_answers: std::sync::Weak<super::FrontLog>,
    /// The names of the last screens that callers got, what was in front and what they
    /// said.
    screens: VecDeque<Known>,
    /// Event history for the first scan after launch. A launch answer is
    /// never evidence of what is in front when the scan starts.
    opened: Option<batch::TapEvents>,
    reading_view: Option<snapshot::View>,
    /// What the number looked like right before the last reading of a result with
    /// video, and when that reading ended. `None` inside if nothing can tell.
    number_before: Option<(Option<display::Early>, Instant)>,
    earliest_dump: Option<Instant>,
    // Only quick public reads and ordinary taps trust a reconciled listener.
    trust_events: bool,
    // A new AX root can contradict an otherwise quiet listener.
    app_label: Option<(u64, u64, u64)>,
    // Only for the current tree request, never for reuse or input.
    refused_cover: Option<(Front, tree::Overlay)>,
    result_issue: Option<ResultIssue>,
    button: Option<snapshot::Button>,
    // Recheck the same listener and layout through permission and finger down.
    prepared_view: Option<snapshot::View>,
    // Veto only, while a batch tap has no prepared view.
    pending_tap: Option<batch::TapEvents>,
    // Survives the row's preflight updates until the first actual down.
    verify_launch: bool,
    again: Option<again::Again>,
    repeat_why: Option<super::RepeatWhy>,
    // From a Calculator launch to the first finger down after it.
    cold: Option<Box<launch::Cold>>,
    /// What was measured of a launch that may go by a saved pad at once.
    warm: Option<LaunchTrace>,
    // A picture tap needs a new foreground reply after arming, before permission.
    verify_point: bool,
    // First contact from a learned row or a delivered All Clear result.
    keypad_contact: Option<layout::Contact>,
    // One AX check covers a run of points only until the listener reports a change.
    point_watch: Option<batch::TapEvents>,
    stage: StopStage,
    interruption: Option<(StopKind, StopStage)>,
    choice_watch: Option<ChoiceWatch>,
    /// A successful one-screen sequence may be followed by one result request.
    /// No tree or point is retained for it.
    sequence_end: Option<SequenceEnd>,
    /// What the iPhone had told right before the last finger down.
    at_last_down: Option<super::FrontRevision>,
    // A veto only. A field that silently replaced the last button at the
    // same point needs a new choice after the reader has seen that change.
    last_button: Option<(String, Front, tree::Place)>,
    /// What was known when a result went out, for the Clear after it.
    given: Vec<given::Given>,
    /// Comparisons of the keys in this request, for `--timing`.
    pad_looks: Vec<pads::PadLook>,
    /// Where the number is that a Clear of this request changes.
    number_area: Option<seen::Region>,
    pad_keys: pads::Centers,
    /// When the saved pad was not on the screen, and its checksum.
    missed_pad: Option<(Instant, String)>,
    /// The reader whose result the Clear of this request follows.
    clears_given: Option<given::Followed>,
    /// The app on the screen the caller read last.
    last_app: Option<String>,
    /// This device has no way to read the screen, so do not ask every time.
    unreadable: bool,
    /// Whether Caps Lock changes the keyboard of this iPhone. `None` until it was
    /// tried. The owner can change that, so it is only kept here.
    caps_switches: Option<bool>,
    /// This phone needs a check of its own before every tap of a batch.
    careful: bool,
    /// Set by an unknown outcome to the number of the last reading before it.
    look_after: Option<u64>,

    // About the request being run.
    turn: Option<Arc<Turn>>,
    deadline: Instant,
    /// Something may have reached the phone.
    touched: bool,
    /// How it was known that nothing covers the app.
    basis: Option<Basis>,
    /// The capture the caller named, if it is the newest.
    named: Option<rotation::Picture>,
    /// The first direction used for this request, including all steps of a batch.
    direction: Option<Orientation>,
    /// The checked direction to use for the next down.
    prepared_direction: Option<Orientation>,
    /// Apps that are left alone whatever a batch expects.
    keep_out: Vec<String>,
    // A later answer cannot make a protected submission safe to show.
    protected_seen: bool,
    submission_batch: bool,
    permit: Option<Permit>,
    avoid: Arc<OnceLock<Avoid>>,
    halt: Halt,
    /// From the moment the right app was in front until the last of an input is out.
    guard: Option<Guard>,
    /// Tells others how the tap of this moment is going.
    track: Option<Arc<Track>>,
    tracks: Tracks,

    /// What the last caller who asked was told is in front, and when it was asked.
    /// `None` once the owner or an input could have changed it.
    told: Option<(Front, Instant)>,
    /// When the last touch or button ended, or a launch began. `None` after keys, because the
    /// phone may still be writing them when the screen is still for a moment.
    input_at: Option<Instant>,
    /// The last good answer about the app in front, and when it was asked for.
    front: Option<(Front, Instant)>,
    /// The app last seen in front, and another one before it.
    last_seen: Option<String>,
    earlier: Option<String>,
    /// Where a [`Gate`] agreed to go back to.
    agreed: Option<String>,
    /// What counted as in front when the app switcher was opened. No service says
    /// when it closes, so this stays until something else is in front.
    switcher: Option<Front>,
    /// The request that opened it had apps to keep out of. That counts for as long
    /// as it is open, also for requests that name none.
    hides_switcher: bool,
    /// When the Home button was last let go.
    home_up: Option<Instant>,
    /// Set in the background when nobody knows if a tap arrived.
    doubt: Arc<AtomicBool>,
    /// The question after the last tap, with its time and listener.
    checking: Option<(Instant, Option<u64>, Answered)>,
    /// When a finger last went down for a tap.
    last_down: watch::Sender<Option<Instant>>,
    last_up: Option<Instant>,
    /// The last up in a fixed row still needs a reply before handing over.
    row_lift: Option<Event>,
    /// When something last went out that may bring another app to the front.
    last_input: Option<Instant>,
    /// The screen stream, and since when somebody has looked at it.
    seen_from: Option<(Changes, Instant)>,
    /// When the news about the app in front was first used.
    told_from: Option<(Fronts, Instant)>,
    /// The shortest time that the phone took for an answer.
    trip: Option<Duration>,
    /// Milliseconds that the last answer about the app in front took.
    answer_ms: Arc<AtomicU64>,
    /// Held while the phone answers a question about the app in front.
    asking: Arc<Mutex<()>>,
    /// When the last of these questions went out.
    question_sent: Arc<OnceLock<Instant>>,
    /// The right app, and when the question about it was asked that came after the last
    /// input. Only for a reading that begins right then.
    just_seen: Option<(Front, Instant)>,
    /// The last answer that is not from the news. [`Worker::read_tree`] takes it.
    answered: Option<told::Answer>,
    /// From the first tap of a batch, and whether the screen was still then.
    batch_watch: Option<BatchWatch>,
    /// The last reading for a tap had everything but the identifiers.
    lacks_ids: bool,
}

impl<C: Connect> Worker<C> {
    pub fn new(
        connect: C,
        limits: Limits,
        link: watch::Sender<Link>,
        closing: watch::Receiver<bool>,
        released: Arc<Mutex<bool>>,
        hub: Arc<Hub>,
    ) -> Self {
        let now = Instant::now();
        let film = connect.film();
        Self {
            hub,
            film,
            shows: false,
            show_at: now,
            connect,
            device: None,
            limits,
            link,
            closing,
            released,
            held: Vec::new(),
            lift_at: now,
            lift_failures: 0,
            reached: None,
            unread: Vec::new(),
            waiting: VecDeque::new(),
            connection: Arc::default(),
            failures: 0,
            retry_at: now,
            last_call: now,
            armed_at: None,
            has_keyboard: false,
            keys_until: None,
            caps_up: None,
            letters_follow: false,
            cursor_left: false,
            keyboard_left: false,
            written: None,
            text_deleted: false,
            handed_over: false,
            quiet_since: None,
            renewed: None,
            listing: None,
            apps_silent: Arc::default(),
            apps_pace: Pace::new(APPS_AGAIN, APPS_AGAIN_MOST),
            known_apps: Arc::default(),
            versions_at: None,
            versions_tried: None,
            practice: practice::Practice::default(),
            reader: Box::default(),
            unreadable: false,
            caps_switches: None,
            careful: false,
            direct_answers: Default::default(),
            screens: VecDeque::new(),
            opened: None,
            reading_view: None,
            number_before: None,
            earliest_dump: None,
            prepared_view: None,
            pending_tap: None,
            verify_launch: false,
            again: None,
            repeat_why: None,
            cold: None,
            warm: None,
            verify_point: false,
            keypad_contact: None,
            point_watch: None,
            stage: StopStage::Request,
            interruption: None,
            choice_watch: None,
            sequence_end: None,
            at_last_down: None,
            trust_events: false,
            app_label: None,
            refused_cover: None,
            result_issue: None,
            button: None,
            last_button: None,
            given: vec![],
            pad_looks: vec![],
            number_area: None,
            pad_keys: vec![],
            missed_pad: None,
            clears_given: None,
            last_app: None,
            look_after: None,
            turn: None,
            deadline: now,
            touched: false,
            basis: None,
            named: None,
            direction: None,
            prepared_direction: None,
            keep_out: Vec::new(),
            protected_seen: false,
            submission_batch: false,
            permit: None,
            avoid: Arc::default(),
            halt: Halt::default(),
            guard: None,
            track: None,
            tracks: Tracks::default(),
            told: None,
            input_at: None,
            front: None,
            last_seen: None,
            earlier: None,
            agreed: None,
            switcher: None,
            hides_switcher: false,
            home_up: None,
            doubt: Arc::default(),
            checking: None,
            last_down: watch::Sender::new(None),
            last_up: None,
            row_lift: None,
            last_input: None,
            seen_from: None,
            told_from: None,
            trip: None,
            answer_ms: Arc::default(),
            asking: Arc::default(),
            question_sent: Arc::default(),
            just_seen: None,
            answered: None,
            batch_watch: None,
            lacks_ids: false,
        }
    }

    pub fn apps_silent(&self) -> Arc<AtomicBool> {
        self.apps_silent.clone()
    }

    pub fn known_apps(&self) -> KnownApps {
        self.known_apps.clone()
    }

    pub async fn run(mut self, mut jobs: mpsc::Receiver<Job>, mut rests: Rests) {
        // Every layer that is not in a box adds its future to the stack of all others.
        Box::pin(self.serve(&mut jobs, &mut rests)).await;
        // Callers are only told that this has ended once the stream is closed.
        self.release().await;
        if let Some(listing) = self.listing.take()
            && let left = LAST_LISTING.saturating_sub(listing.began.elapsed())
            && listing.end(left).await
        {
            // The phone hears of it in the background, which has to come before the end
            // of the connection.
            sleep(HEARS_CANCEL).await;
        }
        if let Some(mut device) = self.device.take() {
            let _ = timeout(self.limits.call, device.finish()).await;
        }
        self.link.send_replace(Link::Down {
            error: "control was closed".into(),
            failures: 0,
            retry_in: Duration::MAX,
        });
    }

    async fn serve(&mut self, jobs: &mut mpsc::Receiver<Job>, rests: &mut Rests) {
        let mut wanted = self.film.as_ref().map(Film::wanted);
        let mut observed = None;
        loop {
            if *self.closing.borrow() {
                return;
            }
            // Before anything that waits, which may have been asked for later.
            while let Ok(tx) = rests.try_recv() {
                self.handed_over = true;
                self.reader.stop();
                let _ = tx.send(self.release().await);
            }
            if self.needs_another() {
                self.renewed = Some(Instant::now());
                if !Box::pin(self.connect_again(jobs, rests)).await {
                    return;
                }
                continue;
            }
            if self.device.is_some()
                && let Some(job) = self.waiting.pop_front()
            {
                if job.ask.is_input() && job.connection != self.connection.load(Ordering::Acquire) {
                    if !job.turn.is_over() {
                        job.turn.change(Turn::DISCONNECTED);
                    }
                    continue;
                }
                if job.turn.start() {
                    self.device.iter_mut().for_each(|d| d.works(true));
                    Box::pin(self.work(job)).await;
                    self.device.iter_mut().for_each(|d| d.works(false));
                }
                continue;
            }
            let wake = self.wake_at();
            if !self.shows && self.armed_at.is_none() {
                observed = None;
            }
            let refresh = self.reader_wake();
            tokio::select! {
                biased;
                () = closed(self.closing.clone()) => return,
                Some(tx) = rests.recv() => {
                    self.handed_over = true;
                    self.reader.stop();
                    let _ = tx.send(self.release().await);
                }
                job = jobs.recv() => {
                    let Some(job) = job else { return };
                    admit(&mut self.waiting, self.limits.queue_length, job);
                }
                // Somebody begins or stops watching, which may be due earlier.
                () = heard_of(&mut wanted) => {}
                at = Box::pin(self.observe_turn(observed)) => observed = Some(at),
                due = refresh => {
                    if due {
                        Box::pin(self.refresh_screen(jobs, rests)).await;
                    }
                }
                () = sleep_until(wake) => {
                    if !Box::pin(self.maintain(jobs, rests)).await {
                        return;
                    }
                }
            }
        }
    }

    // --- Connection ---

    /// The next request reads the screen, and only a new connection still can. Never while
    /// something is held down, and not again when the last one did not help for long.
    fn needs_another(&self) -> bool {
        let job = self.waiting.front();
        job.is_some_and(|job| job.ask.may_begin_anew() && !job.turn.has_left())
            && self.device.as_ref().is_some_and(Device::is_reading_stuck)
            && self.held.is_empty()
            && self.renewed.is_none_or(|at| at.elapsed() >= RENEWED)
    }

    // Releasing the stream also replaces the app listener. Do not break
    // its history midway through an accepted picture's decision interval.
    fn idle_at(&self) -> Option<Instant> {
        let idle = self.armed_at? + self.limits.idle;
        let picture = self.reader.state.image.as_ref().map(|image| image.named());
        Some(match picture {
            Some(p) if p.watch.is_some() && p.watch == self.picture_watch() => {
                idle.max(p.asked + self.limits.seen)
            }
            _ => idle,
        })
    }

    fn wake_at(&self) -> Instant {
        if self.device.is_none() {
            return self.retry_at;
        }
        let mut ping = self.last_call + self.limits.ping;
        if !self.held.is_empty() {
            ping = ping.min(self.lift_at);
        }
        if let Some(idle) = self.idle_at() {
            ping = ping.min(idle);
        }
        if let Some(due) = self.show_due() {
            ping = ping.min(due);
        }
        match self.quiet_since {
            Some(since) => ping.min(self.retry_at.max(since + self.limits.quiet)),
            None => ping,
        }
    }

    /// Let go of what an earlier connection or a deaf phone left down. iOS takes
    /// it only while the screen stream runs, like any input.
    async fn lift_held(&mut self) -> bool {
        while let Some(&event) = self.held.last() {
            let input = match event {
                Event::Touch(_) => Input::Touch,
                Event::Key(_) | Event::KeysUp => Input::Keys,
                Event::Button(_) => Input::Buttons,
            };
            self.armed_at = Some(Instant::now());
            let mut result = call!(self, self.limits.open, arm(input));
            if result.is_ok() {
                // What was held down may do something only now.
                self.outdate_screens();
                result = self.lift(event).await;
                if result.is_ok() {
                    result = self.check_release().await;
                }
            }
            if result.is_err() {
                let pause = self.pause_after(self.lift_failures);
                self.lift_failures = self.lift_failures.saturating_add(1);
                self.lift_at = Instant::now() + pause;
                return false;
            }
            self.held.pop();
        }
        self.lift_failures = 0;
        true
    }

    async fn lift(&mut self, event: Event) -> Result<(), Fault> {
        match event {
            Event::Touch(t) => call!(self, self.limits.event, touch(t)),
            Event::Key(k) => call!(self, self.limits.event, key(k, false)),
            Event::KeysUp => call!(self, self.limits.event, keys(&[])),
            Event::Button(b) => call!(self, self.limits.event, button(b, false)),
        }
    }

    async fn check_release(&mut self) -> Result<(), Fault> {
        // An up report has no reply of its own. Keep checking even on Stop.
        let limit = self.limits.event.min(Duration::from_secs(1));
        call!(self, limit, confirm_release())
    }

    fn pause_after(&self, failures: u32) -> Duration {
        let first = self.limits.retry_first;
        first
            .saturating_mul(2_u32.saturating_pow(failures))
            .min(self.limits.retry_max)
    }

    /// False when every handle is gone or control is closing.
    async fn maintain(&mut self, jobs: &mut mpsc::Receiver<Job>, rests: &mut Rests) -> bool {
        let now = Instant::now();
        if self.device.is_some() && !self.held.is_empty() && now >= self.lift_at {
            let released = self.released.clone();
            let mut released = released.lock().await;
            *released = self.lift_held().await;
            // Nobody asked for an input, and the owner may be using the phone.
            self.release().await;
            return true;
        }
        if self.idle_at().is_some_and(|idle| now >= idle)
            || self.show_due().is_some_and(|due| now >= due)
        {
            if self.film.as_ref().is_some_and(Film::is_wanted) {
                Box::pin(self.show()).await;
            } else if self.release().await
                && self.reader.is_following()
                && !self.handed_over
                && let Some(device) = &mut self.device
            {
                device.resume_screen_events();
            }
            return true;
        }
        let given_up = self
            .quiet_since
            .is_some_and(|since| now >= since + self.limits.quiet);
        if self.device.is_some() && !(given_up && now >= self.retry_at) {
            // Any answer will do; a failure is noted by the call itself.
            let _ = call!(self, self.limits.call, confirm_front());
            return true;
        }
        self.connect_again(jobs, rests).await
    }

    /// An old connection stays until the new one works. The answer is that of
    /// [`Self::maintain`].
    async fn connect_again(&mut self, jobs: &mut mpsc::Receiver<Job>, rests: &mut Rests) -> bool {
        if self.device.is_none() && self.failures == 0 {
            self.link.send_replace(Link::Connecting);
        }
        if let Some(listing) = self.listing.take() {
            // The old connection has been silent for long or is gone. It is not read
            // from while there is another one.
            if listing.end(Duration::ZERO).await {
                self.apps_pace.gave_up();
            }
        }
        if let Some(device) = &mut self.device {
            // Two connections must not both show the screen and listen, least of all on
            // a phone that is slow.
            (self.armed_at, self.guard) = (None, None);
            let _ = timeout(self.limits.call, device.clear()).await;
            self.unplugged();
        }
        let link = self.link.clone();
        let replacing = self.device.is_some();
        let say = move |message: &str| {
            if !replacing {
                link.send_replace(Link::Preparing(message.into()));
            }
        };
        let result = {
            let mut connecting = Box::pin(self.connect.connect(&say));
            loop {
                tokio::select! {
                    result = &mut connecting => break result,
                    () = closed(self.closing.clone()) => return false,
                    Some(tx) = rests.recv() => {
                        self.handed_over = true;
                        // Nothing is connected any more, and so no keyboard either.
                        (self.has_keyboard, self.reader.state.image) = (false, None);
                        let limit = self.limits.call;
                        let _ = tx.send(rest(&mut self.armed_at, &mut self.shows, &mut self.device, limit).await);
                    }
                    // This can take minutes, so keep the queue moving.
                    job = jobs.recv() => {
                        let Some(job) = job else { return false };
                        admit(&mut self.waiting, self.limits.queue_length, job);
                    }
                }
            }
        };
        match result {
            Ok(device) => {
                // Keep waiting inputs if the original connection recovered. A deliberate
                // renewal for a stuck screen reading alone is not a loss either.
                if replacing && self.quiet_since.is_some() {
                    self.connection.fetch_add(1, Ordering::AcqRel);
                }
                self.device = Some(device);
                self.versions_at = None;
                self.versions_tried = None;
                self.apps_silent.store(false, Ordering::Release);
                self.unreadable = false;
                self.caps_switches = None;
                self.careful = false;
                (self.armed_at, self.shows) = (None, false);
                self.unplugged();
                self.failures = 0;
                self.last_call = Instant::now();
                self.quiet_since = None;
                self.lift_failures = 0;
                self.lift_at = self.last_call;
                // What was on screen before may be long gone.
                self.forget_screen();
                self.trip = None;
                self.link.send_replace(Link::Up);
            }
            Err(fault) => self.back_off(&fault),
        }
        true
    }

    fn forget_screen(&mut self) {
        self.reader.forget();
        self.opened = None;
        self.reading_view = None;
        self.earliest_dump = None;
        self.app_label = None;
        self.sequence_end = None;
        self.button = None;
        self.prepared_view = None;
        self.last_button = None;
        self.forget_pictures();
        self.practice = practice::Practice::default();
        self.last_app = None;
        self.front = None;
        self.checking = None;
        self.told = None;
        self.just_seen = None;
        self.answered = None;
        self.written = None;
    }

    /// False when it took too long, so that something may still be open.
    async fn release(&mut self) -> bool {
        self.guard = None;
        if self.reached.is_some() {
            return true;
        }
        self.after_letters().await;
        self.unplugged();
        let limit = self.limits.call;
        rest(&mut self.armed_at, &mut self.shows, &mut self.device, limit).await
    }

    /// Letters come out apart when the keyboard goes away while the phone is still
    /// writing them.
    async fn after_letters(&mut self) {
        if self.has_keyboard
            && let Some(until) = self.keys_until.take()
        {
            tokio::select! {
                () = sleep(until.saturating_duration_since(Instant::now())) => {}
                () = closed(self.closing.clone()) => {}
            }
        }
    }

    /// When the stream has to be opened, looked after or closed for people who watch.
    /// While this is ready for input, that comes first.
    fn show_due(&self) -> Option<Instant> {
        let film = self.film.as_ref()?;
        if self.device.is_none() || self.armed_at.is_some() || self.quiet_since.is_some() {
            return None;
        }
        if film.is_wanted() {
            return Some(self.show_at);
        }
        let left = film.wanted().borrow().left;
        self.shows
            .then(|| left.map_or(self.show_at, |left| left + SHOWS_ON))
    }

    /// Not ready for input any more, or not yet, but somebody watches.
    async fn show(&mut self) {
        let Some(film) = self.film.clone() else {
            return;
        };
        self.guard = None;
        self.after_letters().await;
        self.unplugged();
        (self.armed_at, self.shows) = (None, true);
        let limit = self.limits.open;
        let mut wanted = film.wanted();
        let result = tokio::select! {
            biased;
            // The owner does not wait for it, and whoever is told to rest closes it.
            _ = wanted.wait_for(|wanted| wanted.is_paused) => return,
            result = Box::pin(async { call!(self, limit, show()) }) => result,
        };
        let pause = match result {
            Ok(()) => SHOWN,
            Err(_) => SHOW_RETRY,
        };
        self.show_at = Instant::now() + pause;
    }

    /// The keyboard on the screen hides while ours is connected. The phone stays ready for
    /// a touch and for pictures, as after a tap. [`Self::release`] ends all of it.
    async fn show_keyboard(&mut self) {
        if !self.has_keyboard || self.reached.is_some() {
            return;
        }
        self.guard = None;
        self.after_letters().await;
        self.unplugged();
        let is_gone = match &mut self.device {
            Some(device) if self.held.is_empty() => {
                let gone = timeout(self.limits.call, device.unplug_keys()).await;
                gone.unwrap_or(false)
            }
            _ => false,
        };
        if !is_gone {
            self.release().await;
        }
    }

    /// After a text or a key. What did not go through leaves nothing open.
    async fn after_text(&mut self, result: &Result<Report, Reason>, is_shown: bool) {
        let is_done = matches!(result, Ok(report) if report.outcome == Outcome::Sent
            && !matches!(report.reason, Some(Reason::NoScreen(_))));
        if !is_done {
            self.release().await;
        } else if is_shown {
            // The on-screen keyboard is hidden until then, and whoever looks next would
            // see everything in another place.
            self.show_keyboard().await;
        }
    }

    /// The keyboard on screen comes back and moves things, so older pictures no
    /// longer show where they are.
    fn unplugged(&mut self) {
        self.caps_up = None;
        if std::mem::take(&mut self.has_keyboard) {
            self.reader.state.image = None;
        }
    }

    fn back_off(&mut self, fault: &Fault) {
        let pause = self.pause_after(self.failures);
        self.failures = self.failures.saturating_add(1);
        self.retry_at = Instant::now() + pause;
        if self.device.is_none() {
            self.link.send_replace(Link::Down {
                error: fault.to_string(),
                failures: self.failures,
                retry_in: pause,
            });
        }
    }

    fn note<T>(&mut self, result: &Result<T, Fault>) {
        self.last_call = Instant::now();
        match result {
            Ok(_) => {
                if self.quiet_since.take().is_some() {
                    self.failures = 0;
                    self.link.send_replace(Link::Up);
                }
            }
            Err(fault @ Fault::Lost(_)) => {
                if self.device.is_some() {
                    self.connection.fetch_add(1, Ordering::AcqRel);
                    if self.quiet_since.is_none() {
                        self.tell_lost("the connection to the iPhone was lost");
                    }
                }
                self.reader.forget();
                self.device = None;
                (self.armed_at, self.shows) = (None, false);
                self.unplugged();
                self.quiet_since = None;
                self.failures = 0;
                self.back_off(fault);
            }
            Err(Fault::Slow) => {
                if self.quiet_since.is_none() {
                    self.quiet_since = Some(self.last_call);
                    self.retry_at = self.last_call;
                    self.link.send_replace(Link::Quiet);
                    self.tell_lost("the iPhone stopped answering");
                }
            }
            Err(Fault::Failed(_) | Fault::ForegroundChanged | Fault::Unsupported) => {}
        }
    }

    fn interrupted(&mut self, kind: StopKind) -> Reason {
        self.interruption.get_or_insert((kind, self.stage));
        Reason::Interrupted
    }

    fn note_stop(&self, reason: &Reason) {
        let Some(device) = &self.device else { return };
        let kind = match reason {
            Reason::Halted => StopKind::Halt,
            Reason::StoppedBecause(_) => StopKind::Stop,
            Reason::Interrupted if *self.closing.borrow() => StopKind::Closing,
            Reason::Interrupted if self.unwanted().is_some() => StopKind::Stop,
            Reason::Interrupted => StopKind::Interrupted,
            _ => return,
        };
        let (kind, stage) = self.interruption.unwrap_or((kind, self.stage));
        device.stopped(kind, stage);
    }

    fn skip(&self, skip: CalculatorSkip) {
        if let Some(device) = &self.device {
            device.calculator_skip(skip);
        }
    }

    fn tell_lost(&self, why: &str) {
        self.hub.tell(EventKind::Lost, Some(why.into()));
    }

    // --- Requests ---

    async fn work(&mut self, job: Job) {
        let released = self.released.clone();
        let mut released = released.lock().await;
        let input = job.ask.is_input();
        self.reader.managed = job.refresh.is_some();
        let mut read_screen = false;
        let private = matches!(
            job.ask,
            Ask::Password(..) | Ask::PasswordField(..) | Ask::CheckPasswordField(..)
        );
        self.turn = Some(job.turn);
        self.deadline = Instant::now() + self.limits.action;
        self.stage = StopStage::Request;
        self.interruption = None;
        self.named = None;
        self.direction = None;
        if let Some(device) = &mut self.device {
            device.protect_apps(job.ask.protected_apps(&job.keep_out));
        }
        self.keep_out = job.keep_out;
        self.protected_seen = false;
        self.submission_batch = false;
        self.permit = job.permit;
        self.reached = None;
        self.agreed = None;
        self.halt = Halt::default();
        self.track = None;
        self.tracks = Tracks::default();
        self.batch_watch = None;
        self.start_input();
        if std::mem::take(&mut self.handed_over) {
            self.forget_screen();
        }
        // A caller who never got the answer does not know what happened.
        let nobody_knows = self.unread.iter().any(|turn| turn.has_left());
        self.unread.retain(|t| !t.is_read() && !t.has_left());
        if self.doubt.swap(false, Ordering::AcqRel) || nobody_knows {
            self.distrust();
        }
        if job.ask.is_input() {
            self.practice.begin(job.learning);
            self.reader.state.layouts.begin(
                job.learning,
                job.layouts,
                job.ask.protected_apps(&self.keep_out),
                match &job.ask {
                    Ask::Batch(batch, _, true, _) => Some(batch),
                    _ => None,
                },
            );
        }
        let was_unsure = self.look_after.is_some();
        if job.ask.is_input() && !matches!(job.ask, Ask::Key(..)) {
            self.written = None;
        }
        if job.ask.is_input() && !self.held.is_empty() && self.unwanted().is_none() {
            // Refused later if this does not work.
            self.lift_held().await;
        }
        let sample = self.reader.sample.take();
        let sequence_end = self.sequence_end.take();
        // A quick scan may already have failed inside the preceding batch.
        // Only its matching result request can consume that evidence.
        if sequence_end.is_none()
            || !matches!(&job.ask, Ask::Tree(how, TreeUse::Screen, _) if how.is_result)
        {
            self.result_issue = None;
        }
        self.prepared_view = None;
        self.pending_tap = None;
        self.verify_launch = false;
        self.again = None;
        self.clears_given = None;
        self.pad_looks.clear();
        self.number_area = None;
        self.number_before = None;
        self.pad_keys.clear();
        self.missed_pad = None;
        self.repeat_why = None;
        self.cold = None;
        self.warm = None;
        self.verify_point = false;
        self.choice_watch = None;
        self.trust_events = false;
        if !matches!(job.ask, Ask::Front(..) | Ask::TapRead(..)) {
            self.button = None;
            self.last_button = None;
        }
        if !matches!(
            job.ask,
            Ask::Tree(_, TreeUse::Screen | TreeUse::Inspect, _)
                | Ask::Capture(..)
                | Ask::Front(..)
                | Ask::TapRead(..)
                | Ask::TapRow(..)
                | Ask::Batch(..)
        ) {
            self.reader.state.ax = None;
        }
        match job.ask {
            Ask::Front(sequence, tx) => {
                self.stage = if self.reader.checking_picture() {
                    StopStage::FrontAfter
                } else {
                    StopStage::FrontBefore
                };
                self.told = None;
                let front = if self.news().is_some_and(|h| h.front == Front::Locked) {
                    self.button = None;
                    self.reader.state.ax = None;
                    Ok(Front::Locked)
                } else if !self.reader.checking_picture()
                    && !self.reader.verify_front
                    && let Some(view) = self.monitored_screen()
                {
                    Ok(view.front)
                } else {
                    let until = Instant::now() + self.limits.settle;
                    let check = if sequence {
                        ForegroundCheck::BeforeSequence
                    } else {
                        ForegroundCheck::Observation(None)
                    };
                    let answer = Box::pin(self.foreground(check, until)).await;
                    self.told = answer.as_ref().ok().cloned();
                    let front = answer.map(|(front, _)| front);
                    if let Ok(front) = &front {
                        self.note_front(front);
                    }
                    Box::pin(self.retain_result(front.as_ref().ok())).await;
                    front
                };
                if let Some(scope) = &job.refresh {
                    let allowed = match (&front, (scope.rules)()) {
                        (Ok(Front::Home), Some(_)) => true,
                        (Ok(Front::App(id)), Some(ids)) => {
                            !ids.iter().any(|blocked| blocked.eq_ignore_ascii_case(id))
                        }
                        _ => false,
                    };
                    if !allowed {
                        if matches!(front, Ok(Front::Locked | Front::App(_))) {
                            self.block_screen();
                        } else {
                            self.discard_screen();
                        }
                    }
                }
                let front = front
                    .map_err(|e| self.why(e))
                    .inspect_err(|e| self.note_stop(e));
                let _ = tx.send(front);
            }
            Ask::FrontAndPower(tx) => {
                let power = self.device.as_mut().map(Device::ask_power);
                let front = match self.recent_observation() {
                    Some(front) => Ok(front),
                    None => ask!(self, self.limits.call, ask_front())
                        .map_err(|e| self.why(Reason::Phone(e))),
                };
                let nothing = || -> Powering { Box::pin(async { Power::default() }) };
                let _ = tx.send(front.map(|front| (front, power.unwrap_or_else(nothing))));
            }
            Ask::Apps(tx) => {
                let apps = self.apps().await.map_err(|e| self.why(e));
                let _ = tx.send(apps);
            }
            Ask::Resolve(app, tx) => {
                let app = self.resolve(app).await.map_err(|e| self.why(e));
                let _ = tx.send(app);
            }
            Ask::HomeNames(tx) => {
                let _ = tx.send(self.device.as_mut().map(Device::home_names));
            }
            Ask::Look(ticket, wait, tx) => {
                let look = self.look(ticket, wait).await.map_err(|e| self.why(e));
                let _ = tx.send(look);
            }
            Ask::Tree(how, purpose, tx) => {
                self.refused_cover = None;
                let read = how.clone();
                let inspect = matches!(purpose, TreeUse::Inspect);
                self.trust_events =
                    !matches!(purpose, TreeUse::Check(_)) && snapshot::eligible(&how);
                // The first process answer can arrive while the listener
                // connects. Start it before asking, not after that answer.
                if self.trust_events
                    && !self.handed_over
                    && let Some(device) = &mut self.device
                {
                    device.resume_screen_events();
                }
                let began = Instant::now();
                let reading = match (purpose, sequence_end) {
                    (TreeUse::Check(check), _) => self.read_shown(how, None, Some(check)).await,
                    (TreeUse::Inspect, _) if !how.is_result => self.read_view(how, true).await,
                    (TreeUse::Screen, _)
                        if self.reader.managed && how.quick && !how.is_part && !how.is_result =>
                    {
                        // Bound the whole text-only request, including repeat scans.
                        // The AX service still runs its stop exchange on cancellation.
                        let budget = self.limits.read.min(Duration::from_secs(5));
                        timeout(budget, Box::pin(self.read(how, sample)))
                            .await
                            .unwrap_or(Err(Unread::NoData(budget)))
                    }
                    (TreeUse::Screen, Some(end)) if how.is_result && !how.quick && !how.is_part => {
                        let stream = self.device.as_mut().and_then(Device::changes);
                        let row = again::RowEnd::of(&end, stream);
                        let result = self.read_sequence_result(how.clone(), end).await;
                        if result.is_err() {
                            self.reader.state.layouts.invalidate(PadGone::Result);
                        }
                        let result = match result {
                            Err(why) if self.may_read_result_again(&row, &why) => {
                                Box::pin(self.read_result_again(how, &row, why)).await
                            }
                            result => result,
                        };
                        result.inspect(|_| self.tell_map())
                    }
                    _ => self.read(how, sample).await,
                };
                if inspect && let Some(snapshot) = &mut self.reader.state.ax {
                    snapshot.refreshed = true;
                }
                if let Ok((tree, front)) = &reading {
                    self.note_given(tree, front.as_ref(), &read);
                }
                let tree = reading.map_err(|unread| match unread {
                    Unread::Refused(reason) => Unread::Refused(self.why(reason)),
                    unread => unread,
                });
                let tree = tree.map(|(tree, front)| {
                    if !read.is_part
                        && tree.has_ended()
                        && tree.has_all_elements()
                        && front.is_some()
                    {
                        self.look_after = None;
                    }
                    // An isolated result cannot authorize input on a screen.
                    if !read.is_result || tree.has_all_elements() {
                        self.keep(&tree, front, &read, began);
                    }
                    tree
                });
                read_screen = tree.as_ref().is_ok_and(Tree::has_ended);
                let cover = self
                    .refused_cover
                    .take()
                    .filter(|_| matches!(tree, Err(Unread::Refused(Reason::ScreenMoved))));
                self.tell_pad();
                let _ = tx.send((tree, cover, self.result_issue.take()));
            }
            Ask::Capture(front, compare, tx) => {
                if let Some((_, stage)) = compare {
                    self.stage = stage;
                }
                let image = match (self.may_show(), front) {
                    (Err(reason), _) => Err(reason),
                    (Ok(()), Some(front)) => self.picture_of(&front).await,
                    (Ok(()), None) => {
                        let wait = self.limits.capture;
                        let unseen = self.look_after;
                        let result = timeout(
                            wait,
                            Box::pin(self.capture_request(wait, compare.map(|(watch, _)| watch))),
                        )
                        .await
                        .unwrap_or(Err(Reason::Phone(Fault::Slow)));
                        if result.is_err() {
                            self.unsee(unseen);
                        }
                        result
                    }
                };
                let image = image
                    .map_err(|e| self.why(e))
                    .inspect_err(|e| self.note_stop(e));
                read_screen = image.is_ok();
                let _ = tx.send(image);
            }
            Ask::Open(app, image_start, tx) => {
                let result = Box::pin(self.open(app, None, image_start)).await;
                self.finish(result, tx).await;
            }
            Ask::Tap(tap, decision, track, tx) => {
                self.name(tap.seen);
                self.track = Some(track);
                let after = after_tap(tap.wait);
                let result = Box::pin(self.tap(tap, after, None, decision)).await;
                self.finish(result, tx).await;
            }
            Ask::TapRead(tap, pick, track, tx) => {
                self.track = Some(track);
                self.trust_events = tap.press == Press::Once
                    && matches!(tap.wait, Wait::Sent | Wait::Seen)
                    && tap.seen.is_none()
                    && snapshot::eligible(&tap.how);
                let reader = tap.how.reader.clone();
                let result = self.tap_read(tap, pick, Act::Press).await;
                if let Err(why) = &result {
                    self.spend_given(&reader, why);
                }
                if !matches!(&result, Ok(r) if r.outcome == Outcome::Sent
                    && r.reason.is_none() && r.front_changed != Some(true) && !self.protected_seen)
                {
                    if let Some(contact) = &self.keypad_contact {
                        if contact.timed_out
                            && !self.touched
                            && matches!(result, Err(Reason::Interrupted))
                        {
                            self.reader.state.layouts.timeout(false);
                        } else {
                            // A key that did not go out says nothing about the
                            // pad. The next launch still compares every pixel.
                            self.reader.state.layouts.forget(PadGone::Clear);
                        }
                    }
                    self.button = None;
                    self.reader.state.ax = None;
                }
                self.finish(result, tx).await;
            }
            Ask::FocusRead(tap, pick, tx) => {
                let result = self.tap_read(tap, pick, Act::Focus).await;
                self.finish(result, tx).await;
            }
            Ask::SlideRead(slide, pick, direction, tx) => {
                // An identical name and frame can belong to the opposite landscape.
                self.direction = direction.get().copied();
                let result = self.slide_read(slide, pick).await;
                if let Some(way) = self.direction {
                    let _ = direction.set(way);
                }
                self.finish(result, tx).await;
            }
            Ask::TapRow(row, pick, tracks, tx) => {
                self.tracks = tracks;
                self.trust_events = snapshot::eligible(&row.how)
                    && matches!(&row.expect, Some(Expect::App(app)) if app == crate::elements::CALCULATOR);
                Box::pin(self.tap_row(row, pick, tx)).await;
                self.reader.state.ax = None;
            }
            Ask::SwipeRead(swipe, may_start, tx) => {
                let result = self.swipe_read(swipe, may_start).await;
                self.finish(result, tx).await;
            }
            Ask::TypeRead(typed, tx) => {
                let result = Box::pin(self.type_read(typed)).await;
                let result = self.explain(result).await;
                self.after_text(&result, true).await;
                self.finish(result, tx).await;
            }
            Ask::Scroll(scroll, tx) => {
                self.name(scroll.seen);
                let result = self.scroll(scroll, After::Settled).await;
                self.finish(result, tx).await;
            }
            Ask::Swipe(swipe, tx) => {
                self.name(swipe.seen);
                let result = self.drag(swipe, After::Settled).await;
                self.finish(result, tx).await;
            }
            Ask::Gesture(gesture, tx) => {
                self.name(gesture.seen);
                let result = self.move_fingers(gesture, After::Settled).await;
                self.finish(result, tx).await;
            }
            Ask::Go(go, keep_out, tx) => {
                self.keep_out = keep_out;
                let result = self.go(go).await;
                self.finish(result, tx).await;
            }
            Ask::Key(press, wait, tx) => {
                self.name(press.seen);
                let result = Box::pin(self.press_key(press, after_keys(wait))).await;
                self.finish(result, tx).await;
            }
            Ask::Type(text, wait, tx) => {
                let submit = text.submit || text.method == Method::Multiline;
                self.name(text.seen);
                let result = Box::pin(self.type_text(text, after_keys(wait), None, None)).await;
                let result = self.explain(result).await;
                self.after_text(&result, after_keys(wait).is_shown()).await;
                self.finish(self.submission_result(submit, result), tx)
                    .await;
            }
            Ask::PasswordField(expect, tx) => {
                let found = self.find_password_field(&expect).await;
                let _ = tx.send(found.map(drop).map_err(|e| self.why(e)));
            }
            Ask::CheckPasswordField(expect, tx) => {
                self.reached = Some(false);
                let found = match self.has_keyboard {
                    true => self.is_settled().map(|()| Some(super::Unsure::Keyboard)),
                    false => self.find_password_field(&expect).await.map(|_| None),
                };
                self.reached = None;
                let _ = tx.send(found.map_err(|e| self.why(e)));
            }
            Ask::Password(expect, secret, submit, tx) => {
                let result = Box::pin(self.type_password(&expect, secret, submit)).await;
                let result = self.explain(result).await;
                self.release().await;
                self.finish(result, tx).await;
            }
            Ask::Batch(batch, tracks, sequence, tx) => {
                self.tracks = tracks;
                Box::pin(self.batch(batch, sequence, tx)).await;
                self.button = None;
                self.reader.state.ax = None;
            }
            Ask::CheckBatch(batch, looks, tx) => {
                self.reached = Some(false);
                let report = Box::pin(self.check_batch(batch, looks)).await;
                self.reached = None;
                let _ = tx.send(report);
            }
        }
        self.reader.state.layouts.cut_learned();
        // This is the only point where a burst can schedule a refresh.
        // A batch calls start_input repeatedly, but leaves work only once.
        if self.protected_seen {
            self.block_screen();
        }
        if private {
            self.reader.stop();
        } else if read_screen || input && self.touched {
            self.follow_screen(job.refresh, input);
        }
        let turn = self.turn.take();
        if self.touched || was_unsure && self.look_after.is_none() {
            self.unread.extend(turn);
        }
        self.track = None;
        self.tracks = Tracks::default();
        *released = self.held.is_empty();
        if self.armed_at.is_some() {
            self.armed_at = Some(Instant::now());
        }
    }

    /// Forget what the input before this one did.
    fn start_input(&mut self) {
        self.keypad_contact = None;
        self.point_watch = None;
        self.prepared_direction = None;
        self.touched = false;
        self.prepared_view = None;
        self.trust_events = false;
        self.just_seen = None;
        self.basis = None;
        self.guard = None;
    }

    /// From here on, nobody can say that nothing went out, and a capture from
    /// before does not show what the input did. The one that this request named
    /// stays good until its end.
    fn begin_input(&mut self) {
        self.mark_input();
        self.invalidate_input(Instant::now());
    }

    // Only local stores here. No lock or callback between the clock and touch.
    fn mark_input(&mut self) {
        self.touched = true;
        self.may_send();
        if let Some(batch) = &self.tracks.batch {
            batch.mark_begun();
        }
    }

    fn invalidate_input(&mut self, at: Instant) {
        // The launch is an input too, and only what comes after it ends this.
        if self.cold.as_ref().is_some_and(|cold| cold.has_begun()) {
            self.tell_launch();
            self.cold = None;
        }
        self.reader.state.ax = None;
        self.keypad_contact = None;
        self.again = None;
        self.given.clear();
        self.clears_given = None;
        if let Some(button) = &mut self.button {
            // From here on, a repeat needs coverage across our own input.
            button.selected_at = None;
        }
        self.opened = None;
        self.last_button = None;
        self.told = None;
        self.just_seen = None;
        self.answered = None;
        self.checking = None;
        self.input_at = Some(at);
        self.reader.state.image = None;
        for known in &mut self.screens {
            known.is_used = true;
        }
        self.last_input = Some(at);
    }

    /// If this module ends from here on, nobody can say that nothing went out.
    fn may_send(&self) {
        if let Some(turn) = &self.turn {
            turn.begun.store(true, Ordering::Release);
        }
    }

    /// Only the newest capture can still show what is on screen.
    fn name(&mut self, seen: Option<ShotId>) {
        self.named = self
            .reader
            .state
            .image
            .as_ref()
            .filter(|image| Some(image.picture.id) == seen)
            .map(|image| image.named());
    }

    async fn finish(&mut self, result: Result<Report, Reason>, tx: oneshot::Sender<Report>) {
        let result = self.explain(result).await;
        self.tell_pad();
        let _ = tx.send(self.conclude(result));
    }

    /// An input stops at the first news about another app, which may only be on the
    /// way to the front. Now that nothing goes out any more, ask what is there.
    async fn explain(&mut self, result: Result<Report, Reason>) -> Result<Report, Reason> {
        let guard = self.guard.take();
        let guard = guard.filter(|g| g.tripped.load(Ordering::Acquire));
        if let (Err(Reason::WrongApp { .. } | Reason::KeptOut(_)), Some(guard)) = (&result, guard)
            && let Ok(front) = ask!(self, self.limits.call, ask_front())
        {
            // When the right app is back, it was still away for a moment.
            self.judge(front, &guard.expect)?;
        }
        result
    }

    /// An error before anything went out is safe to retry. After that, nobody
    /// knows, and the next input has to wait until someone has looked.
    fn conclude(&mut self, result: Result<Report, Reason>) -> Report {
        let mut report = result.unwrap_or_else(|reason| {
            let reason = self.why(reason);
            let outcome = if self.touched {
                Outcome::Unknown
            } else {
                Outcome::NotSent
            };
            Report::new(outcome, Some(reason))
        });
        if let Some(reason) = &report.reason {
            self.note_stop(reason);
        }
        if report.outcome != Outcome::NotSent {
            report.basis = self.basis;
        }
        report.letters_follow = std::mem::take(&mut self.letters_follow);
        report.keyboard_left = std::mem::take(&mut self.keyboard_left);
        report.cursor_left = std::mem::take(&mut self.cursor_left);
        report.text_deleted = std::mem::take(&mut self.text_deleted);
        if report.outcome == Outcome::Unknown {
            self.distrust();
        } else if report.outcome != Outcome::Sent || report.reason.is_some() || self.protected_seen
        {
            self.practice.reset_samples();
        }
        // The tap track may publish immediately, before the gate sees the step.
        self.protect_record(&mut report);
        if let Some(track) = &self.track {
            report.input = Some(track.input);
            track.ended(&report);
        }
        report
    }

    fn distrust(&mut self) {
        self.practice = practice::Practice::default();
        self.look_after = Some(self.reader.readings);
        self.reader.state.image = None;
        self.outdate_screens();
    }

    fn outdate_screens(&mut self) {
        for known in &mut self.screens {
            known.shows = None;
        }
    }

    /// The caller left, or someone stopped the request.
    fn unwanted(&self) -> Option<Reason> {
        let turn = self.turn.as_ref()?;
        if turn.has_left() {
            Some(Reason::CallerLeft)
        } else if turn.is_over() || *self.closing.borrow() {
            Some(turn.why_stopped())
        } else {
            None
        }
    }

    /// A call that was given up looks like a slow phone, so say what it was.
    fn why(&self, reason: Reason) -> Reason {
        self.unwanted().unwrap_or(reason)
    }

    /// Stop between two steps when nobody wants more or time ran out.
    fn still_wanted(&self) -> Result<(), Reason> {
        if let Some(reason) = self.unwanted() {
            Err(reason)
        } else if Instant::now() >= self.deadline {
            Err(Reason::OutOfTime)
        } else if self.launch_is_late() {
            Err(Reason::TooSlow)
        } else {
            self.still_there()
        }
    }

    /// Whether the phone has told that something else came to the front.
    fn still_there(&self) -> Result<(), Reason> {
        let Some((guard, front)) = self.guard.as_ref().and_then(|g| Some((g, g.other()?))) else {
            return Ok(());
        };
        if !guard.tripped.swap(true, Ordering::AcqRel) {
            let track = self.track.as_ref().or(self.tracks.batch.as_ref());
            // What it was is only for whoever sent the input.
            self.hub
                .tell_about(EventKind::AppChanged, track.map(|t| t.input));
        }
        self.judge(front, &guard.expect)
    }

    /// Wait, but not any longer once there is news about the app in front.
    async fn nap(&mut self, time: Duration) {
        let news = async {
            let changed = match &mut self.guard {
                Some(guard) => guard.fronts.changed().await.is_ok(),
                None => false,
            };
            if !changed {
                std::future::pending::<()>().await;
            }
        };
        let _ = timeout(time, news).await;
    }

    /// Whether to go on, asked only while nothing is held down.
    fn go_on(&self) -> Result<(), Reason> {
        if self.halt.is_set() {
            return Err(Reason::Halted);
        }
        self.still_wanted()
    }

    /// The last question before something goes down. Lifting never comes here.
    fn permitted(&mut self) -> Result<(), Reason> {
        self.has_permit()?;
        self.goes_out()
    }

    fn has_permit(&self) -> Result<(), Reason> {
        let permit = self.permit.as_ref();
        permit.map_or(Ok(()), |ask| ask().map_err(Reason::Refused))
    }

    /// Right before something is sent. This is where a check ends.
    fn goes_out(&mut self) -> Result<(), Reason> {
        match &mut self.reached {
            None => Ok(()),
            Some(reached) => {
                *reached = true;
                Err(Reason::Halted)
            }
        }
    }

    // --- Reading ---

    fn result_moved(&mut self, issue: ResultIssue) -> Unread {
        self.result_issue = Some(issue);
        Unread::Refused(Reason::ScreenMoved)
    }

    fn check_sequence_end(&mut self, end: &mut SequenceEnd, scanning: bool) -> Result<(), Unread> {
        self.check_news()?;
        if let Some(view) = &mut end.view {
            let now = self
                .monitored()
                .ok_or_else(|| self.result_moved(ResultIssue::Monitor))?;
            // The points are spent. A layout change before the fresh scan
            // no longer moves a target. Pin the layout for the scan itself.
            if !scanning {
                view.layout = now.layout;
            }
            if now != *view {
                let issue = if now.source == view.source
                    && now.app_changes == view.app_changes
                    && now.front == view.front
                {
                    ResultIssue::LayoutOnly
                } else {
                    ResultIssue::Monitor
                };
                return Err(self.result_moved(issue));
            }
        } else {
            // A process list can still be pending when the last key lifts.
            // A round trip in its log vetoes the result even if both
            // foreground checks and the final AX root agree.
            let revision = self.device.as_ref().and_then(Device::front_revision);
            let events = end
                .pending
                .as_mut()
                .ok_or_else(|| self.result_moved(ResultIssue::Monitor))?;
            if scanning {
                events.update_point(revision.as_ref()).map_err(|kind| {
                    self.result_moved(if kind == StopKind::PointLayout {
                        ResultIssue::LayoutOnly
                    } else {
                        ResultIssue::Monitor
                    })
                })?;
            } else {
                events
                    .before_result(revision.as_ref())
                    .map_err(|_| self.result_moved(ResultIssue::Monitor))?;
            }
            if revision.is_some_and(|r| {
                r.unclear
                    || r.provisional
                    || r.last
                        .as_deref()
                        .is_some_and(|f| !is_expected(f, &end.expect))
            }) {
                return Err(self.result_moved(ResultIssue::Monitor));
            }
            if !scanning {
                end.view = self
                    .monitored()
                    .filter(|view| is_expected(&view.front, &end.expect));
            }
        }
        Ok(())
    }

    /// Let the last key finish drawing before starting the identifier scan.
    /// Use the live app for the opening check and one independent process
    /// list at the end. Never retry the input or the scan.
    async fn read_sequence_result(
        &mut self,
        how: Read,
        mut end: SequenceEnd,
    ) -> Result<(Tree, Option<Front>), Unread> {
        self.keep_out = how.keep_out.clone();
        self.trust_events = true;
        self.may_show().map_err(Unread::Refused)?;
        self.reader.defer_refresh();
        self.check_sequence_end(&mut end, false)?;
        if let Some(up) = self.last_up
            && self.scene().is_some()
        {
            // Feedback may already be visible at lift, before the usual
            // earliest response time. Do not wait for a second change.
            self.hold(PICTURE_AFTER.saturating_sub(up.elapsed()))
                .await
                .map_err(Unread::Refused)?;
            if end.view.is_none() && self.scene().is_some_and(|scene| !scene.is_still) {
                self.until_drawn(up + BEFORE_CAPTURE)
                    .await
                    .map_err(Unread::Refused)?;
            }
        }
        self.check_sequence_end(&mut end, false)?;
        // The lift hold can expire just before the final decode. Pin this
        // result generation throughout the wait, never across a new layout.
        if end.view.is_some()
            && matches!(&end.expect, Expect::App(id) if id == crate::elements::CALCULATOR)
            && self.scene().is_some()
        {
            Box::pin(self.settle_display(&mut end)).await?;
        }
        if let Some(display) = std::mem::replace(&mut end.display, Ok(None)).map_err(|e| *e)?
            && let Some(result) = Box::pin(self.read_display(&how, &mut end, *display)).await?
        {
            return Ok(result);
        }
        let began = Instant::now();
        let frame = self.result_frame().or_else(|| self.calculator_frame());
        // A key may still fade during this reading, but then only the pictures
        // tell whether anything else moved too.
        let is_moving = matches!(&end.expect, Expect::App(id) if id == crate::elements::CALCULATOR)
            && self.scene().is_some_and(|scene| !scene.is_still)
            && !matches!(
                self.device.as_ref().map(Device::tap_frame),
                None | Some(super::TapFrame::Unsupported)
            );
        let mut read = self.read_watched(&how, end.view.as_ref()).await?;
        if !read.tree.has_ended() {
            return Err(Unread::CleanupUnconfirmed);
        }
        let held = match end.early.take() {
            Some(early) => {
                let ended = read.ended.unwrap_or_else(Instant::now);
                self.number_held(&early, ended).await?
            }
            None if is_moving && read.is_sure => self.last_number_held().await? != Some(false),
            None => true,
        };
        self.check_sequence_end(&mut end, true)?;
        if read
            .front
            .as_ref()
            .is_none_or(|f| !is_expected(f, &end.expect))
        {
            return Err(self.result_moved(ResultIssue::Monitor));
        }
        if read.tree.app_mark() != end.app_mark
            || end.way.is_none()
            || read.tree.screen.orientation != end.way
        {
            return Err(self.result_moved(ResultIssue::Layout));
        }
        if read.is_sure && !held {
            let watched = self.device.as_mut().and_then(Device::changes);
            let watched = watched.map(|changes| (*changes.borrow(), changes.clone()));
            self.tell_unsure(began, watched.as_ref(), Some(UnsureWhy::Number));
        }
        if !read.is_sure || !held {
            return Err(Unread::Refused(Reason::KeptChanging));
        }
        // A replacement can disqualify the whole result from public
        // caching. Check before projection so the next quick tap cannot
        // silently select Clear on a different pad.
        if self.reader.state.layouts.check_pad(&read.tree) {
            self.remember_result(&how, &mut read, began, frame);
        } else {
            self.reader.state.layouts.changed_result = true;
        }
        Ok((read.tree, read.front))
    }

    /// Like [`Self::read_tree`]. What an input did may still change on its way, so this
    /// watches as long as [`Self::picture_of_result`], and also reads again only once.
    async fn read(
        &mut self,
        how: Read,
        sample: Option<Sample>,
    ) -> Result<(Tree, Option<Front>), Unread> {
        if !how.is_result {
            if !how.quick
                && !how.is_part
                && how.gone.is_empty()
                && self.reader.managed
                && self.monitored().is_some()
            {
                // A full screen (including run --read) still closes with
                // an independent list. Its opening view can come from the
                // listener, just as for the result of a fixed row.
                self.reader.state.ax = None;
                self.trust_events = true;
                let began = Instant::now();
                let frame = self.calculator_frame();
                let mut first = self.read_watched(&how, None).await?;
                if first.is_sure {
                    self.remember_result(&how, &mut first, began, frame);
                    return Ok((first.tree, first.front));
                }
                return self.read_shown(how, Some(first), None).await;
            }
            if how.quick
                && !how.is_part
                && !how.keep_out.is_empty()
                && how.gone.is_empty()
                && self.look_after.is_none()
                && self.unwatched()
            {
                // A freshly read screen can match the last one already given to
                // this reader. Never substitute the old tree or its foreground.
                self.reader.state.ax = None;
                let began = Instant::now();
                let first = self.read_watched(&how, None).await?;
                let same = sample.is_some_and(|old| {
                    old.told.is_set()
                        && old.at.elapsed() <= READ_BEFORE
                        && first.tree.public_sample(&how) == Some(old.visible)
                });
                let (mut tree, front) = if same && self.unwatched() {
                    (first.tree, first.front)
                } else {
                    self.read_shown(how.clone(), Some(first), None).await?
                };
                if self.unwatched()
                    && let Some(visible) = tree.public_sample(&how)
                {
                    self.reader.sample = Some(Sample {
                        visible,
                        told: tree.told.clone(),
                        at: Instant::now(),
                    });
                } else {
                    // The first AX request can have started the listener.
                    let view = self.reading_view.take();
                    self.reader.state.ax = self.remember_view(&how, &mut tree, view, began);
                }
                return Ok((tree, front));
            }
            return self.read_view(how, false).await;
        }
        self.reader.state.ax = None;
        let begun = Instant::now();
        // Only a successful reading with a confirmed end can be superseded
        // by a change on video. A foreground veto may obscure a failed stop.
        let first = self.read_watched(&how, None).await?;
        if !first.tree.has_ended() {
            return self.read_shown(how, Some(first), None).await;
        }
        let latest = self.input_at.map(|at| at + BEFORE_CAPTURE);
        let left = latest.map(|at| at.saturating_duration_since(Instant::now()));
        let _ = self.hold(left.unwrap_or_default()).await;
        let changed = self.scene().and_then(|scene| scene.changed);
        if changed < Some(begun) {
            return self.read_shown(how, Some(first), None).await;
        }
        let drawn = self.until_drawn(Instant::now() + BEFORE_CAPTURE).await;
        drawn.map_err(Unread::Refused)?;
        self.read_shown(how, None, None).await
    }

    fn unwatched(&mut self) -> bool {
        self.device.as_mut().is_some_and(|device| {
            device.changes().is_none()
                && device.fronts().is_none()
                && device.front_revision().is_none()
        })
    }

    /// With apps to keep out of, use a still video or an uninterrupted
    /// listener for quick reads. Otherwise give what consecutive readings
    /// have in common.
    /// `first` is the first reading, if there was one.
    async fn read_shown(
        &mut self,
        how: Read,
        mut first: Option<Glance>,
        check: Option<super::CheckPair>,
    ) -> Result<(Tree, Option<Front>), Unread> {
        let mut earlier: Option<Glance> = None;
        let mut shared = None;
        for index in 0..TEXT_READINGS {
            let now = match first.take() {
                Some(first) => first,
                None => self.read_watched(&how, None).await?,
            };
            if let (Some(check), Some(prev)) = (&check, &earlier)
                && (prev.front != now.front || !check(&prev.tree, &now.tree))
            {
                return Err(Unread::Refused(Reason::KeptChanging));
            }
            if now.is_sure {
                return Ok((now.tree, now.front));
            }
            if let Some(earlier) = earlier
                .as_ref()
                .filter(|earlier| earlier.front == now.front)
            {
                let mut tree = now.tree.clone();
                let has_all = tree.keep_shared(&earlier.tree);
                // Of two different screens there may be only a few buttons left.
                let is_enough = 2 * tree.elements.len() >= now.tree.elements.len();
                shared = is_enough.then(|| (tree, now.front.clone()));
                if has_all && let Some(shared) = shared {
                    return Ok(shared);
                }
            } else {
                shared = None;
            }
            if check.is_some() && earlier.is_some() {
                return Err(Unread::Refused(Reason::KeptChanging));
            }
            if index + 1 < TEXT_READINGS && !now.tree.has_ended() {
                // Never use an unconfirmed reading to start a comparison.
                return Err(Unread::CleanupUnconfirmed);
            }
            // Between adjacent scans the direct answer just received is also
            // the next scan's opening check. Do not bridge a wait or a listener
            // transition. Each scan still ends with a new direct question.
            if index + 1 < TEXT_READINGS
                && check.is_none()
                && !how.is_result
                && !how.is_part
                && !how.keep_out.is_empty()
                && self.unwatched()
                && self.last_call.elapsed() <= told::IN_HAND
                && let Some((front, asked)) = &self.front
                && Some(front) == now.front.as_ref()
                && now.ended.is_some_and(|ended| *asked >= ended)
            {
                self.just_seen = Some((front.clone(), *asked));
            }
            earlier = Some(now);
        }
        shared.ok_or(Unread::Refused(Reason::KeptChanging))
    }

    /// Use video when available. This starts none, because that shows on the phone.
    async fn read_watched(
        &mut self,
        how: &Read,
        sequence: Option<&snapshot::View>,
    ) -> Result<Glance, Unread> {
        let is_open = how.keep_out.is_empty();
        let began = Instant::now();
        let changes = self.device.as_mut().and_then(Device::changes);
        let watched = changes.map(|changes| (*changes.borrow(), changes.clone()));
        // A single sequence result has no second scan to reconcile a
        // moving, incomplete tree, even when every app may be shown.
        let watch_result = how.is_result && self.trust_events && watched.is_some();
        self.number_before = None;
        let picture = (self.device.as_ref().filter(|_| watch_result)).map(Device::tap_frame);
        let (raw, observation) = self
            .read_raw(
                how.clone(),
                None,
                None,
                !how.is_result && sequence.is_none(),
            )
            .await?;
        let project = !how.quick
            && !how.is_part
            && how.gone.is_empty()
            && observation.unchanged
            && raw.has_ids
            && raw.has_ended
            && matches!(&observation.front, Some(Front::App(app)) if app == crate::elements::CALCULATOR);
        let (tree, quick) = if project {
            calculator_trees(raw, observation.front.as_ref())
        } else {
            (Tree::new(raw, how.quick, observation.front.as_ref()), None)
        };
        self.refuse_app_list(&tree)?;
        let ended = observation.ended;
        let mut is_sure = match &watched {
            _ if is_open && !watch_result => true,
            None => {
                observation.unchanged
                    && tree.is_known_screen()
                    && self.look_after.is_none()
                    && self.device.as_mut().and_then(Device::changes).is_none()
                    && !self.is_flickering()
            }
            Some((scene, changes))
                if !scene.is_still
                    && !(*scene == Scene::default()
                        && self.trust_events
                        && snapshot::eligible(how)) =>
            {
                // Overlapping highlights can start before the last lift.
                // Only a sequence checks the root and a fresh closing list
                // against the same monitor that covered the row.
                sequence.is_some()
                    && self.reading_view.as_ref() == sequence
                    && scene.changed.is_some()
                    && changes.has_changed().is_ok()
                    && tree.is_known_screen()
                    && self.look_after.is_none()
            }
            Some((scene, changes)) => {
                // News of a change comes later than the change.
                let left = PICTURE_AFTER.saturating_sub(ended.elapsed());
                let before = self.trust_events.then(|| self.monitored_screen()).flatten();
                self.hold(left).await.map_err(Unread::Refused)?;
                self.check_news()?;
                if let Some(old) = before
                    && self.monitored_screen().is_none_or(|now| {
                        (now.source, now.app_changes) != (old.source, old.app_changes)
                    })
                {
                    return Err(Unread::Refused(Reason::ScreenMoved));
                }
                if scene.is_still {
                    changes.has_changed().is_ok() && *changes.borrow() == *scene
                } else {
                    // The stream can start while the first quick screen is
                    // being read. Only its first settle, before the dump,
                    // can qualify. Never excuse movement during the scan.
                    observation.unchanged
                        && tree.is_known_screen()
                        && self.look_after.is_none()
                        && self.reading_view.is_some()
                        && self.monitored_screen() == self.reading_view
                        && self.watched_still().is_some_and(|(now, live)| {
                            live.same_channel(changes)
                                && now.changed.is_none()
                                && now
                                    .settled
                                    .is_some_and(|at| at >= began && Some(at) <= self.earliest_dump)
                        })
                }
            }
        };
        // The detector can miss a change as small as that of the number.
        let before = picture.and_then(|picture| display::Early::of(picture, &tree, &observation));
        let is_drawn_anew = is_sure && (before.as_ref()).is_some_and(|b| self.is_drawn_anew(b));
        is_sure &= !is_drawn_anew;
        self.number_before = watch_result.then_some((before, ended));
        if !is_sure && watch_result {
            let why = is_drawn_anew.then_some(UnsureWhy::Number);
            self.tell_unsure(began, watched.as_ref(), why);
        }
        Ok(Glance {
            tree,
            quick,
            front: observation.front,
            is_sure,
            ended: Some(ended),
        })
    }

    /// Pair the public tree with the foreground checks for this dump.
    async fn read_tree(
        &mut self,
        how: Read,
        opening: Option<(&mut batch::TapEvents, &Expect)>,
    ) -> Result<(Tree, Observation), Unread> {
        let quick = how.quick;
        let (raw, observation) = self.read_raw(how, None, opening, false).await?;
        let tree = Tree::new(raw, quick, observation.front.as_ref());
        self.refuse_app_list(&tree)?;
        Ok((tree, observation))
    }

    /// Opened by a finger, where nobody told us. It shows other apps.
    fn refuse_app_list(&self, tree: &Tree) -> Result<(), Unread> {
        match !self.keep_out.is_empty() && tree.is_app_list() {
            true => Err(Unread::Refused(Reason::AppSwitcher)),
            false => Ok(()),
        }
    }

    /// Stop on a known veto even while the rest of a transition is unresolved.
    fn check_news(&mut self) -> Result<(), Unread> {
        if self.trust_events
            && let Some(heard) = self.news()
        {
            if heard.front == Front::Locked {
                return Err(Unread::Locked);
            }
            self.allowed(&heard.front).map_err(Unread::Refused)?;
        }
        Ok(())
    }

    /// `known` can supply the opening foreground for an explicit check.
    async fn read_raw(
        &mut self,
        how: Read,
        known: Option<(Front, Instant)>,
        opening: Option<(&mut batch::TapEvents, &Expect)>,
        observation: bool,
    ) -> Result<(RawTree, Observation), Unread> {
        let is_open = how.keep_out.is_empty();
        self.keep_out = how.keep_out;
        // Consume the launch even if an exclusion refuses this scan.
        let launching = opening.is_some();
        let after_launch = self.opened.take().is_some() || launching;
        self.may_show().map_err(Unread::Refused)?;
        // Whatever came since that question shows after the reading.
        let just_seen = self.just_seen.take();
        let just_seen = just_seen.filter(|(_, asked)| asked.elapsed() <= WHILE_OPENING);
        let live = if self.trust_events {
            self.check_news()?;
            self.monitored_screen()
        } else {
            None
        };
        self.reading_view = None;
        let current = live
            .as_ref()
            .filter(|v| !after_launch || v.front != Front::Home)
            .map(|v| (v.front.clone(), Instant::now()));
        // A launch answer can predate the entire interval spent arming.
        // A direct veto outranks the monitor, even on an explicit retry.
        // A new, explicit foreground arrival can start this one scan.
        // It cannot close the scan, supply a trusted root or authorize input.
        let arrival = opening.as_ref().and_then(|(events, expect)| {
            let heard = self.news()?;
            let rev = self.device.as_ref()?.front_revision()?;
            (how.quick
                && is_expected(&heard.front, expect)
                && (events.saw_arrival(&rev, expect) || self.launch_named(events, expect)))
            .then_some((heard.front, heard.since))
        });
        let arrival = arrival.or_else(|| {
            let (_, expect) = opening.as_ref()?;
            self.answered_launch()
                .filter(|(front, _)| is_expected(front, expect))
        });
        let verified_arrival = arrival.is_some() && !self.screen_blocked();
        let direct =
            if self.screen_blocked() || (after_launch && current.is_none() && arrival.is_none()) {
                let began = Instant::now();
                // A standalone open can leave its first direct process
                // check until this row, after arming and before any AX.
                let check = if after_launch && !launching && self.prepared_view.is_none() {
                    ForegroundCheck::BeforeSequence
                } else {
                    ForegroundCheck::Observation(None)
                };
                let front = Box::pin(self.scan_front(check))
                    .await
                    .map_err(Unread::Refused)?;
                Some((front, began))
            } else {
                None
            };
        let confirmed_launch = launching && (verified_arrival || direct.is_some());
        let (mut before, mut began) = match direct.or(current).or(arrival).or(known).or(just_seen) {
            Some(seen) => seen,
            None => {
                let began = Instant::now();
                let before = self.front_or_unclear().await.map_err(Unread::Refused)?;
                (before, began)
            }
        };
        // An ordinary text observation may open from front_now rather
        // than Ask::Front. Never retry the closing sample or a selected input.
        if observation
            && self.reader.managed
            && !after_launch
            && self.tracks.batch.is_none()
            && before.retry_observation()
        {
            let until = began
                + self
                    .limits
                    .settle
                    .min(Duration::from_secs(5))
                    .saturating_sub(POLL);
            if Instant::now() + POLL < until {
                self.discard_view();
                self.hold(POLL).await.map_err(Unread::Refused)?;
                if let Ok(retry) = tokio::time::timeout_at(
                    until,
                    Box::pin(self.foreground(ForegroundCheck::Observation(None), until)),
                )
                .await
                {
                    (before, began) = retry.map_err(Unread::Refused)?;
                }
            }
        }
        if before == Front::Locked {
            self.block_screen();
            return Err(Unread::Locked);
        }
        self.may_read(&before, is_open).map_err(Unread::Refused)?;
        // Neither a matching closing answer nor a restored app can erase
        // an interruption during the opening question or the dump. Keep
        // the row's layout counter from immediately before AX. Layout
        // notifications during a slow opening question predate the points.
        let check_launch = |worker: &mut Self, events: &mut batch::TapEvents, expect: &Expect| {
            let revision = worker.device.as_ref().and_then(Device::front_revision);
            if let Err(reason) = worker
                .judge(before.clone(), expect)
                .and_then(|()| events.opening(revision.as_ref(), expect))
            {
                // Say where it went instead, if the iPhone told.
                let now = worker.news().filter(|_| worker.cold.is_some());
                let went = now.map(|heard| worker.judge_launch(heard.front, expect));
                worker.block_screen();
                let reason = went.and_then(Result::err).unwrap_or(reason);
                return Err(Unread::Refused(reason));
            }
            Ok(())
        };
        let (mut scan, launch) = if let Some((events, expect)) = opening {
            check_launch(self, events, expect)?;
            (Some((events.clone(), expect)), Some(events))
        } else {
            (None, None)
        };
        let monitor = self
            .monitored_screen()
            .filter(|v| !launching || v.front == before);
        let submitted = Instant::now();
        let starting = (self.trust_events && monitor.is_none())
            .then(|| self.device.as_ref()?.front_revision())
            .flatten();
        // A launch can already have published Calculator while its
        // process list or motion flag is still settling. Pin that exact
        // publication before submitting AX. It cannot authorize input.
        let pending_pad = confirmed_launch
            && (self.tracks.read_result || self.cold.is_some())
            && self.reader.managed
            && how.quick
            && matches!(&before, Front::App(id) if id == crate::elements::CALCULATOR)
            && starting.as_ref().is_some_and(|start| {
                start.tracks_app
                    && !start.unclear
                    && !start.provisional
                    && start.last.as_deref() == Some(&before)
                    && start.arrival() == Some(&before)
            })
            && self.news().is_some_and(|heard| heard.front == before);
        let reading = self.start_reading(how.quick).map_err(Unread::Refused)?;
        let result = if self.cold.is_some()
            && let Some((events, expect)) = &mut scan
        {
            Box::pin(self.read_while_asking(reading, events, expect)).await?
        } else {
            tokio::select! {
                biased;
                () = over(self.turn.clone(), self.closing.clone()) => {
                    return Err(Unread::Refused(Reason::Interrupted));
                }
                result = timeout(self.limits.read, reading) => result,
            }
        };
        let result = result.unwrap_or(Err(Unread::NoData(self.limits.read)));
        let ended = Instant::now();
        self.last_call = ended;
        let raw = result?;
        // A switcher opened by hand can change a trusted AX root. Refuse
        // before the generic root mismatch and before the public tree is cut.
        if !is_open && raw.is_app_list() {
            // The next request may omit keep_out, just as after recents.
            self.switcher = Some(before);
            self.hides_switcher = true;
            self.block_screen();
            return Err(if raw.has_ended {
                Unread::Refused(Reason::AppSwitcher)
            } else {
                Unread::CleanupUnconfirmed
            });
        }
        if raw.has_ended
            && let Some((events, expect)) = &mut scan
        {
            check_launch(self, events, expect)?;
        }
        // AX can start later than submission. This lower bound on arrival
        // excludes time spent waiting for the stop reply and orientation.
        self.earliest_dump = Some(submitted + raw.took.min(ended - submitted));
        // Another app may have come to the front meanwhile, and be what was read.
        self.answered = None;
        let watched = self.watched_still();
        let source = self.front_source();
        self.check_news()?;
        let mut monitor = monitor.or_else(|| {
            starting
                .as_ref()
                .and_then(|start| self.reconciled_during_read(start, &before))
        });
        // An unmanaged row still checks independently after permission.
        // Let a watched arrival finish reconciling in parallel with AX,
        // then account for every event before exposing the scan to a picker.
        if !self.reader.managed
            && monitor.is_none()
            && raw.has_ended
            && verified_arrival
            && let Some((events, expect)) = &mut scan
        {
            self.wait_for_transition(None, submitted + self.limits.settle, None)
                .await
                .map_err(Unread::Refused)?;
            self.check_news()?;
            check_launch(self, events, expect)?;
            monitor = self.monitored().filter(|v| v.front == before);
        }
        // A late arrival can invalidate the launch view. Close this scan
        // directly instead. The row still checks every intervening event.
        if launching && monitor != self.monitored_screen() {
            monitor = None;
        }
        // An uninterrupted listener is the default for quick reads. A gap
        // or a change still needs a full check and invalidates this scan.
        let label = raw.app_mark();
        let baseline = monitor.as_ref().and_then(|view| self.trusted_root(view));
        let root_changed = baseline.is_some_and(|previous| previous != label);
        let protected = self.protected_root(&raw);
        if (self.reader.managed || launching) && (root_changed || protected) {
            if how.is_result && root_changed {
                self.result_issue = Some(ResultIssue::Layout);
            }
            if raw.has_ended
                && root_changed
                && !protected
                && !launching
                && let Some(cover) = raw.overlay()
            {
                self.refused_cover = Some((before, cover));
            }
            self.block_screen();
            return Err(if raw.has_ended {
                Unread::Refused(Reason::ScreenMoved)
            } else {
                Unread::CleanupUnconfirmed
            });
        }
        // A new monitor generation has no trusted AX root yet. A veto from
        // the reader also survives until an independent closing check.
        // An inspection may share a full screen's cache key. When it
        // actually reads AX it still needs the partial read's closing check.
        // A full scan for a tap before typing always closes with a direct
        // check. A listener alone could miss a switch to a protected app.
        let needs_list = (self.trust_events && (how.is_part || !how.quick))
            || self.reader.managed
                && (self.reader.verify_front || monitor.is_some() && baseline.is_none());
        // An unchanged AX name cannot disprove a silent switch to another
        // bundle. Close every sequence result independently of exclusions.
        let sequence_result = how.is_result && self.trust_events;
        let mut unchanged = false;
        let after = if self.trust_events
            && !needs_list
            && !how.is_result
            && !root_changed
            && monitor.is_some()
            && let Some(view) = self.monitored_screen()
        {
            // A direct opening check may itself have completed the
            // listener baseline before this dump was submitted.
            unchanged =
                live.as_ref().is_none_or(|old| old == &view) && monitor.as_ref() == Some(&view);
            self.saw(view.front.clone(), Instant::now());
            view.front
        } else if sequence_result && raw.has_ended {
            Box::pin(self.close_result(&before, raw.orientation)).await?
        } else if self.cold.is_some()
            && let Some((events, expect)) = &mut scan
        {
            Box::pin(self.close_launch(events, expect, ended))
                .await
                .map_err(Unread::Refused)?
        } else if launching {
            Box::pin(self.scan_front(ForegroundCheck::Observation(None)))
                .await
                .map_err(Unread::Refused)?
        } else {
            self.front_after(&before, began)
                .await
                .map_err(Unread::Refused)?
        };
        let said = self.said_since(watched, source);
        if raw.has_ended
            && let Some((events, expect)) = &mut scan
        {
            if let Some(launch) = launch {
                launch.heard_while_reading(events);
            }
            check_launch(self, events, expect)?;
        }
        if after == Front::Locked {
            self.block_screen();
            return Err(Unread::Locked);
        }
        self.may_read(&after, is_open).map_err(Unread::Refused)?;
        let moved = || {
            if raw.has_ended {
                Unread::Refused(Reason::ScreenMoved)
            } else {
                Unread::CleanupUnconfirmed
            }
        };
        // A matching process list cannot overrule a different AX root.
        if (!is_open && after != before) || (sequence_result && root_changed) {
            if sequence_result && root_changed {
                self.result_issue = Some(ResultIssue::Layout);
            }
            return Err(moved());
        }
        // A direct closing answer can itself supply the first process
        // baseline. The listener publishes it on the next heartbeat.
        if monitor.is_none()
            && before == after
            && let Some(start) = &starting
        {
            if pending_pad && raw.has_ended {
                monitor = Box::pin(self.settled_pad(start, &before)).await?;
                // A late publication still needs an independent foreground
                // and direction check after permission, before first down.
                self.verify_launch = true;
                if let Some(view) = &monitor
                    && self.trusted_root(view).is_some_and(|old| old != label)
                {
                    self.block_screen();
                    return Err(moved());
                }
            } else {
                monitor = self.first_view_after_read(start, &before).await;
            }
            self.check_news()?;
        }
        if let Some(old) = monitor {
            let new = self.monitored_screen().ok_or_else(moved)?;
            if old.source != new.source
                || old.app_changes != new.app_changes
                || old.front != before
                || new.front != after
            {
                return Err(moved());
            }
            // A sequence result has the same coverage plus a direct
            // closing answer, even on a device with no video.
            unchanged |= (sequence_result || needs_list) && live.as_ref().is_none_or(|v| v == &old)
                || starting.is_some() && live.is_none();
            unchanged &= old.layout == new.layout;
            if needs_list {
                self.reader.verify_front = false;
            }
            self.reading_view = unchanged.then_some(new);
            self.app_label = Some((old.source, old.app_changes, label));
        }
        let front = (after == before).then_some(after);
        Ok((
            raw,
            Observation {
                front,
                ended,
                said,
                unchanged,
            },
        ))
    }

    /// With apps to keep out of, only what is certainly none of them is read.
    fn may_read(&self, front: &Front, is_open: bool) -> Result<(), Reason> {
        self.allowed(front)?;
        match front {
            Front::App(_) | Front::Home => Ok(()),
            _ if is_open => Ok(()),
            Front::Hidden => Err(Reason::AppHidden),
            _ => Err(Reason::NotInFront(front.clone())),
        }
    }

    /// A picture for the caller. With apps to keep out of, only one that certainly
    /// shows none of them, and then also what was in front.
    /// `before` is what was just said to be in front.
    async fn picture(
        &mut self,
        wait: Duration,
        mut before: Option<Front>,
    ) -> Result<(Shot, Option<Front>), Reason> {
        if self.keep_out.is_empty() {
            return Ok((self.capture(wait).await?, None));
        }
        self.may_show()?;
        let unseen = self.look_after;
        let first_news = Instant::now() + FIRST_NEWS;
        for _ in 0..PICTURE_TRIES {
            match self.still_picture(wait, before.take(), first_news).await {
                Ok((shot, front)) => return Ok((shot, Some(front))),
                Err(reason) => {
                    self.unsee(unseen);
                    if reason != Reason::ScreenMoved {
                        return Err(reason);
                    }
                }
            }
        }
        Err(Reason::ScreenMoved)
    }

    /// A picture for the caller, if `front` was in front before it and still is.
    async fn picture_of(&mut self, front: &Front) -> Result<Shot, Reason> {
        let unseen = self.look_after;
        let picture = self.picture(self.limits.capture, Some(front.clone()));
        let (shot, pictured) = picture.await?;
        let shows = match pictured {
            None => self.still_shows(front).await,
            Some(pictured) if pictured == *front => Ok(()),
            Some(other) => Err(Reason::OutdatedPicture(other)),
        };
        if let Err(reason) = shows {
            self.unsee(unseen);
            return Err(reason);
        }
        Ok(shot)
    }

    /// The answers about the app in front are from moments before and after the
    /// picture. Only a screen that never moved in between shows that no other app
    /// was there meanwhile.
    async fn still_picture(
        &mut self,
        wait: Duration,
        before: Option<Front>,
        first_news: Instant,
    ) -> Result<(Shot, Front), Reason> {
        let began = Instant::now();
        // Getting ready is what starts the screen stream.
        let mut before = match before {
            Some(front) => Some(self.may_be_shown(front)?),
            None if self.armed_at.is_none() => Some(self.shown_front().await?),
            None => None,
        };
        self.watch_screen().await?;
        let changes = self.device.as_mut().and_then(Device::changes);
        let scene = || changes.as_ref().map(|c| *c.borrow());
        // A screen that moves is fine too where the phone tells which app comes. For
        // this long before and after the picture there must be no news.
        let news = self.limits.news;
        let mut until = Instant::now() + PICTURE_CALM;
        let mut has_news = false;
        let (is_still, scene_before, since) = loop {
            let heard = self.news();
            if heard.is_some() && !has_news {
                has_news = true;
                until = Instant::now() + PICTURE_CALM + news + self.limits.unseen;
            }
            let is_still = match heard {
                Some(_) => self.seems_proven(),
                None => scene().is_some_and(|scene| scene.is_still),
            };
            // Since when the phone has told of nothing new.
            let since = heard.map(|heard| heard.since);
            let is_moving = self
                .news()
                .is_some_and(|heard| heard.moving_since.is_some());
            if is_still || !is_moving && since.is_some_and(|since| since.elapsed() >= news) {
                break (is_still, scene(), since);
            }
            let is_first_due = self.awaits_first_news() && Instant::now() < first_news;
            if Instant::now() >= until && !is_first_due {
                return Err(Reason::ScreenMoved);
            }
            self.hold(NOTICE).await?;
        };
        // One answer from before is enough, whenever it came. What the picture shows
        // follows from the answer after it, because nothing moves until then.
        let front = match before.take() {
            Some(front) => front,
            None => self.shown_front().await?,
        };
        let shot = self.capture(wait).await?;
        let taken = Instant::now();
        // The phone has to say it now, because news of another app may be on its way.
        let after = self.ask_now(Some((&front, began))).await;
        let mut after = self.may_be_shown(after.map_err(Reason::Phone)?)?;
        self.hold(PICTURE_AFTER.saturating_sub(taken.elapsed()))
            .await?;
        // A stream that broke off says nothing. Then this starts another one, and
        // the end of the old one shows below.
        self.watch_screen().await?;
        let stayed_still = is_still
            && changes.as_ref().is_some_and(|c| c.has_changed().is_ok())
            && scene() == scene_before;
        if !stayed_still && after == front {
            // Then only news can tell, once none can be on its way any more.
            loop {
                let heard = self.news().ok_or(Reason::ScreenMoved)?;
                let is_moving = heard.moving_since.is_some_and(|at| at <= taken + news);
                let was_calm = since == Some(heard.since) && heard.since + news <= taken;
                if is_moving || !was_calm {
                    after = heard.front;
                    if after == front {
                        return Err(Reason::ScreenMoved);
                    }
                    break;
                }
                if heard.asked >= taken + news {
                    break;
                }
                self.hold(NOTICE).await?;
            }
        }
        if after != front {
            return Err(Reason::OutdatedPicture(after));
        }
        Ok((shot, front))
    }

    /// For a moment only, and not at all on a phone that does not show it.
    async fn wait_until_still(&mut self) -> Result<(), Reason> {
        let changes = self.device.as_mut().and_then(Device::changes);
        let until = Instant::now() + PICTURE_CALM;
        while changes.as_ref().is_some_and(|c| !c.borrow().is_still) && Instant::now() < until {
            self.hold(NOTICE).await?;
        }
        Ok(())
    }

    async fn watch_screen(&mut self) -> Result<(), Reason> {
        // It gets the iPhone ready for a touch.
        self.goes_out()?;
        self.armed_at = Some(Instant::now());
        ask!(self, self.limits.open, arm(Input::Touch)).map_err(Reason::Phone)
    }

    /// What is in front, if it may be shown.
    async fn shown_front(&mut self) -> Result<Front, Reason> {
        let (front, _) = self.front_now().await.map_err(Reason::Phone)?;
        self.may_be_shown(front)
    }

    fn may_be_shown(&self, front: Front) -> Result<Front, Reason> {
        self.allowed(&front)?;
        match front {
            Front::App(_) | Front::Home => Ok(front),
            Front::Hidden => Err(Reason::AppHidden),
            _ => Err(Reason::OutdatedPicture(front)),
        }
    }

    /// A picture was dropped, so it did not show anyone what an input did.
    fn unsee(&mut self, look_after: Option<u64>) {
        self.look_after = look_after;
        self.reader.state.image = None;
    }

    /// Whether a picture that was just taken shows what was in front before it.
    /// With apps to keep out of, [`Self::picture`] has already made sure.
    async fn still_shows(&mut self, before: &Front) -> Result<(), Reason> {
        let after = ask!(self, self.limits.call, ask_front()).map_err(Reason::Phone)?;
        if let Some(span) = self.direct_answers.upgrade() {
            span.record(&after);
        }
        match after {
            Front::App(_) | Front::Home | Front::Hidden if after == *before => Ok(()),
            _ => Err(Reason::OutdatedPicture(after)),
        }
    }

    /// Reading still helps when the app in front is not clear, so say so and go on.
    async fn front_or_unclear(&mut self) -> Result<Front, Reason> {
        let asked = Instant::now();
        let front = self.front_now().await.map(|(front, _)| front);
        self.or_unclear(front, asked)
    }

    /// Closing check for a reading without a trusted event baseline.
    async fn front_after(&mut self, before: &Front, began: Instant) -> Result<Front, Reason> {
        if self.keep_out.is_empty() && !self.requires_direct() {
            return self.front_or_unclear().await;
        }
        Box::pin(self.scan_front(ForegroundCheck::Observation(Some((before, began))))).await
    }

    // Invalidated samples are not ambiguous process lists. Keep the
    // original scan interval and all its event and root checks.
    async fn scan_front(&mut self, check: ForegroundCheck<'_>) -> Result<Front, Reason> {
        let asked = Instant::now();
        if self.trust_events && self.tracks.batch.is_some() {
            let (front, sampled) = self.foreground(check, asked + self.limits.settle).await?;
            self.saw(front.clone(), sampled);
            return Ok(front);
        }
        let before = match check {
            ForegroundCheck::Observation(before) => before,
            _ => None,
        };
        let front = self.ask_now(before).await;
        self.or_unclear(front, asked)
    }

    fn or_unclear(&mut self, front: Result<Front, Fault>, asked: Instant) -> Result<Front, Reason> {
        match front {
            Ok(front) => {
                self.saw(front.clone(), asked);
                Ok(front)
            }
            Err(fault @ Fault::Lost(_)) => Err(Reason::Phone(fault)),
            Err(fault) => Ok(Front::Unclear(fault.to_string())),
        }
    }

    /// The caller's own look at the screen, the only thing that sets the
    /// expected app and that allows input again after an unknown outcome.
    async fn look(&mut self, ticket: Option<Ticket>, wait: Duration) -> Result<Look, Reason> {
        let wait = wait.min(self.limits.action);
        let mut pending = match ticket {
            None => self.begin_reading().await?,
            Some(t) => match self.reader.pending.take_if(|p| p.number == t.0) {
                Some(pending) => pending,
                None => return Err(Reason::Invalid("that reading is not waiting".into())),
            },
        };
        let Some(mut screen) = self.finish_reading(&mut pending, wait).await? else {
            let ticket = Ticket(pending.number);
            self.reader.pending = Some(pending);
            return Ok(Look::Pending(ticket));
        };
        for _ in 0..2 {
            if !screen.is_empty() || self.still_wanted().is_err() {
                break;
            }
            sleep(POLL).await;
            match self.read_screen().await {
                Ok(again) => screen = again,
                Err(_) => break,
            }
        }
        let outdated = self
            .reader
            .state
            .latest
            .as_ref()
            .is_some_and(|l| l.reading > screen.reading);
        self.remember(&screen);
        if !outdated {
            self.last_app = match &screen.front {
                Front::App(id) => Some(id.clone()),
                _ => None,
            };
        }
        if self.look_after.is_some_and(|n| screen.reading > n) {
            self.look_after = None;
        }
        Ok(Look::Ready {
            outdated,
            empty: screen.is_empty(),
            screen,
        })
    }

    /// Read within another request.
    async fn read_screen(&mut self) -> Result<Screen, Reason> {
        if self.unreadable {
            return Err(Reason::NoScreen(Fault::Unsupported));
        }
        let mut pending = self.begin_reading().await?;
        let until = Instant::now() + self.limits.read;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let wait = left.min(Duration::from_millis(100));
            if let Some(screen) = self.finish_reading(&mut pending, wait).await? {
                self.remember(&screen);
                return Ok(screen);
            }
            if left.is_zero() {
                return Err(Reason::NoScreen(Fault::Slow));
            }
            // After an input, the reading shows what it did, so finish it.
            if !self.touched {
                self.go_on()?;
            }
        }
    }

    /// Read until two readings in a row look the same. The flag tells whether
    /// they did; it is `None` when `wait` is false.
    async fn read_settled(
        &mut self,
        wait: bool,
        comparing: bool,
    ) -> Option<(Screen, Option<bool>)> {
        // The ordinary settling rule compares elements only. Keep a separate
        // veto for every reading, even one replaced by a later picture.
        let usable = |s: &Screen| {
            matches!(s.front, Front::App(_)) && s.covered == Some(false) && !s.is_empty()
        };
        let until = Instant::now() + self.limits.settle;
        let mut next_poll = Instant::now() + POLL;
        let mut screen = match self.read_screen().await {
            Ok(screen) => screen,
            Err(why) => {
                if comparing && !matches!(why, Reason::NoScreen(Fault::Unsupported)) {
                    self.batch_watch = None;
                }
                return None;
            }
        };
        if comparing && !usable(&screen) {
            self.batch_watch = None;
        }
        if !wait {
            return Some((screen, None));
        }
        while Instant::now() < until && self.still_wanted().is_ok() {
            // The check after a slow screen can already have taken the
            // polling interval. Keep both samples and every coverage veto.
            let wait = next_poll.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                self.hold(wait).await.ok()?;
            }
            next_poll = Instant::now() + POLL;
            let Ok(next) = self.read_screen().await else {
                break;
            };
            if comparing && (!usable(&next) || next.front != screen.front) {
                self.batch_watch = None;
            }
            let same = next.looks_like(&screen);
            screen = next;
            if same {
                return Some((screen, Some(true)));
            }
        }
        Some((screen, Some(false)))
    }

    // --- Before and after an input ---

    /// Nothing from before stands in the way of an input.
    fn is_settled(&self) -> Result<(), Reason> {
        if self.look_after.is_some() {
            Err(Reason::LookFirst)
        } else if !self.held.is_empty() {
            Err(Reason::StillDown)
        } else {
            Ok(())
        }
    }

    fn expected(&self, asked: Option<Expect>) -> Result<Expect, Reason> {
        self.is_settled()?;
        asked
            .or_else(|| self.last_app.clone().map(Expect::App))
            .ok_or(Reason::NoExpectedApp)
    }

    /// The app in front does not change when Control Center opens over it, so
    /// something else has to show that nothing covers the app.
    fn uncovered(&mut self, screen: Option<&Screen>) -> Result<(), Reason> {
        self.check_picture_watch()?;
        let shown = self
            .named
            .filter(|shot| shot.asked.elapsed() <= self.limits.seen);
        self.basis = match screen.filter(|s| !s.is_empty()).and_then(|s| s.covered) {
            Some(true) => return Err(Reason::CoveredBySystem),
            Some(false) => Some(Basis::Tree),
            None if shown.is_some() => Some(Basis::Capture),
            None => {
                // A screen of an app to keep out of is empty too.
                screen.map_or(Ok(()), |s| self.allowed(&s.front))?;
                return Err(Reason::MayBeCovered);
            }
        };
        Ok(())
    }

    fn check_picture_watch(&mut self) -> Result<(), Reason> {
        if let Some(watch) = self.named.and_then(|shot| shot.watch)
            && Some(watch) != self.picture_watch()
        {
            if self
                .device
                .as_ref()
                .and_then(Device::front_revision)
                .is_some_and(|rev| rev.picture_watch().repeats_only(watch))
            {
                return Err(self.interrupted(StopKind::PictureWatch));
            }
            return Err(Reason::MayBeCovered);
        }
        Ok(())
    }

    /// A permission prompt can leave the app underneath in front. A picture
    /// is still required. AX can veto it once per run of points, never grant it.
    async fn check_point_cover(
        &mut self,
        expect: &Expect,
        before: Option<&Screen>,
        canvas: bool,
    ) -> Result<Option<RawTree>, Reason> {
        if self.basis != Some(Basis::Capture)
            || *expect == Expect::Home
            || self.point_watch.is_some()
        {
            return Ok(None);
        }
        self.may_show()?;
        self.allowed(&expected_front(expect))?;
        if let Some(screen) = before {
            self.judge(screen.front.clone(), expect)?;
        } else if let Some((front, _)) = self.front_in_hand() {
            self.allowed(&front)?;
        }
        if let Some(heard) = self.news() {
            self.allowed(&heard.front)?;
        }
        self.watch_point();
        let tree = self.point_tree(canvas).await?;
        // A repeat during AX cannot erase a conflicting direction or root.
        if canvas
            && let Some(raw) = &tree
            && let Some(way) = raw.orientation
            && way
                != self
                    .named
                    .and_then(|p| p.way)
                    .unwrap_or(Orientation::Portrait)
        {
            return Err(Reason::Landscape);
        }
        // Do not extend the lifetime of the named picture while waiting for AX.
        self.uncovered(before)?;
        Ok(tree)
    }

    fn watch_point(&mut self) {
        let revision = self.device.as_ref().and_then(Device::front_revision);
        self.point_watch = Some(batch::TapEvents::new(revision.as_ref(), true));
    }

    fn check_point_root(&mut self, tree: &RawTree) -> Result<(), Reason> {
        if !tree.is_of_an_app() {
            self.block_screen();
            return Err(if !self.keep_out.is_empty() && tree.is_app_list() {
                Reason::AppSwitcher
            } else {
                Reason::CoveredBySystem
            });
        }
        Ok(())
    }

    fn question(&mut self) -> Result<Question, Reason> {
        self.ask_app(false)
    }

    fn ask_app(&mut self, delivery: bool) -> Result<Question, Reason> {
        let device = self
            .device
            .as_mut()
            .ok_or_else(|| Reason::Phone(Fault::Lost("not connected".into())))?;
        let asking = if delivery {
            device.confirm_front()
        } else {
            device.ask_front()
        };
        let turn = self.asking.clone();
        let sent = Arc::new(OnceLock::new());
        self.question_sent = sent.clone();
        let asking = timeout(self.limits.call, async move {
            // The phone gets one at a time, also after nobody waits for the last one.
            let _turn = turn.lock().await;
            let _ = sent.set(Instant::now());
            asking.await
        });
        let (asked, answer_ms) = (Instant::now(), self.answer_ms.clone());
        // Bind the answer to the request that asked, even if news wins the race.
        let span = self.direct_answers.clone();
        Ok(tokio::spawn(async move {
            let answer = asking.await.unwrap_or(Err(Fault::Slow));
            if !delivery
                && let Ok(front) = &answer
                && let Some(log) = span.upgrade()
            {
                log.record(front);
            }
            if !delivery {
                answer_ms.store(asked.elapsed().as_millis() as u64, Ordering::Release);
            }
            answer
        }))
    }

    /// The answer, or `None` when there is none after `wait`.
    async fn answer(
        &mut self,
        question: &mut Question,
        wait: Duration,
    ) -> Result<Option<Result<Front, Fault>>, Reason> {
        let over = over(self.turn.clone(), self.closing.clone());
        let result = tokio::select! {
            biased;
            () = over => return Err(self.why(Reason::Interrupted)),
            result = self.watch_clear(timeout(wait, question)) => result?,
        };
        let Ok(result) = result else {
            return Ok(None);
        };
        let result = result.unwrap_or_else(|e| Err(Fault::Failed(e.to_string())));
        if let Ok(front) = &result {
            self.protected_seen |= self.allowed(front).is_err();
        }
        self.note(&result);
        Ok(Some(result))
    }

    /// The last thing before an input: the right app is in front right now.
    async fn check_front(&mut self, expect: &Expect) -> Result<(), Reason> {
        self.still_wanted()?;
        if self.requires_direct() {
            return self.ask_for(expect).await;
        }
        if self.news().is_some() {
            let asked = Instant::now();
            let (front, is_told) = self.front_now().await.map_err(Reason::Phone)?;
            self.judge(front, expect)?;
            if is_told {
                self.prove(expect).await?;
            } else if asked.elapsed() > self.limits.fresh {
                return Err(Reason::TooSlow);
            }
            self.saw(expected_front(expect), Instant::now());
            return self.still_wanted();
        }
        self.ask_for(expect).await
    }

    // Retry only the observation invalidated by a notification. Never replay
    // an input, consume a service retry or turn a tunnel loss into a race.
    async fn foreground(
        &mut self,
        mut check: ForegroundCheck<'_>,
        until: Instant,
    ) -> Result<(Front, Instant), Reason> {
        let mut backoff = POLL;
        let mut unclear = None;
        loop {
            self.still_wanted()?;
            let asked = Instant::now();
            let answer = match &mut check {
                ForegroundCheck::Permit(question) => self
                    .answer(question, until.saturating_duration_since(asked))
                    .await?
                    .ok_or(Reason::TooSlow)?,
                ForegroundCheck::Direct => ask!(self, self.limits.call, ask_front()),
                ForegroundCheck::Observation(Some(before)) => self.ask_now(Some(*before)).await,
                ForegroundCheck::Observation(None) | ForegroundCheck::BeforeSequence => {
                    if let Some(heard) = self.news()
                        && (heard.front == Front::Locked || self.allowed(&heard.front).is_err())
                    {
                        return Ok((heard.front, asked));
                    }
                    if let Some(last) = unclear.clone() {
                        match tokio::time::timeout_at(until, self.ask_now(None)).await {
                            Ok(answer) => answer,
                            Err(_) => return Ok(last),
                        }
                    } else {
                        self.ask_now(None).await
                    }
                }
                ForegroundCheck::Confirmation => self.front_now().await.map(|(front, _)| front),
            };
            match answer {
                // No target has been selected yet. Only a new direct answer
                // can resolve overlap. Never wait through a permission prompt.
                Ok(front @ Front::Unclear(_))
                    if (matches!(check, ForegroundCheck::BeforeSequence)
                        || matches!(check, ForegroundCheck::Observation(None))
                            && !self.reader.checking_picture()
                            && self.tracks.batch.is_none()
                            && front.retry_observation())
                        && front.asks().is_none()
                        && Instant::now() + backoff < until =>
                {
                    unclear = Some((front, asked));
                    self.discard_view();
                    self.hold(backoff).await?;
                    backoff *= 2;
                }
                Ok(front) => return Ok((front, asked)),
                Err(Fault::ForegroundChanged) => {
                    // A direct list may itself be needed to end the transition.
                    if matches!(check, ForegroundCheck::Confirmation) {
                        self.wait_for_transition(None, until, None).await?;
                    }
                    if asked.elapsed() < NOTICE {
                        if matches!(check, ForegroundCheck::Direct)
                            && self.opened.is_some()
                            && self.reader.state.layouts.checking_version()
                        {
                            self.keypad_beat(until).await?;
                        } else {
                            self.hold(NOTICE).await?;
                        }
                    }
                    if Instant::now() >= until {
                        if self.tracks.batch.is_some()
                            || matches!(check, ForegroundCheck::BeforeSequence)
                        {
                            self.skip(CalculatorSkip::Taps(TapsStop::Deadline));
                        }
                        return Err(self.interrupted(StopKind::FrontEpochDeadline));
                    }
                    if let ForegroundCheck::Permit(question) = &mut check {
                        self.check_prepared_view()?;
                        self.check_layout()?;
                        *question = self.question()?;
                    }
                }
                Err(fault) => return Err(Reason::Phone(fault)),
            }
        }
    }

    async fn ask_for(&mut self, expect: &Expect) -> Result<(), Reason> {
        let until = Instant::now() + self.limits.settle;
        self.ask_for_until(expect, until).await
    }

    async fn ask_for_until(&mut self, expect: &Expect, until: Instant) -> Result<(), Reason> {
        // The first answer may be slow only because its service had to be opened.
        for _ in 0..2 {
            self.asks_in_launch();
            let (front, asked) =
                match Box::pin(self.foreground(ForegroundCheck::Direct, until)).await {
                    Err(Reason::Phone(Fault::Slow)) => {
                        self.no_use_in_launch(NoUse::Slow);
                        continue;
                    }
                    answer => answer?,
                };
            self.judge(front, expect)?;
            self.saw(expected_front(expect), asked);
            if asked.elapsed() <= self.limits.fresh {
                return self.still_wanted();
            }
            self.no_use_in_launch(NoUse::Old);
        }
        Err(Reason::TooSlow)
    }

    fn allowed(&self, front: &Front) -> Result<(), Reason> {
        match front {
            Front::App(app) if self.keep_out.iter().any(|k| k.eq_ignore_ascii_case(app)) => {
                Err(Reason::KeptOut(front.clone()))
            }
            _ => Ok(()),
        }
    }

    fn judge(&self, front: Front, expect: &Expect) -> Result<(), Reason> {
        self.allowed(&front)?;
        if front == Front::Hidden {
            return Err(Reason::AppHidden);
        }
        if is_expected(&front, expect) {
            return Ok(());
        }
        Err(Reason::WrongApp {
            expected: expect.clone(),
            actual: front,
        })
    }

    /// Getting ready shows on the phone, so an input that is going to be refused
    /// must not start it. The caller still checks again right before the input.
    async fn arm(&mut self, expect: &Expect, input: Input) -> Result<(), Reason> {
        self.checking = None;
        if self.armed_at.is_none() {
            self.check_front(expect).await?;
        }
        self.still_wanted()?;
        self.prepare(input).await
    }

    async fn prepare(&mut self, input: Input) -> Result<(), Reason> {
        if self.reached.is_some() {
            return Ok(());
        }
        let was_armed = self.armed_at.is_some();
        let arming = Instant::now();
        self.armed_at = Some(arming);
        ask!(self, self.limits.open, arm(input)).map_err(Reason::Phone)?;
        if was_armed && input == Input::Touch {
            // Then it is only one question and its answer.
            let trip = arming.elapsed();
            self.trip = Some(self.trip.map_or(trip, |t| t.min(trip)));
        }
        Ok(())
    }

    /// The same as [`Self::arm_touch`] for a tap on what was just read, or for a swipe up or
    /// down there. False when the answer from the end of the reading is not enough.
    async fn arm_after(&mut self, said: &told::Said, expect: &Expect) -> Result<bool, Reason> {
        if self.armed_at.is_none() || !self.is_enough(said, expect) {
            return Ok(false);
        }
        self.still_wanted()?;
        self.prepare(Input::Touch).await?;
        // A still screen can outlive its listener. The previous reply
        // cannot establish the foreground on the replacement.
        if said.source != self.front_source() {
            return Err(self.interrupted(StopKind::ArmSource));
        }
        // That may have taken a while.
        if !self.is_enough(said, expect) {
            self.check_front(expect).await?;
        }
        self.still_wanted()?;
        Ok(true)
    }

    fn front_source(&self) -> Option<u64> {
        self.device
            .as_ref()
            .and_then(Device::front_revision)
            .map(|r| r.source)
    }

    /// Get ready for a touch and make sure that the right app is in front. Gives
    /// the time of the question that said so.
    async fn arm_touch(&mut self, expect: &Expect) -> Result<Instant, Reason> {
        Box::pin(self.arm_touch_until(expect, None)).await
    }

    async fn arm_touch_until(
        &mut self,
        expect: &Expect,
        launch: Option<Instant>,
    ) -> Result<Instant, Reason> {
        // Both at once, because each waits for the phone. This is only for an app
        // that was in front a moment ago, so that a refused input still hardly ever
        // shows on the phone.
        let was_there = self.front.as_ref().is_some_and(|(front, asked)| {
            is_expected(front, expect) && asked.elapsed() <= self.limits.seen
        });
        // Where the phone has told enough by itself, there is nothing to ask.
        if was_there && !self.is_proven() {
            self.still_wanted()?;
            // Reuse a post-tap question only on the listener it came from.
            let last = self.checking.take();
            let recent = last.filter(|(asked, ..)| asked.elapsed() <= STILL_GOOD);
            let is_new = recent.is_none();
            let (mut asked, source, mut question) = match recent {
                Some((asked, source, mut answer)) => {
                    let answer = async move {
                        let answer = answer.wait_for(Option::is_some).await;
                        let answer = answer.ok().and_then(|a| a.clone());
                        answer.unwrap_or(Err(Fault::Slow))
                    };
                    (asked, source, tokio::spawn(answer))
                }
                None => (Instant::now(), self.front_source(), self.question()?),
            };
            self.prepare(Input::Touch).await?;
            match self.answer(&mut question, self.limits.call).await? {
                Some(Ok(front)) => {
                    // A new question can accompany the first open. Replacing an
                    // existing listener breaks the evidence for this touch.
                    if (!is_new || source.is_some()) && source != self.front_source() {
                        return Err(self.interrupted(StopKind::ArmSource));
                    }
                    if let Err(reason) = self.judge(front, expect) {
                        self.front = None;
                        self.release().await;
                        return Err(reason);
                    }
                    // It may have waited for the one before, and says nothing about then.
                    if let Some(sent) = self.question_sent.get().filter(|_| is_new) {
                        asked = *sent;
                    }
                    // The phone may have told of another app since the question.
                    let news = self.news().map(|heard| heard.front);
                    let is_agreed = news.is_none_or(|front| is_expected(&front, expect));
                    if asked.elapsed() <= WHILE_OPENING && is_agreed {
                        self.still_wanted()?;
                        return Ok(asked);
                    }
                }
                Some(Err(Fault::ForegroundChanged)) => {
                    // Only the question was invalidated. Never replay preparation,
                    // selection or permission, or accept a replacement listener.
                    let until = launch.ok_or(Reason::Phone(Fault::ForegroundChanged))?;
                    if Instant::now() >= until || source != self.front_source() {
                        return Err(Reason::Interrupted);
                    }
                    let asked = Instant::now();
                    tokio::time::timeout_at(until, Box::pin(self.ask_for_until(expect, until)))
                        .await
                        .map_err(|_| Reason::Interrupted)??;
                    if source != self.front_source() {
                        return Err(Reason::Interrupted);
                    }
                    return Ok(asked);
                }
                None | Some(Err(Fault::Slow)) => {}
                Some(Err(fault)) => return Err(Reason::Phone(fault)),
            }
        } else {
            self.arm(expect, Input::Touch).await?;
        }
        let asked = Instant::now();
        self.check_front(expect).await?;
        Ok(asked)
    }

    /// How long the change from a tap takes at least.
    fn soonest(&self) -> Duration {
        self.trip.unwrap_or(SOONEST)
    }

    /// The screen is still, and no change from an earlier tap is on its way.
    fn is_clear(&self, scene: Scene) -> bool {
        let waiting = self.last_down.borrow().is_some_and(|last| {
            last.elapsed() < self.limits.change && scene.changed.is_none_or(|at| at < last)
        });
        scene.is_still && !waiting
    }

    /// Between two taps, only a screen that was still before can show that the
    /// second goes to the same place, or a fast answer where nobody sees the screen.
    async fn calm(&mut self, expect: &Expect) -> Result<(), Reason> {
        let is_clear = |this: &mut Self| {
            let changes = this.device.as_mut().and_then(Device::changes);
            changes.map(|changes| this.is_clear(*changes.borrow()))
        };
        let until = Instant::now() + DOUBLE_TAP_CALM;
        let mut waited = false;
        while is_clear(self) == Some(false) && Instant::now() < until {
            waited = true;
            self.hold(NOTICE).await?;
        }
        if waited {
            self.check_front(expect).await?;
        }
        let answer = Duration::from_millis(self.answer_ms.load(Ordering::Acquire));
        let is_fast = !answer.is_zero() && answer < DOUBLE_TAP_LATEST;
        // Without a stream there is only the answer.
        if is_clear(self).unwrap_or(is_fast) {
            Ok(())
        } else {
            Err(Reason::SecondTapUnsafe)
        }
    }

    /// After the first of two taps, wait for a sign that the second goes to the
    /// same screen.
    async fn may_tap_again(&mut self, expect: &Expect, first: &Watched) -> Result<(), Reason> {
        let lifted = Instant::now();
        let mut question = self.question()?;
        loop {
            match self.answer(&mut question, NOTICE).await? {
                Some(Ok(front)) => {
                    self.judge(front, expect)?;
                    break;
                }
                Some(Err(Fault::Slow)) => return Err(Reason::SecondTapUnsafe),
                Some(Err(fault)) => return Err(Reason::Phone(fault)),
                None if lifted.elapsed() < DOUBLE_TAP_LATEST => {}
                None if first.is_unmoved() && !self.is_flickering() => break,
                None => return Err(Reason::SecondTapUnsafe),
            }
        }
        self.hold(DOUBLE_TAP_GAP.saturating_sub(lifted.elapsed()))
            .await?;
        // The answer is from the moment of the question, and the app may have
        // changed since.
        if first.may_have_changed() {
            return Err(Reason::SecondTapUnsafe);
        }
        Ok(())
    }

    /// Record a contact without consulting video during a row.
    fn note_down(&mut self) -> Watched {
        let down = Instant::now();
        if self.reached.is_none() {
            self.last_down.send_replace(Some(down));
        }
        Watched {
            changes: None,
            baseline: None,
            compare: None,
            down,
            is_clear: false,
            waiting_for_key: false,
        }
    }

    /// Look at the screen stream right before a touch.
    fn watch(&mut self, before: Option<&Screen>) -> Watched {
        let changes = self.device.as_mut().and_then(Device::changes);
        let scene = changes.as_ref().map(|c| *c.borrow()).unwrap_or_default();
        let is_clear = self.is_clear(scene);
        let down = self.note_down().down;
        if self.tracks.batch.is_some() {
            // An older capture can authorize a tap even when the current
            // reading is empty or cannot tell whether the app is covered.
            let usable = before.is_none_or(|s| {
                self.basis == Some(Basis::Tree) && matches!(s.front, Front::App(_))
            });
            let last_clear = (is_clear && usable).then_some(self.tracks.current);
            if let Some(batch) = &mut self.batch_watch {
                batch.last_clear = last_clear;
            } else {
                self.batch_watch = changes.clone().map(|changes| BatchWatch {
                    changes,
                    first: down,
                    was_still: scene.is_still,
                    last_clear,
                });
            }
        }
        Watched {
            changes,
            baseline: None,
            compare: None,
            down,
            is_clear,
            waiting_for_key: false,
        }
    }

    /// The tap went out. Tell when the screen changes. With an answer to wait for,
    /// nobody else finds out if the connection carried the touch.
    fn follow(&mut self, watched: Watched, answer: Option<Answered>) -> Option<JoinHandle<()>> {
        if self.tracks.batch.is_some() {
            self.tracks.last_sent_tap = Some(self.tracks.current);
            if let Some(gate) = &self.tracks.gate {
                gate.tap_sent(self.tracks.current);
            }
            if let Some(track) = &self.track {
                track.sent(Instant::now(), None);
            }
            return None;
        }
        let track = self.track.clone()?;
        track.sent(Instant::now(), None);
        let (limit, doubt) = (self.limits.change, self.doubt.clone());
        let (soonest, trip) = (self.soonest(), self.trip.unwrap_or_default());
        let last_down = self.last_down.subscribe();
        Some(tokio::spawn(async move {
            let mut is_same = false;
            if let Some(mut changes) = watched
                .changes
                .filter(|_| watched.is_clear || watched.waiting_for_key)
            {
                let down = watched.down;
                // A highlight can start before the first round trip. It cannot
                // prove delivery. Keep watching for later attributable motion,
                // then let a named tap compare the settled frames on timeout.
                let mut early = None;
                let change = changes.wait_for(|scene| {
                    let Some(at) = scene.changed.filter(|at| *at >= down) else {
                        return false;
                    };
                    // Motion dates the end of an uncertain interval as both
                    // changed and settled. That alone is no evidence of input.
                    if watched.waiting_for_key && scene.settled == Some(at) {
                        return false;
                    }
                    if at < down + soonest {
                        early = Some(at);
                        return false;
                    }
                    true
                });
                let at = match timeout(limit, change).await {
                    Ok(scene) => scene.ok().and_then(|scene| scene.changed),
                    Err(_) => {
                        is_same = watched.is_clear && early.is_none();
                        early
                    }
                };
                let last = (*last_down.borrow()).unwrap_or(down);
                // Once a flash beat our round-trip estimate, the next tap
                // could be just as fast. Stop attributing motion at its down.
                let cutoff = if early.is_some() { last } else { last + trip };
                if let Some(at) = at
                    && (last == down || at < cutoff)
                {
                    if let Some(compare) = watched.compare {
                        let (reply, same) = oneshot::channel();
                        if compare.send((at, reply)).is_ok() {
                            is_same = same.await.unwrap_or(false);
                        }
                    }
                    if !is_same && at >= down + soonest {
                        return track.seen(Evidence::Stream);
                    }
                }
            }
            if let Some(mut answer) = answer {
                let lost = match answer.wait_for(Option::is_some).await.as_deref() {
                    Ok(Some(Ok(_))) => None,
                    Ok(Some(Err(fault))) => Some(fault.to_string()),
                    Ok(None) | Err(_) => Some(Fault::Slow.to_string()),
                };
                if lost.is_some() {
                    doubt.store(true, Ordering::Release);
                    return track.unknown(lost);
                }
            }
            if is_same {
                track.no_change();
            }
        }))
    }

    /// A tap that comes back before the app in front was checked again.
    async fn follow_alone(&mut self, mut watched: Watched, after: After) -> Result<Report, Reason> {
        self.guard = None;
        let source = self.front_source();
        let asked = Instant::now();
        // After lift we only need evidence that the transport is alive.
        // This delivery check is separate from the next tap's view checks.
        let live = self
            .monitored()
            .and_then(|_| self.device.as_mut()?.fronts());
        let delivery_only = live.is_some();
        let question = if let Some(mut fronts) = live {
            // Wait off the critical path for a beat requested after lift.
            // Do not inject another lock RPC into a healthy stream.
            let limit = self.limits.call;
            tokio::spawn(async move {
                let later = fronts.wait_for(|h| h.as_ref().is_some_and(|h| h.asked > asked));
                timeout(limit, later)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .and_then(|h| h.as_ref().map(|h| h.front.clone()))
                    .ok_or(Fault::Slow)
            })
        } else {
            self.question()?
        };
        let (tx, answer) = watch::channel(None);
        tokio::spawn(async move {
            let answer = question.await.unwrap_or(Err(Fault::Slow));
            tx.send_replace(Some(answer));
        });
        self.checking = (!delivery_only).then(|| (asked, source, answer.clone()));
        let mut compare = watched.baseline.take().map(|before| {
            let (tx, request) = oneshot::channel();
            watched.compare = Some(tx);
            (before, request)
        });
        if after == After::Nothing
            && let Some((before, request)) = compare.take()
        {
            self.follow_flash(before, request, answer.clone(), watched.down);
        }
        let before = compare.as_ref().map(|(before, _)| before);
        let mut look = (after == After::Change)
            .then(|| self.clear_look(before))
            .flatten();
        let down = watched.down;
        let mut following = self.follow(watched, Some(answer.clone()));
        let mut report = Report::new(Outcome::Sent, None);
        if let (After::Change, Some(following)) = (after, &mut following) {
            let over = over(self.turn.clone(), self.closing.clone());
            tokio::select! {
                biased;
                () = over => return Ok(report),
                () = async {
                    if let Some((before, request)) = compare
                        && let Ok((changed, reply)) = request.await
                    {
                        let mut trace = super::PadTrace::default();
                        let same = Box::pin(self.restored(before, answer, changed, &mut trace)).await;
                        if let Some(look) = &mut look {
                            let moved = changed.saturating_duration_since(down);
                            trace.moved_ms = u32::try_from(moved.as_millis()).ok();
                            look.trace = trace;
                        }
                        let _ = reply.send(same);
                    }
                    let _ = following.await;
                } => {}
            }
            self.end_clear_look(look, asked);
            match self.track.as_ref().map(|t| t.state()) {
                Some(State::Seen) => report.change = Change::Changed,
                Some(State::NoChange) => report.change = Change::Same,
                Some(State::Sent) => return Ok(report),
                _ => {
                    self.doubt.store(false, Ordering::Release);
                    return Err(Reason::Phone(Fault::Slow));
                }
            }
            report.checked = Some(Basis::Stream);
        }
        Ok(report)
    }

    /// Inputs are never acknowledged. An answer to a later question at least
    /// proves that the connection carried everything before it.
    async fn confirm(&mut self) -> Result<Front, Reason> {
        let until = Instant::now() + self.limits.settle;
        let mut retried = false;
        let (front, asked) = loop {
            match Box::pin(self.foreground(ForegroundCheck::Confirmation, until)).await {
                Err(Reason::Phone(Fault::Slow | Fault::Failed(_))) if !retried => retried = true,
                answer => break answer?,
            }
        };
        self.saw(front.clone(), asked);
        Ok(front)
    }

    /// The same, and gets ready for a touch meanwhile. That only saves time later,
    /// so it may fail here.
    async fn confirm_and_arm(&mut self) -> Result<Front, Reason> {
        self.still_wanted()?;
        let asked = Instant::now();
        let mut question = self.question()?;
        let armed = self.watch_screen().await.is_ok();
        match self.answer(&mut question, self.limits.call).await? {
            Some(Ok(front)) => {
                if armed && self.tracks.batch.is_some() {
                    self.prepared_view = self.monitored().filter(|view| view.front == front);
                }
                self.saw(front.clone(), asked);
                Ok(front)
            }
            _ => self.confirm().await,
        }
    }

    fn scene(&mut self) -> Option<Scene> {
        let changes = self.device.as_mut().and_then(Device::changes)?;
        let scene = *changes.borrow();
        Some(scene)
    }

    /// Wait until the screen has changed because of the last input and stays
    /// still. Not every input changes it, so not longer than `latest`.
    async fn until_drawn(&mut self, latest: Instant) -> Result<(), Reason> {
        let first = self.input_at.map(|at| at + self.soonest());
        self.until_drawn_since(first, latest).await
    }

    async fn until_drawn_since(
        &mut self,
        first: Option<Instant>,
        latest: Instant,
    ) -> Result<(), Reason> {
        self.until_drawn_or(first, latest, |_| false).await
    }

    /// The same, or until `is_over`, which is asked every time it looks.
    async fn until_drawn_or(
        &mut self,
        first: Option<Instant>,
        latest: Instant,
        mut is_over: impl FnMut(&mut Self) -> bool,
    ) -> Result<(), Reason> {
        let calm = self.practice.calm.unwrap_or(DRAWN);
        let mut still: Option<(Scene, Instant)> = None;
        loop {
            let now = Instant::now();
            let drawn = self.scene().filter(|scene| {
                scene.is_still && first.is_some_and(|first| scene.changed >= Some(first))
            });
            still = drawn.map(|scene| match still {
                Some((before, since)) if before == scene => (scene, since),
                // Time already spent checking the foreground counts when the
                // live stream can date the end of this very change.
                _ => (
                    scene,
                    scene
                        .settled
                        .filter(|at| Some(*at) >= scene.changed && *at <= now)
                        .unwrap_or(now),
                ),
            });
            let left = latest.saturating_duration_since(now);
            if left.is_zero()
                || still.is_some_and(|(_, since)| now - since >= calm)
                || is_over(self)
            {
                return Ok(());
            }
            self.hold(left.min(NOTICE)).await?;
        }
    }

    /// A picture of what the last input did. It is taken early, but the screen is
    /// watched until `latest`, or until the picture is there. When it changes again
    /// by then, another picture is taken, once.
    async fn picture_of_result(
        &mut self,
        latest: Instant,
        front: Front,
    ) -> Result<(Shot, Option<Front>), Reason> {
        let unseen = self.look_after;
        let _ = self.until_drawn(latest).await;
        let first = self.picture(self.limits.read, Some(front)).await?;
        let _ = self
            .hold(latest.saturating_duration_since(Instant::now()))
            .await;
        let taken = self
            .reader
            .state
            .image
            .as_ref()
            .map(|image| image.picture.asked);
        let changed = self.scene().and_then(|scene| scene.changed);
        // However late: an earlier change may have come in time, and only the last
        // one is known.
        if changed < taken {
            return Ok(first);
        }
        // The first one shows an old screen, so it is not given out either way.
        self.unsee(unseen);
        self.until_drawn(Instant::now() + BEFORE_CAPTURE).await?;
        self.picture(self.limits.read, None).await
    }

    async fn aftermath(
        &mut self,
        expect: &Expect,
        before: Option<&Screen>,
        after: After,
    ) -> Result<Report, Reason> {
        // Everything is out, and whatever comes to the front now may be its effect.
        self.guard = None;
        let settle = after.is_shown();
        let sent = Instant::now();
        let front = if after == After::BeforeText && self.prepared_view.is_some() {
            // A heartbeat can still be reporting the pre-tap list while
            // the keyboard opens. Keep the original listener history too.
            let front = ask!(self, self.limits.call, ask_front()).map_err(Reason::Phone)?;
            self.saw(front.clone(), sent);
            front
        } else if after == After::Front
            && self.prepared_view.is_some()
            && self.monitored() == self.prepared_view
        {
            let front = ask!(self, self.limits.call, confirm_front()).map_err(Reason::Phone)?;
            // This request started after the last up, even on a live listener.
            self.row_lift = None;
            self.saw(front.clone(), sent);
            front
        } else {
            self.confirm().await?
        };
        let mut report = Report::new(Outcome::Sent, None);
        let mut pictured = None;
        let look = match after {
            After::Front | After::BeforeText => None,
            _ => self.read_settled(settle, false).await,
        };
        if let Some((screen, settled)) = look {
            report.change = match before {
                // A screen that never rests changes on its own.
                Some(_) if settled == Some(false) => Change::NotCompared,
                Some(before) if before.looks_like(&screen) => Change::Same,
                Some(_) => Change::Changed,
                None => Change::NotCompared,
            };
            report.settled = settled;
            if !screen.is_empty() {
                report.checked = Some(Basis::Tree);
            }
            report.screen = Some(screen);
        }
        if settle && report.checked.is_none() {
            let latest = sent + BEFORE_CAPTURE;
            // It only informs, so without it the input still counts as sent.
            if after == After::Drawn {
                let _ = self.until_drawn(latest).await;
            } else if let Ok((shot, front)) = self.picture_of_result(latest, front.clone()).await {
                report.capture = Some(shot);
                report.checked = Some(Basis::Capture);
                pictured = front;
            }
        }
        // The app may switch a moment after the input, so prefer the later look.
        let front = match &report.screen {
            Some(screen) if !matches!(screen.front, Front::Unclear(_)) => screen.front.clone(),
            _ => pictured.unwrap_or(front),
        };
        report.front_changed = match &front {
            Front::Unclear(_) | Front::Hidden => None,
            front => Some(!is_expected(front, expect)),
        };
        if report.front_changed != Some(false) {
            // The next input has to say that it means the new app.
            self.last_app = None;
        }
        report.front = Some(front);
        Ok(report)
    }

    // --- Touch ---

    pub(super) fn avoid(&self) -> Arc<OnceLock<Avoid>> {
        self.avoid.clone()
    }

    /// For [`Control::avoiding`](super::Control::avoiding).
    fn may_touch(&self, front: Option<&Expect>, way: &[Point]) -> Result<(), Reason> {
        self.avoid.get().map_or(Ok(()), |avoid| avoid(front, way))
    }

    /// Put a finger down, follow the path and lift it. Whatever goes wrong
    /// after it is down, it is lifted.
    async fn gesture(&mut self, expect: &Expect, path: &[(Point, Duration)]) -> Result<(), Reason> {
        let touch = |(i, &(point, pause)): (usize, &(Point, Duration))| match i {
            0 => (Touch::Down(point), pause),
            _ => (Touch::Move(point), pause),
        };
        let path: Vec<_> = path.iter().enumerate().map(touch).collect();
        self.follow_path(expect, &path, None, false).await
    }

    async fn send_tap(
        &mut self,
        expect: &Expect,
        aim: TapPoint,
        hold: Duration,
        watched: Option<&mut Watched>,
        in_row: bool,
    ) -> Result<(), Reason> {
        // A banner can be missing from the tree, with or without a listener.
        if matches!(aim, TapPoint::Direct(p) if p.y() < super::TOP_EDGE) {
            return Err(Reason::OffLimits);
        }
        self.follow_path(expect, &[(Touch::Down(aim.point()), hold)], watched, in_row)
            .await
    }

    fn before_down(&mut self) -> BeforeDown {
        let revision = self.device.as_ref().and_then(Device::front_revision);
        let legacy = if revision.is_none() {
            self.device
                .as_mut()
                .and_then(Device::fronts)
                .map(legacy_front)
        } else {
            None
        };
        BeforeDown { revision, legacy }
    }

    fn check_dispatch(
        &mut self,
        before: &BeforeDown,
        latest: Option<&super::FrontRevision>,
    ) -> Result<(), Reason> {
        let kind = match (before.revision.as_ref(), latest) {
            (Some(old), Some(now)) if old.source != now.source => StopKind::PointSource,
            (Some(old), Some(now)) if old.gaps != now.gaps => StopKind::Gap,
            (Some(old), Some(now)) if old.doubts != now.doubts => StopKind::Doubt,
            (Some(old), Some(now)) if now.different > old.observed => StopKind::Different,
            (Some(old), Some(now)) if old.epoch() != now.epoch() => StopKind::DispatchEpoch,
            (Some(_), Some(_)) => return Ok(()),
            (None, None) => match (
                &before.legacy,
                self.device.as_mut().and_then(Device::fronts),
            ) {
                (None, None) => return Ok(()),
                (Some(old), Some(now)) if same_front(old, &now) => return Ok(()),
                _ => StopKind::DispatchEpoch,
            },
            _ => StopKind::PointSource,
        };
        self.repeat_why.get_or_insert(super::RepeatWhy::View);
        Err(self.interrupted(kind))
    }

    fn check_down(&mut self, expect: &Expect, before: &BeforeDown) -> Result<(), Reason> {
        // Permission can return after this request has expired.
        self.go_on()?;
        // Arming or reading the first tree can bring the listener online.
        // Bind the already armed input to its generation before sending,
        // never to a later generation observed after the finger lifts.
        if self.trust_events
            && self.prepared_view.is_none()
            && let Some(view) = self.monitored()
        {
            self.judge(view.front.clone(), expect)?;
            self.prepared_view = Some(view);
        }
        // Check after the permit callback, before the first down. Never
        // interfere with lifting a finger already held on the screen.
        self.check_prepared_view()?;
        self.check_layout()?;
        self.check_cold()?;
        self.check_again()?;
        let latest = self.device.as_ref().and_then(Device::front_revision);
        if let Some(events) = &mut self.point_watch {
            events
                .update_point(latest.as_ref())
                .map_err(|kind| self.interrupted(kind))?;
        }
        if !self.touched && self.basis == Some(Basis::Capture) {
            self.check_picture_watch()?;
        }
        self.check_given(latest.as_ref())?;
        self.check_choice(latest.as_ref())?;
        // A stream first seen during permission cannot vouch for the point
        // selected before the callback.
        if self
            .choice_watch
            .as_ref()
            .is_some_and(|watch| watch.video.is_none())
            && self.device.as_mut().and_then(Device::changes).is_some()
        {
            return Err(Reason::Interrupted);
        }
        // Pin the counter even if the first process list is still in flight.
        // Keep checking it through permission and the next actual down.
        if self.pending_tap.is_some()
            || (self.trust_events && self.tracks.batch.is_some() && self.prepared_view.is_none())
        {
            self.track_tap_events(latest.as_ref())?;
        }
        self.check_dispatch(before, latest.as_ref())?;
        if let Some(revision) = latest
            && (revision.needs_first_list()
                || revision.unclear
                || revision
                    .last
                    .as_deref()
                    .is_some_and(|front| !is_expected(front, expect)))
            && !revision
                .after_end
                .as_ref()
                .and_then(|slot| slot.get())
                .is_some_and(|(asked, front)| {
                    asked.elapsed() <= self.limits.fresh && is_expected(front, expect)
                })
        {
            let kind = if revision.needs_first_list() {
                StopKind::FirstList
            } else if revision.unclear {
                StopKind::Unclear
            } else {
                StopKind::WrongFront
            };
            return Err(self.interrupted(kind));
        }
        Ok(())
    }

    /// Every finger that goes down does so here, one or several.
    async fn follow_path(
        &mut self,
        expect: &Expect,
        path: &[(Touch, Duration)],
        mut watched: Option<&mut Watched>,
        in_row: bool,
    ) -> Result<(), Reason> {
        self.stage = StopStage::PreDown;
        let mut last = path[0].0;
        // The callbacks below can outlast a listener or an entire app switch.
        // Retain the local evidence without holding a watch borrow across them.
        let before = self.before_down();
        self.at_last_down.clone_from(&before.revision);
        // The whole way of each finger.
        for finger in 0..last.places().len() {
            let places = path.iter().map(|(touch, _)| touch.places()[finger]);
            self.may_touch(Some(expect), &places.collect::<Vec<_>>())?;
        }
        let way = match self.prepared_direction.take() {
            Some(way) => way,
            None => self.recheck_direction(expect).await?,
        };
        last = last.on_phone(way);
        // A question started alongside arming could miss a silent lock
        // or switch. The permit callback must see the new answer, and
        // check_down still vetoes listener changes through dispatch.
        if std::mem::take(&mut self.verify_point) {
            self.stage = StopStage::FrontAfter;
            Box::pin(self.ask_for(expect)).await?;
            self.stage = StopStage::PreDown;
        }
        self.permitted()?;
        if self.keypad_contact.is_some() {
            Box::pin(self.verify_keypad_permit(expect, &before)).await?;
        }
        // A launch notification can start a scan. Without a managed
        // root check or after losing video, sample again after permission.
        let verify_launch = std::mem::take(&mut self.verify_launch);
        if verify_launch {
            Box::pin(self.verify_launch_permit(expect))
                .await
                .inspect_err(|_| {
                    self.skip(CalculatorSkip::Permit(super::PermitWhy::Launch));
                    self.tell_launch();
                })?;
        }
        Box::pin(self.follow_given_again(None)).await?;
        self.check_down(expect, &before)?;

        // select! may yield before polling either branch. Renew the permit only
        // if that actually happened, never when an in-flight touch wakes up.
        let deferred = AtomicBool::new(false);
        let mut started = None;
        let over = over(self.turn.clone(), self.closing.clone());
        let event = self.limits.event;
        let send = async {
            self.stage = StopStage::Down;
            if deferred.load(Ordering::Relaxed) {
                self.go_on()?;
                self.has_permit()?;
                if self.keypad_contact.is_some() {
                    Box::pin(self.verify_keypad_permit(expect, &before)).await?;
                }
                if verify_launch {
                    Box::pin(self.verify_launch_permit(expect))
                        .await
                        .inspect_err(|_| {
                            self.skip(CalculatorSkip::Permit(super::PermitWhy::Launch))
                        })?;
                }
                Box::pin(self.follow_given_again(None)).await?;
            }
            self.check_down(expect, &before)?;
            self.goes_out()?;
            let Some(device) = self.device.as_mut() else {
                return Err(Reason::Phone(Fault::Lost("not connected".into())));
            };
            // Permission and even the first poll can delay contact. Only
            // sample after both, before the final stop and deadline checks.
            if let Some(watch) = watched.as_deref_mut()
                && let Some(before) = watch.baseline.take()
            {
                let confirmed = self
                    .keypad_contact
                    .as_ref()
                    .and_then(|c| c.confirmed.map(|_| c.frame));
                watch.baseline = before.at_down(device, watch, confirmed);
            }
            // Read the closing watch before the last lock-free stop checks.
            if *self.closing.borrow() || self.turn.as_ref().is_some_and(|turn| turn.is_over()) {
                return Err(Reason::Interrupted);
            }
            if self.halt.is_set() {
                return Err(Reason::Halted);
            }
            let at = Instant::now();
            if !self.touched
                && self.basis == Some(Basis::Capture)
                && self
                    .named
                    .is_some_and(|p| at.duration_since(p.asked) > self.limits.seen)
            {
                return Err(Reason::MayBeCovered);
            }
            if at >= self.deadline {
                return Err(Reason::OutOfTime);
            }
            started = Some(at);
            self.mark_input();
            Ok(self.device.as_mut().unwrap().touch(last).await)
        };
        let first = {
            let mut dispatch = std::pin::pin!(async {
                tokio::select! {
                    biased;
                    () = over => Err(Reason::Phone(Fault::Slow)),
                    sent = timeout(event, send) => sent.unwrap_or(Ok(Err(Fault::Slow))),
                }
            });
            std::future::poll_fn(|cx| {
                let poll = dispatch.as_mut().poll(cx);
                deferred.store(true, Ordering::Relaxed);
                poll
            })
            .await
        };
        let Some(at) = started else {
            return first?.map_err(Reason::Phone);
        };
        // The stream was subscribed before permission. Attribute motion from
        // the time recorded immediately before dispatch, even if touch awaited
        // a reply. Keep watch locks out of the final deadline-to-touch path.
        if let Some(watch) = watched {
            if let Some(batch) = &mut self.batch_watch
                && batch.first == watch.down
            {
                batch.first = at;
            }
            watch.down = at;
            self.last_down.send_replace(Some(at));
        }
        self.invalidate_input(at);
        let mut result = first.and_then(|sent| {
            self.note(&sent);
            sent.map_err(Reason::Phone)
        });
        if result.is_ok() {
            result = self.hold(path[0].1).await;
        }
        for &(touch, pause) in &path[1..] {
            if result.is_err() {
                break;
            }
            last = touch.on_phone(way);
            result = ask!(self, self.limits.event, touch(last)).map_err(Reason::Phone);
            if result.is_ok() {
                result = self.hold(pause).await;
            }
        }
        let up = Event::Touch(last.lifted());
        let defer = in_row && result.is_ok();
        let lifted = self.let_go(|_| up, 1, defer).await;
        // A later up supersedes the previous one. Errors always use the
        // ordinary check and held-input retry path.
        self.row_lift = (defer && lifted.is_ok()).then_some(up);
        self.last_up = Some(Instant::now());
        self.last_input = self.last_up;
        result.and(lifted)
    }

    /// Wait, but not for a caller who left.
    async fn hold(&mut self, time: Duration) -> Result<(), Reason> {
        let until = Instant::now() + time;
        loop {
            self.still_wanted()?;
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            self.nap(left.min(Duration::from_millis(50))).await;
        }
    }

    /// Lifting twice does no harm, so unlike everything else it is tried again,
    /// and it is never given up because a caller left.
    async fn let_go(
        &mut self,
        event: impl Fn(usize) -> Event,
        count: usize,
        defer: bool,
    ) -> Result<(), Reason> {
        let mut result = Ok(());
        let pending = self.held.len();
        for i in 0..count {
            let mut up = false;
            for _ in 0..2 {
                match self.lift(event(i)).await {
                    Ok(()) => {
                        up = true;
                        break;
                    }
                    Err(fault) => result = Err(Reason::Phone(fault)),
                }
            }
            if !up {
                self.held.push(event(i));
            }
        }
        // Send all the ups before waiting, so a slow reply cannot prolong a chord.
        if (!defer || result.is_err())
            && self.held.len() - pending < count
            && let Err(fault) = self.check_release().await
        {
            self.held.truncate(pending);
            self.held.extend((0..count).map(event));
            result = Err(Reason::Phone(fault));
        }
        if self.held.len() > pending {
            self.lift_failures = 0;
            self.lift_at = Instant::now() + self.limits.retry_first;
        }
        // What changed while it was held is not yet what it did.
        self.input_at = self.input_at.map(|_| Instant::now());
        result
    }

    /// `found` is where the target is on a screen read just now.
    async fn tap(
        &mut self,
        mut tap: Tap,
        after: After,
        found: Option<(Screen, Mark)>,
        decision: Option<super::PictureDecision>,
    ) -> Result<Report, Reason> {
        let expect = self.expected(tap.expect.take())?;
        check_press(tap.press)?;
        if let Some(decision) = &decision {
            let picture = self.named.as_mut().ok_or(Reason::MayBeCovered)?;
            picture.asked = picture.asked.min(decision.delivered_at);
        }
        let original = decision.as_ref().and_then(|d| d.unused_watch).filter(|_| {
            tap.press == Press::Once
                && self.tracks.batch.is_none()
                && matches!(tap.target, Target::Point(_))
                && matches!(expect, Expect::App(_))
        });
        let mut proof = decision.as_ref().map(rotation::CanvasProof::new);
        let result = Box::pin(self.tap_attempt(&tap, &expect, after, found, proof.as_mut())).await;
        let (Some(old), Some(mut proof), Some(decision)) = (original, proof, decision) else {
            return result;
        };
        if !matches!(result, Err(Reason::Interrupted))
            || self.touched
            || !matches!(
                self.interruption,
                Some((
                    StopKind::PointApp
                        | StopKind::PictureWatch
                        | StopKind::DispatchEpoch
                        | StopKind::FrontEpochDeadline,
                    _
                ))
            )
        {
            return result;
        }
        // This is still the same job. Never reset its deadline, turn, halt,
        // delivery time, direction pin or any indication of dispatched input.
        self.reconcile_picture(&expect, old).await?;
        self.point_watch = None;
        self.prepared_direction = None;
        self.verify_point = false;
        self.basis = None;
        self.interruption = None;
        proof.restart(decision.original);
        match Box::pin(self.tap_attempt(&tap, &expect, after, None, Some(&mut proof))).await {
            Err(Reason::Moved | Reason::ScreenMoved) if !self.touched => {
                Err(self.interrupted(StopKind::CanvasChanged))
            }
            Err(Reason::Landscape | Reason::OrientationUnknown) if !self.touched => {
                Err(self.interrupted(StopKind::Direction))
            }
            result => result,
        }
    }

    async fn reconcile_picture(
        &mut self,
        expect: &Expect,
        old: super::PictureWatch,
    ) -> Result<(), Reason> {
        let picture = self.named.ok_or(Reason::MayBeCovered)?;
        if picture.watch != Some(old) {
            return Err(Reason::Interrupted);
        }
        let until = self.deadline.min(Instant::now() + self.limits.settle);
        let front = expected_front(expect);
        self.allowed(&front)?;
        let current = loop {
            self.go_on()?;
            if picture.asked.elapsed() > self.limits.seen {
                return Err(Reason::MayBeCovered);
            }
            let rev = self
                .device
                .as_ref()
                .and_then(Device::front_revision)
                .ok_or(Reason::Interrupted)?;
            let now = rev.picture_watch();
            if !now.single_repeat(old)
                || rev.last.as_deref() != Some(&front)
                || rev.unclear
                || rev.provisional
                || rev.needs_first_list()
                || self.protected_seen
            {
                return Err(Reason::Interrupted);
            }
            // The duplicate explains the first veto. Report a new veto
            // during reconciliation at the point where it actually occurs.
            self.interruption = None;
            self.stage = StopStage::FrontBefore;
            let settled = match self.device.as_mut().and_then(Device::fronts) {
                None => true,
                Some(news) => {
                    news.has_changed()
                        .map_err(|_| self.interrupted(StopKind::Gap))?;
                    let heard = news.borrow();
                    let Some(heard) = &*heard else {
                        return Err(self.interrupted(StopKind::FirstList));
                    };
                    self.judge(heard.front.clone(), expect)?;
                    heard.moving_since.is_none()
                }
            };
            if rev.screen.is_some() && settled {
                break now;
            }
            if Instant::now() >= until {
                return Err(self.interrupted(StopKind::FirstList));
            }
            self.hold(NOTICE).await?;
        };
        self.has_permit()?;
        self.ask_for(expect).await?;
        if self.picture_watch() != Some(current) {
            return Err(self.interrupted(StopKind::PictureWatch));
        }
        self.named = Some(rotation::Picture {
            watch: Some(current),
            ..picture
        });
        Ok(())
    }

    async fn tap_attempt(
        &mut self,
        tap: &Tap,
        expect: &Expect,
        after: After,
        found: Option<(Screen, Mark)>,
        proof: Option<&mut rotation::CanvasProof>,
    ) -> Result<Report, Reason> {
        self.stage = StopStage::FrontBefore;
        let canvas_only = proof.as_ref().is_some_and(|proof| proof.required);
        let (point, before) = match &tap.target {
            Target::Element(selector) => {
                let (screen, mark) = match found {
                    Some(found) => found,
                    None => self.locate(selector).await?,
                };
                (
                    TapPoint::Checked(target_point(&screen, mark)?),
                    Some(screen),
                )
            }
            Target::Point(point) => {
                if point.y() < super::TOP_EDGE {
                    return Err(Reason::OffLimits);
                }
                let before = match self.read_screen().await {
                    Err(
                        reason @ (Reason::Phone(Fault::Lost(_)) | Reason::NoScreen(Fault::Lost(_))),
                    ) => return Err(reason),
                    other => other.ok(),
                };
                (TapPoint::Direct(*point), before)
            }
        };
        let direct = matches!(point, TapPoint::Direct(_))
            && proof.is_some()
            && tap.press == Press::Once
            && self.tracks.batch.is_none()
            && self.named.is_some_and(|p| p.watch.is_some());
        let mut infer = direct && self.named.is_some_and(|p| p.way.is_none());
        let mut verify_canvas = None;
        if !infer {
            self.point_direction(before.as_ref()).await?;
        }
        if let Some(screen) = &before
            && proof.is_some()
        {
            self.judge(screen.front.clone(), expect)?;
        }
        self.uncovered(before.as_ref())?;
        if canvas_only && self.basis != Some(Basis::Capture) {
            return Err(Reason::Moved);
        }
        if matches!(point, TapPoint::Direct(_)) {
            let watched_app =
                direct && self.basis == Some(Basis::Capture) && matches!(expect, Expect::App(_));
            let tree = self
                .check_point_cover(expect, before.as_ref(), watched_app)
                .await?;
            infer |= watched_app
                && self.direction == Some(Orientation::Portrait)
                && tree.as_ref().is_none_or(|t| {
                    t.elements.is_empty() && (t.orientation.is_none() || t.size.is_none())
                });
            if infer
                || canvas_only
                || watched_app
                    && tree
                        .as_ref()
                        .is_none_or(|t| t.elements.is_empty() && t.size.is_none())
            {
                verify_canvas = Some(self.check_canvas(expect, tree.as_ref(), infer)?);
            } else if direct {
                // Even a previously static canvas can change while arming.
                verify_canvas = match self.check_canvas(expect, tree.as_ref(), false) {
                    Err(Reason::Interrupted) => return Err(Reason::Interrupted),
                    result => result.ok(),
                };
            }
        }
        self.stage = StopStage::Arm;
        self.get_ready(expect, tap.press, None, None).await?;
        if let Some(no_bounds) = verify_canvas {
            let proof = proof.ok_or(Reason::OrientationUnknown)?;
            Box::pin(self.confirm_canvas(expect, point.point(), proof, infer, no_bounds)).await?;
        }
        self.press_at(expect, point, tap.press, before.as_ref(), after, None)
            .await
    }

    fn check_choice(&mut self, revision: Option<&super::FrontRevision>) -> Result<(), Reason> {
        let Some(watch) = &mut self.choice_watch else {
            return Ok(());
        };
        let device = self.device.as_mut().ok_or(Reason::Interrupted)?;
        watch.events.update(revision)?;
        if let Some(old) = &watch.legacy
            && !device.fronts().is_some_and(|now| same_front(old, &now))
        {
            return Err(Reason::Interrupted);
        }
        if let Some(video) = &watch.video
            && (!matches!(video.has_changed(), Ok(false))
                || !device.changes().is_some_and(|now| video.same_channel(&now)))
        {
            return Err(Reason::Interrupted);
        }
        Ok(())
    }

    /// Close the gap between the final scan and asking for permission.
    fn choice_ready(&mut self) -> bool {
        let Some(watch) = &mut self.choice_watch else {
            return true;
        };
        if watch.video.is_some() {
            return true;
        }
        // If motion ended during the scan, verify the target once more on
        // the still screen. Even a moving stream can veto a later change.
        watch.video = self.device.as_mut().and_then(Device::changes);
        watch
            .video
            .as_ref()
            .is_none_or(|video| !video.borrow().is_still)
    }

    /// Tap what `pick` chooses on a screen read just now, or move it as a slider.
    async fn tap_read(&mut self, tap: TapRead, mut pick: Pick, act: Act) -> Result<Report, Reason> {
        self.is_settled()?;
        check_press(tap.press)?;
        let after = if act == Act::BeforeText {
            After::BeforeText
        } else {
            after_tap(tap.wait)
        };
        self.settle_screens();
        let seen = match &tap.seen {
            None => None,
            Some(id) => {
                let kept = self
                    .screens
                    .iter()
                    .find(|kept| kept.id == *id && kept.reader == tap.how.reader);
                let kept = kept.ok_or(Reason::OldMark)?;
                Some((kept.expect()?, kept.shows.clone(), kept.is_quick))
            }
        };
        let mut how = tap.how;
        if let Some((_, _, is_quick)) = seen {
            // With identifiers, less is withheld.
            how.quick &= is_quick;
        }
        let mut expect = tap.expect;
        self.keep_out = how.keep_out.clone();
        let mut previous = self.button.take().or_else(|| self.delivered_button());
        let mut check_map = None;
        // Do not replace the previous down's generation if an event arrived
        // between the batch continuity check and this step.
        let mut view = self
            .trust_events
            .then(|| self.prepared_view.clone().or_else(|| self.monitored()))
            .flatten();
        let mut again = None;
        let mut is_late = false;
        if self.trust_events
            && matches!(&expect, Some(Expect::App(app)) if app == crate::elements::CALCULATOR)
            && (std::mem::take(&mut self.reader.state.layouts.changed_result)
                || previous
                    .as_ref()
                    .is_some_and(|b| b.lost_result_view(&how, view.as_ref())))
        {
            return Err(Reason::Interrupted);
        }
        if let Some(view) = &view {
            self.may_show()?;
            if let Some(expected) = &expect {
                self.judge(view.front.clone(), expected)?;
            }
            self.still_wanted()?;
            if self.prepared_view.is_none() {
                self.prepare(Input::Touch).await?;
                self.prepared_view = Some(view.clone());
            }
            self.check_prepared_view()?;
            let from_map = previous
                .as_ref()
                .is_some_and(|button| self.calculator_map(button, &how));
            let mut unused = MapUnused::NotCurrent;
            if let Some(button) = &mut previous
                && let Some((point, place)) = self.repeat_point(button, &how, &mut pick)
                && let Front::App(app) = &view.front
            {
                let allow_clear = from_map
                    && matches!(tap.wait, Wait::Sent | Wait::Seen)
                    && self.tracks.batch.is_none()
                    && button.map_clear(Instant::now()).is_some();
                let expected = expect.clone().unwrap_or_else(|| Expect::App(app.clone()));
                let target = button.id.clone();
                let start = allow_clear.then(|| self.clear_start()).flatten();
                for retry in [false, true] {
                    let button = previous.as_mut().ok_or(Reason::Interrupted)?;
                    if retry {
                        self.go_on()?;
                        self.check_prepared_view()?;
                        button.id = None;
                        button.selected_at = None;
                        button.stationary = false;
                        if self.repeat_point(button, &how, &mut pick) != Some((point, place))
                            || button.id != target
                        {
                            return Err(Reason::Interrupted);
                        }
                    }
                    // A delivered result has already been compared with the
                    // original controls. On retry require a new picture after
                    // permission, inside a new selection's own 60 ms window.
                    let selected = if retry && button.is_result() {
                        Instant::now()
                    } else {
                        let is_ready = match from_map {
                            true => self.map_ready(button).await,
                            false => Ok(true),
                        };
                        if matches!(is_ready, Err(Reason::Interrupted))
                            && let Some(start) = &start
                            && self.may_look_again(start, &expected)
                        {
                            again = Some((start.clone(), expected));
                            break;
                        }
                        if !is_ready? {
                            if !retry && allow_clear && self.missed_clear_frame(button) {
                                continue;
                            }
                            unused = button.why_unused();
                            // Nothing speaks against a Clear, but without a
                            // later picture the places can be out of date.
                            if let Some(start) = &start
                                && self.is_only_late(button)
                                && self.may_look_again(start, &expected)
                            {
                                again = Some((start.clone(), expected));
                                is_late = true;
                            }
                            break;
                        }
                        button.selected_at.unwrap_or_else(Instant::now)
                    };
                    self.note_keys(&button.screen.tree);
                    if allow_clear {
                        self.number_area = pads::number_area(&button.screen.tree);
                    }
                    let way = self.pin_direction(button.screen.tree.screen.orientation)?;
                    let clear = if allow_clear {
                        let mut contact = button.map_clear(selected).ok_or(Reason::Interrupted)?;
                        // An identical picture cannot attest to logical bounds
                        // or a silent switch after the direct app sample.
                        contact.live |= retry;
                        Some(contact)
                    } else {
                        None
                    };
                    let renew = (clear.is_some()
                        && tap.wait == Wait::Seen
                        && !button.renewed
                        && button.is_result())
                    .then(|| self.clear_evidence(&mut button.screen.tree, None, None))
                    .flatten();
                    self.button = previous.take();
                    if let Some(contact) = clear {
                        let ready = self.prepare_clear(&expected, tap.press, way, contact);
                        let ready = Box::pin(ready).await;
                        // The same reasons as before this and after the
                        // permission, which nobody was asked for yet.
                        if matches!(ready, Err(Reason::Interrupted))
                            && let Some(start) = &start
                            && self.may_look_again(start, &expected)
                        {
                            again = Some((start.clone(), expected));
                            break;
                        }
                        ready?;
                    } else if let Some(report) = self
                        .ready_for_reading(&how, &expected, tap.press, None)
                        .await?
                    {
                        return Ok(report);
                    }
                    // Do not request a key frame or break the coverage that
                    // authorizes this contact.
                    let before = Box::pin(self.baseline(after, &view.front, point, None)).await;
                    self.basis = Some(Basis::Tree);
                    let report = self
                        .press_at(
                            &expected,
                            TapPoint::Direct(point),
                            tap.press,
                            None,
                            after,
                            before,
                        )
                        .await;
                    if !retry
                        && !self.touched
                        && matches!(report, Err(Reason::Interrupted))
                        && self.keypad_contact.as_ref().is_some_and(|c| {
                            c.clear && c.live && c.timed_out && c.stationary_since.is_none()
                        })
                    {
                        // No contact began. Discard all permission evidence,
                        // including the earlier frame and its deadline.
                        previous = self.button.take();
                        self.keypad_contact = None;
                        self.repeat_why = None;
                        continue;
                    }
                    if matches!(report, Err(Reason::Interrupted))
                        && let Some(start) = &start
                        && self.may_look_again(start, &expected)
                    {
                        again = Some((start.clone(), expected));
                        break;
                    }
                    let report = report?;
                    if report.change == Change::Changed
                        && let Some(clear) = renew
                    {
                        self.renew_clear(clear, &how);
                    }
                    if self.tracks.batch.is_none() && self.requires_direct() {
                        self.last_button = Some((how.reader.clone(), view.front.clone(), place));
                    }
                    return Ok(report);
                }
            }
            if from_map {
                let was_there = previous.is_some();
                // A reading after everything was asked for again stands for
                // itself, with its own places and the checks that follow. If
                // these keys were only late, all but the places has to agree.
                check_map = previous.filter(|_| again.is_none() || is_late);
                if was_there {
                    self.skip(CalculatorSkip::Map(MapTrace {
                        unused: Some(unused),
                        ..MapTrace::default()
                    }));
                }
            }
        }
        if let Some((start, expected)) = &again {
            view = Some(Box::pin(self.look_again(start, expected)).await?);
        }
        if pick.layout.is_some() {
            let device = self.device.as_mut().ok_or(Reason::Interrupted)?;
            let revision = device.front_revision();
            self.choice_watch = Some(ChoiceWatch {
                events: batch::TapEvents::new(revision.as_ref(), true),
                legacy: if revision.is_none() {
                    device.fronts().map(legacy_front)
                } else {
                    None
                },
                video: None,
            });
        }
        let primed = after == After::Change
            && self.tracks.batch.is_none()
            && matches!(&view, Some(v) if matches!(&v.front, Front::App(id) if id == crate::elements::CALCULATOR))
            && Box::pin(self.prime_clear()).await?;
        let rechecking = check_map.is_some();
        let late_map = check_map.as_ref().filter(|_| is_late);
        let number = late_map.and_then(|button| button.screen.number);
        let mut shown = match check_map {
            Some(button) => Box::pin(self.recheck_map(&button, &how, &mut expect, is_late)).await?,
            None => self.read_to_tap(&how, &mut expect).await?,
        };
        let expect = expect.ok_or(Reason::NoExpectedApp)?;
        if let Some((of, shows, _)) = seen {
            // Another app may say the same.
            self.judge(shown.front.clone(), &of)?;
            if let Some(previous) = &shows
                && previous.0 != shown.tree.screen.orientation
            {
                return self.turned_reading(&how, shown).await;
            }
            if shows != Some(shown.tree.shows())
                || pick
                    .layout
                    .is_some_and(|layout| layout != shown.tree.choice_layout())
            {
                return self.moved(&how, shown).await;
            }
        }
        self.pin_direction(shown.tree.screen.orientation)?;
        let says = shown.tree.says();
        let mut place = if let Some(key) = pick.key
            && act == Act::Press
            && tap.press == Press::Once
            && how.quick
            && self.practice.enabled()
            && self.versions_ready().await
        {
            self.practice.take(&shown.tree, key, &self.known_apps)
        } else {
            None
        };
        let hint = place.as_ref().and_then(practice::Place::hint);
        let mut picked = match choose(&mut pick, &shown.tree, hint) {
            Ok(picked) => picked,
            Err(reason) if self.keep_out.is_empty() => return Err(reason),
            // What it says about the choice comes from the reading.
            Err(_) => {
                let moved = self.moved(&how, shown).await?;
                let tree = moved.tree.as_ref();
                tree.map_or(Ok(()), |tree| choose(&mut pick, tree, None).map(drop))?;
                return Ok(moved);
            }
        };
        if picked.kind.is_field()
            && let Some((reader, app, point)) = &self.last_button
            && reader == &how.reader
            && app == &shown.front
            && picked
                .tap
                .is_some_and(|tap| tap.x == point.x && tap.y == point.y)
        {
            return Err(if picked.kind == tree::Kind::PasswordField {
                Reason::SecureField
            } else {
                Reason::ScreenMoved
            });
        }
        self.note_keys(&shown.tree);
        // The tap could still be on another number than the one that was read.
        let clear = act == Act::Press
            && self.trust_events
            && self.tracks.batch.is_none()
            && crate::elements::can_clear_once(&shown.tree, &picked);
        if clear {
            self.skip(CalculatorSkip::Ac(if rechecking {
                SkipReason::Recheck
            } else {
                SkipReason::NoResult
            }));
        }
        if act == Act::Press
            && self.tracks.batch.is_none()
            && crate::elements::calculator_clear(&shown.tree, &picked)
        {
            self.number_area = pads::number_area(&shown.tree);
            Box::pin(self.follow_given(&how, &shown.tree)).await?;
            if let Some(number) = number {
                Box::pin(self.follow_look(&how, &shown.tree, number)).await?;
            }
        }
        if clear
            && shown.monitored
            && view.is_some()
            && let Some(starting) = shown.starting.take()
            && let Some((scene, live)) = self.watched_still()
            && starting.same_channel(&live)
            && scene.changed.is_none()
            && scene
                .settled
                .is_some_and(|at| at >= shown.began && at <= shown.arrived)
        {
            // Only the first settle, never a move followed by a settle.
            // The reconciled listener covered the complete fresh scan.
            shown.changes = Some(starting);
        }
        let is_read_twice = match act {
            Act::Press if clear => false,
            Act::Press | Act::BeforeText => is_read_twice(&shown.tree, &picked, view.is_some()),
            Act::Slide(_) => false,
            Act::Focus => true,
        };
        if is_read_twice
            || !place
                .as_mut()
                .is_some_and(|p| p.target(&shown.tree, &picked))
        {
            place = None;
        }
        let mut readings = 1;
        let mut before = None;
        loop {
            if act == Act::Focus {
                self.stay_in(&expect);
                self.still_wanted()?;
                if self.may_go(&shown, readings) && readings > 1 {
                    return self.focus(&expect, &shown.tree, &picked).await;
                }
            }
            let aim = match act {
                Act::Focus => None,
                _ => Some(shown.tree.point_of(&picked)?),
            };
            let path = match act {
                Act::Slide(to) => Some(slide::path(&shown.tree, &picked, to)?),
                _ => None,
            };
            // Not for dragging a slider.
            let said = shown.said.take().filter(|_| path.is_none());
            // A picture can take longer than a scan. Never wait for it
            // after rechecking an amount or the wording of a prompt.
            let sample = aim.filter(|_| readings == 1 && act == Act::Press
                && (after == After::Change || after == After::Nothing
                    && matches!(&shown.front, Front::App(id) if id == crate::elements::CALCULATOR)));
            let opening =
                sample.is_some() && self.device.as_mut().and_then(Device::changes).is_none();
            if let Some(point) = sample
                && !opening
            {
                before = Box::pin(self.baseline(
                    after,
                    &shown.front,
                    point,
                    (!primed).then_some(shown.began),
                ))
                .await;
            }
            if aim.is_some()
                && let Some(report) = self
                    .ready_for_reading(&how, &expect, tap.press, said.as_ref())
                    .await?
            {
                return Ok(report);
            }
            if self.choice_watch.is_some() {
                let revision = self.device.as_ref().and_then(Device::front_revision);
                self.check_choice(revision.as_ref())?;
            }
            let is_last = readings == TAP_READINGS;
            // Without live video the screen can become covered while
            // arming. Only readings in this loop count, so the second
            // one always follows preparation, even for a learned button.
            if let Some(point) = aim
                && self.may_go(&shown, readings)
                && (readings > 1 || !is_read_twice)
                && self.choice_ready()
            {
                if readings > 1 {
                    Box::pin(self.follow_given_again(Some(&shown.tree))).await?;
                }
                self.basis = Some(Basis::Tree);
                if let Some(path) = path {
                    self.gesture(&expect, &path).await?;
                    return self.aftermath(&expect, None, after).await;
                }
                if let Some(place) = &place {
                    self.practice.prepare(place);
                }
                let candidate = if let Some(view) = view
                    && snapshot::reusable(&shown.tree, &picked)
                    && let Some(screen) =
                        self.remember_view(&how, &mut shown.tree, Some(view), shown.began)
                {
                    Some(snapshot::Button {
                        clear_only: false,
                        renewed: false,
                        stationary: false,
                        screen,
                        id: Some(picked.id.clone()),
                        selected_at: None,
                    })
                } else {
                    None
                };
                let aim = if self.trust_events || pick.layout.is_some() {
                    TapPoint::Direct(point)
                } else {
                    TapPoint::Checked(point)
                };
                let result = self
                    .press_at(&expect, aim, tap.press, None, after, before)
                    .await;
                self.button = candidate;
                if matches!(&result, Ok(report) if report.outcome == Outcome::Sent
                    && report.reason.is_none() && report.front_changed != Some(true))
                    && picked.kind == tree::Kind::Button
                    && let Some(point) = picked.tap
                    && self.tracks.batch.is_none()
                    && self.requires_direct()
                {
                    self.last_button = Some((how.reader.clone(), shown.front.clone(), point));
                }
                self.practice.calm = None;
                if let (Some(place), Ok(report)) = (place, &result)
                    && report.outcome == Outcome::Sent
                    && report.reason.is_none()
                    && report.front_changed != Some(true)
                    && report.change != Change::Same
                    && !self.protected_seen
                    && self.still_wanted().is_ok()
                    && let (Some(track), Some(lifted), Some(changes)) = (
                        self.track.clone(),
                        self.last_up,
                        self.device.as_mut().and_then(Device::changes),
                    )
                {
                    self.practice.finish(place, track, lifted, changes);
                }
                return result;
            }
            if is_last {
                return self.moved(&how, shown).await;
            }
            // Arming can open the stream. Only wait here if another
            // scan is already required, and never add a capture RPC.
            if let Some(point) = sample
                && opening
                && self
                    .device
                    .as_ref()
                    .is_some_and(|d| !matches!(d.tap_frame(), super::TapFrame::Unsupported))
            {
                before =
                    Box::pin(self.baseline(after, &shown.front, point, Some(shown.began))).await;
            }
            if let Some(before) = &mut before {
                before.before_rescan();
            }
            shown = self.read_to_tap(&how, &mut Some(expect.clone())).await?;
            // A turn can also move or hide the target. Do not let a batch
            // retry that as an ordinary change in the list.
            if shown.tree.screen.orientation != self.direction {
                return self.turned_reading(&how, shown).await;
            }
            if pick
                .layout
                .is_some_and(|layout| layout != shown.tree.choice_layout())
            {
                return self.moved(&how, shown).await;
            }
            // The same name in the same place may be a button of another dialog.
            // Compare again using the ordinary selector.
            if place.as_ref().is_some_and(|p| !p.matches(&shown.tree)) {
                place = None;
            }
            let now = choose(&mut pick, &shown.tree, None).ok();
            let now = now.filter(|now| shown.tree.says() == says && now.is_still(&picked));
            let Some(now) = now else {
                return self.moved(&how, shown).await;
            };
            // A slider may have moved.
            picked = now;
            readings += 1;
        }
    }

    /// Only asks for it. Nothing tells whether the focus is there now. What is off limits, or
    /// not on the screen, is not shown either.
    async fn focus(
        &mut self,
        expect: &Expect,
        tree: &Tree,
        element: &tree::Element,
    ) -> Result<Report, Reason> {
        let point = tree.place_of(element, false)?;
        self.may_touch(Some(expect), &[point])?;
        let handle = element.handle.clone();
        let handle = handle.ok_or(Reason::Phone(Fault::Unsupported))?;
        self.recheck_direction(expect).await?;
        self.permitted()?;
        self.basis = Some(Basis::Tree);
        self.may_send();
        let asked = ask!(self, self.limits.open, focus(&handle));
        // A refusal means that nothing happened.
        if !matches!(asked, Err(Fault::Failed(_) | Fault::Unsupported)) {
            self.begin_input();
        }
        asked.map_err(Reason::Phone)?;
        self.aftermath(expect, None, After::Front).await
    }

    async fn turned_reading(&mut self, how: &Read, shown: Shown) -> Result<Report, Reason> {
        let reason = Orientation::for_input(shown.tree.screen.orientation)
            .err()
            .unwrap_or(Reason::Landscape);
        let mut report = self.moved(how, shown).await?;
        report.reason = Some(reason);
        Ok(report)
    }

    /// The caller can choose again from what is there now.
    async fn moved(&mut self, how: &Read, shown: Shown) -> Result<Report, Reason> {
        let began = shown.began;
        let first = Glance {
            tree: shown.tree,
            quick: None,
            front: Some(shown.front),
            is_sure: self.keep_out.is_empty(),
            ended: None,
        };
        let shown = self.read_shown(how.clone(), Some(first), None).await;
        let (tree, front) = shown.map_err(unread_to_tap)?;
        self.keep(&tree, front, how, began);
        Ok(Report {
            tree: Some(tree),
            ..Report::new(Outcome::NotSent, Some(Reason::Moved))
        })
    }

    /// Keeps only what its reader got to know, and not too much of it.
    fn settle_screens(&mut self) {
        let mut counts: HashMap<String, usize> = HashMap::new();
        self.screens.retain(|known| {
            let count = counts.entry(known.reader.clone()).or_default();
            let stays = known.told.is_set() && *count < SCREENS_KEPT;
            *count += usize::from(stays);
            stays
        });
        // Only one was added since the last time.
        if self.screens.len() > MOST_SCREENS {
            // The oldest of the one who has the most.
            let most = counts.iter().max_by_key(|(_, count)| **count);
            let is_theirs = |known: &Known| most.is_some_and(|(most, _)| known.reader == *most);
            if let Some(oldest) = self.screens.iter().rposition(is_theirs) {
                self.screens.remove(oldest);
            }
        }
    }

    fn keep(&mut self, tree: &Tree, front: Option<Front>, how: &Read, began: Instant) {
        self.settle_screens();
        self.screens
            .retain(|known| !how.gone.contains(&known.reader));
        // A warning can be shown, but its screen ID must never authorize input.
        if !tree.has_ended() {
            return;
        }
        if how.reader.is_empty() {
            // Nobody stands in between who could keep it back.
            tree.told.set();
        }
        self.screens.push_front(Known {
            id: tree.screen_id.clone(),
            reader: how.reader.clone(),
            told: tree.told.clone(),
            front,
            shows: Some(tree.shows()),
            holds: tree.holds(),
            says: tree.says(),
            began,
            is_quick: tree.is_quick(),
            is_used: false,
            cursor: tree.cursor(),
        });
    }

    /// Read a screen that is good enough to tap on. Without `expect`, the app that is
    /// in front is the one.
    async fn read_to_tap(
        &mut self,
        how: &Read,
        expect: &mut Option<Expect>,
    ) -> Result<Shown, Reason> {
        self.read_for_tap(how, expect, None).await
    }

    async fn read_for_tap(
        &mut self,
        how: &Read,
        expect: &mut Option<Expect>,
        opening: Option<&mut batch::TapEvents>,
    ) -> Result<Shown, Reason> {
        let changes = self.device.as_mut().and_then(Device::changes);
        let starting = changes
            .as_ref()
            .filter(|c| *c.borrow() == Scene::default())
            .cloned();
        let changes = changes.filter(|changes| changes.borrow().is_still);
        // Arming can start the stream or let it settle. Keep the first
        // still reading's receiver through every later scan and finger down.
        if let Some(watch) = &mut self.choice_watch
            && watch.video.is_none()
        {
            watch.video.clone_from(&changes);
        }
        let began = Instant::now();
        let read = self
            .read_tree(how.clone(), opening.zip(expect.as_ref()))
            .await;
        let (tree, observation) = read.map_err(unread_to_tap)?;
        let mut shown = self.fit_to_tap(
            (tree, observation.front, observation.said),
            (began, changes),
            expect,
        )?;
        shown.monitored = observation.unchanged && shown.tree.is_known_screen();
        shown.starting = starting;
        Ok(shown)
    }

    fn fit_to_tap(
        &mut self,
        (tree, front, said): (Tree, Option<Front>, Option<told::Said>),
        (began, changes): (Instant, Option<Changes>),
        expect: &mut Option<Expect>,
    ) -> Result<Shown, Reason> {
        // A partial dump can also be missing elements or the app root.
        // Neither condition may turn a failed stop into a retryable miss.
        if !tree.has_ended() {
            return Err(unread_to_tap(Unread::CleanupUnconfirmed));
        }
        let arrived = Instant::now();
        // Otherwise nobody knows what was read.
        let front = front.ok_or(Reason::Moved)?;
        if let (None, Front::App(app)) = (&expect, &front) {
            *expect = Some(Expect::App(app.clone()));
        }
        let expect = expect.as_ref().ok_or(Reason::NoExpectedApp)?;
        self.judge(front.clone(), expect)?;
        if matches!(expect, Expect::App(_)) && !tree.is_of_an_app() {
            return Err(Reason::CoveredBySystem);
        }
        self.lacks_ids = tree.missing == ["identifier"];
        if !tree.complete {
            return Err(Reason::Incomplete);
        }
        Ok(Shown {
            monitored: false,
            starting: None,
            tree,
            front,
            began,
            arrived,
            changes,
            said,
        })
    }

    /// Whether the screen surely is what the last of this many readings showed.
    fn may_go(&mut self, shown: &Shown, readings: u32) -> bool {
        if shown.monitored
            && self.prepared_view.is_some()
            && self.device.as_mut().and_then(Device::changes).is_none()
            && !self.is_flickering()
            && self.monitored() == self.prepared_view
        {
            return true;
        }
        match self.since(shown) {
            Since::Same => true,
            // Two readings said the same.
            Since::Unknown => readings > 1,
            // Every reading had a change in it, so something keeps moving.
            Since::Changed(at) => readings == TAP_READINGS && at < shown.arrived,
        }
    }

    fn since(&mut self, shown: &Shown) -> Since {
        // It may be another stream by now.
        let now = self.scene().unwrap_or_default();
        if let Some(at) = now.changed.filter(|at| *at > shown.began) {
            return Since::Changed(at);
        }
        match &shown.changes {
            Some(changes) if changes.has_changed().is_ok() && now.is_still => Since::Same,
            _ => Since::Unknown,
        }
    }

    /// The stream may miss a turn. Open the service in parallel, but ask
    /// for the direction only once the phone is ready for a touch.
    async fn arm_and_turn(
        &mut self,
        expect: &Expect,
        press: Press,
        said: Option<&told::Said>,
        launch: Option<Instant>,
    ) -> Result<Option<Reason>, Reason> {
        let (send, ready) = oneshot::channel();
        let asking = self
            .device
            .as_mut()
            .ok_or(Reason::OrientationUnknown)?
            .ask_orientation(ready);
        let prepare = async {
            self.get_ready(expect, press, said, launch).await?;
            let _ = send.send(());
            Ok::<_, Reason>(())
        };
        let (_, answer) = tokio::try_join!(prepare, async { Ok(asking.await) })?;
        self.go_on()?;
        let way = match self.pin_direction(answer) {
            Ok(way) => way,
            Err(reason) => return Ok(Some(reason)),
        };
        self.prepared_direction = Some(way);
        Ok(None)
    }

    async fn ready_for_reading(
        &mut self,
        how: &Read,
        expect: &Expect,
        press: Press,
        said: Option<&told::Said>,
    ) -> Result<Option<Report>, Reason> {
        let Some(reason) = self.arm_and_turn(expect, press, said, None).await? else {
            // The direct answer closing a monitored field scan must still
            // be fresh after the direction check.
            if !how.quick
                && self.prepared_view.is_some()
                && self
                    .front
                    .as_ref()
                    .is_none_or(|(_, asked)| asked.elapsed() > self.limits.fresh)
            {
                self.ask_for(expect).await?;
            }
            return Ok(None);
        };
        // Keep the refusal even if the screen turns back or cannot be read.
        // In particular, a batch must not retry this step as a moving target.
        if self.touched {
            return Err(reason);
        }
        let mut report = Report::new(Outcome::NotSent, Some(reason));
        if let Ok(shown) = self.read_to_tap(how, &mut Some(expect.clone())).await
            && let Ok(fresh) = self.moved(how, shown).await
        {
            report.tree = fresh.tree;
        }
        Ok(Some(report))
    }

    fn check_prepared_view(&mut self) -> Result<(), Reason> {
        if self.prepared_view.is_some() && self.monitored() != self.prepared_view {
            self.repeat_why.get_or_insert(super::RepeatWhy::View);
            return Err(self.interrupted(StopKind::PreparedView));
        }
        if let Some(button) = self.button.take() {
            if !self.can_repeat(&button) {
                let why = self.why_not_repeated(&button.screen);
                self.repeat_why.get_or_insert(why);
                self.skip(CalculatorSkip::Repeat(why));
                return Err(Reason::Interrupted);
            }
            self.button = Some(button);
        }
        Ok(())
    }

    /// The last thing before a tap: the phone takes touches and the app is in front.
    /// `said` is from a reading that ended just now and has the place of the tap, or is the
    /// screen to swipe on.
    async fn get_ready(
        &mut self,
        expect: &Expect,
        press: Press,
        said: Option<&told::Said>,
        launch: Option<Instant>,
    ) -> Result<(), Reason> {
        if self.prepared_view.is_some() {
            self.check_prepared_view()?;
        } else if self.basis == Some(Basis::Capture)
            && self.tracks.batch.is_none()
            && (self.reader.managed || !self.keep_out.is_empty() || self.front_source().is_some())
        {
            // For managed pictures, protected apps and live listeners,
            // keep the cold preflight but move the ordinary point check
            // past arming instead of adding another round trip.
            self.arm(expect, Input::Touch).await?;
            self.verify_point = true;
        } else if self.cold.is_some() && self.armed_at.is_some() {
            // It is ready since the launch, and the app is asked for once
            // more after permission. Only the listener is still behind.
            self.prepare(Input::Touch).await?;
        } else {
            let is_ready = match said {
                Some(said) => self.arm_after(said, expect).await?,
                None => false,
            };
            if !is_ready {
                Box::pin(self.arm_touch_until(expect, launch)).await?;
            }
        }
        self.stay_in(expect);
        if press == Press::Twice {
            self.calm(expect).await?;
        }
        self.still_wanted()
    }

    /// The end of every tap, right after [`Self::get_ready`].
    async fn press_at(
        &mut self,
        expect: &Expect,
        aim: TapPoint,
        press: Press,
        before: Option<&Screen>,
        after: After,
        baseline: Option<seen::Baseline>,
    ) -> Result<Report, Reason> {
        if let Some(track) = &self.track {
            track.begin(Some(expect), Some(aim.point()));
        }
        let mut watched = self.watch(before);
        watched.baseline = baseline.filter(|frame| frame.covers(&watched));
        let hold = match press {
            Press::Long(time) => time,
            Press::Once | Press::Twice => self.limits.tap_hold,
        };
        self.send_tap(expect, aim, hold, Some(&mut watched), false)
            .await?;
        if press == Press::Twice {
            self.may_tap_again(expect, &watched).await?;
            self.send_tap(expect, aim, hold, None, false).await?;
        }
        let after = if after == After::Once
            && self.prepared_view.is_some()
            && self.tracks.batch.is_some()
        {
            After::Front
        } else {
            after
        };
        let mut report = if matches!(after, After::Nothing | After::Change) {
            self.follow_alone(watched, after).await?
        } else {
            self.follow(watched, None);
            self.aftermath(expect, before, after).await?
        };
        // A quick answer may already be available. Do not wait for one or guess
        // why the app changed.
        if report.outcome == Outcome::Sent && matches!(expect, Expect::App(_)) {
            let answer = self.checking.as_ref().map(|(.., answer)| answer.borrow());
            let front = report
                .front
                .as_ref()
                .or_else(|| answer.as_deref()?.as_ref()?.as_ref().ok());
            if let Some(front @ Front::App(_)) = front
                && !is_expected(front, expect)
            {
                self.last_app = None;
                report.front = Some(front.clone());
                report.front_changed = Some(true);
                report.reason.get_or_insert(Reason::OtherApp);
            }
        }
        Ok(report)
    }

    /// Find one element on a screen read just now.
    async fn locate(&mut self, selector: &Selector) -> Result<(Screen, Mark), Reason> {
        if selector.is_blank() && selector.within.is_none() {
            return Err(Reason::BlankSelector);
        }
        let Some(mark) = selector.mark else {
            let screen = self.read_screen().await?;
            let mark = pick(&screen, selector)?;
            return Ok((screen, mark));
        };
        // A mark names an element of the newest screen. Read again and make sure
        // that the same thing is still in the same place.
        let old = self
            .reader
            .state
            .latest
            .as_ref()
            .filter(|latest| latest.find(selector) == [mark])
            .and_then(|latest| latest.element(mark))
            .cloned()
            .ok_or(Reason::OldMark)?;
        let screen = self.read_screen().await?;
        let mut same = screen.visible().filter(|(_, e)| is_same(e, &old));
        match (same.next(), same.next()) {
            (Some((mark, _)), None) => Ok((screen.clone(), mark)),
            _ => Err(Reason::Moved),
        }
    }

    async fn scroll(&mut self, scroll: Scroll, after: After) -> Result<Report, Reason> {
        let expect = self.expected(scroll.expect)?;
        check_scroll(scroll.until.as_ref(), scroll.max_steps)?;
        let max_steps = match scroll.until {
            Some(_) => scroll.max_steps,
            None => 1,
        };
        let mut before = match (self.read_screen().await, &scroll.until) {
            (Ok(screen), _) => Some(screen),
            (Err(reason), Some(_)) => return Err(reason),
            (Err(_), None) => None,
        };
        self.point_direction(before.as_ref()).await?;
        if let (Some(screen), Some(wanted)) = (&before, &scroll.until)
            && let Some(mark) = first_in_view(screen, wanted)
        {
            // Already there, so nothing has to move.
            let mut report = Report::new(Outcome::NotSent, None);
            report.front = Some(screen.front.clone());
            report.scrolled = Some(Scrolled {
                steps: 0,
                found: Some(mark),
            });
            report.screen = before;
            return Ok(report);
        }
        let mut steps = 0;
        let mut unmoved = 0;
        loop {
            let swiped = self
                .swipe(&expect, scroll.direction, before.as_ref(), after)
                .await;
            let mut report = match swiped {
                Ok(report) => report,
                Err(reason) if self.touched => {
                    let mut report = Report::new(Outcome::Unknown, Some(self.why(reason)));
                    report.scrolled = Some(Scrolled { steps, found: None });
                    return Ok(report);
                }
                Err(reason) => return Err(reason),
            };
            steps += 1;
            let mut scrolled = Scrolled { steps, found: None };
            let Some(wanted) = &scroll.until else {
                report.scrolled = Some(scrolled);
                return Ok(report);
            };
            let Some(screen) = &report.screen else {
                report.outcome = Outcome::Unknown;
                report.reason = Some(Reason::NoScreen(Fault::Slow));
                report.scrolled = Some(scrolled);
                return Ok(report);
            };
            scrolled.found = first_in_view(screen, wanted);
            // One swipe can get lost, so only two without movement mean the end.
            unmoved = if report.change == Change::Same {
                unmoved + 1
            } else {
                0
            };
            let left = report.front_changed == Some(true) || self.halt.is_set();
            if scrolled.found.is_some() || steps == max_steps || unmoved == 2 || left {
                if scrolled.found.is_none() {
                    report.reason = Some(if self.halt.is_set() {
                        Reason::Halted
                    } else {
                        Reason::NotFound {
                            on_screen: candidates(screen),
                        }
                    });
                }
                report.scrolled = Some(scrolled);
                return Ok(report);
            }
            before = report.screen;
        }
    }

    async fn swipe(
        &mut self,
        expect: &Expect,
        direction: Direction,
        before: Option<&Screen>,
        after: After,
    ) -> Result<Report, Reason> {
        self.uncovered(before)?;
        self.arm_touch(expect).await?;
        self.stay_in(expect);
        self.swipe_once(expect, direction).await?;
        self.aftermath(expect, before, after).await
    }

    /// iOS takes such a finger and opens something over the app. The app from before still
    /// counts as in front then, so nobody could keep out of what that shows.
    fn not_from_an_edge(&self, edge: Option<Reason>) -> Result<(), Reason> {
        match edge {
            Some(reason) if !self.keep_out.is_empty() => Err(reason),
            _ => Ok(()),
        }
    }

    async fn drag(&mut self, swipe: Swipe, after: After) -> Result<Report, Reason> {
        let expect = self.expected(swipe.expect.clone())?;
        let path = path_of(&swipe)?;
        self.not_from_an_edge(swipe.begins_at_an_edge())?;
        let before = self.read_screen().await.ok();
        self.point_direction(before.as_ref()).await?;
        self.uncovered(before.as_ref())?;
        self.arm_touch(&expect).await?;
        self.stay_in(&expect);
        self.gesture(&expect, &path).await?;
        self.aftermath(&expect, before.as_ref(), after).await
    }

    async fn move_fingers(&mut self, gesture: Gesture, after: After) -> Result<Report, Reason> {
        let expect = self.expected(gesture.expect.clone())?;
        // Refused before the phone is asked for anything.
        paths_of(&gesture, TALL)?;
        self.not_from_an_edge(gesture.begins_at_an_edge())?;
        let before = self.read_screen().await.ok();
        let way = self.point_direction(before.as_ref()).await?;
        let shape = before
            .as_ref()
            .map(|screen| screen.size.1 / screen.size.0)
            .or_else(|| self.named.and_then(|named| named.aspect))
            .unwrap_or(if way.is_landscape() { 1.0 / TALL } else { TALL });
        let path = paths_of(&gesture, shape)?;
        self.uncovered(before.as_ref())?;
        self.arm_touch(&expect).await?;
        self.stay_in(&expect);
        self.follow_path(&expect, &path, None, false).await?;
        self.aftermath(&expect, before.as_ref(), after).await
    }

    // --- Keys and buttons ---

    async fn press_key(&mut self, press: KeyPress, after: After) -> Result<Report, Reason> {
        let written = self.written.take();
        let stroke = match press.key {
            Key::Button(Button::Home) => return self.leave(Leave::Home).await,
            Key::Button(Button::Lock) => return self.leave(Leave::Lock).await,
            Key::Button(button) => {
                let expect = self.expected(press.expect)?;
                self.arm(&expect, Input::Buttons).await?;
                self.check_front(&expect).await?;
                self.push(button, self.limits.button_hold).await?;
                return self.aftermath(&expect, None, After::Front).await;
            }
            key => stroke_of(key).ok_or(Reason::MayBeCovered)?,
        };
        let expect = self.expected(press.expect)?;
        let result = async {
            let before = self.read_screen().await.ok();
            self.uncovered(before.as_ref())?;
            self.point_direction(before.as_ref()).await?;
            if let (Key::Return, Some(written)) = (press.key, &written) {
                self.still_holds(written).await?;
            }
            let known = self.arm_keys(&expect).await?;
            self.press_all(&expect, &[stroke], Some(known)).await?;
            if after.is_shown() {
                self.show_keyboard().await;
            }
            self.aftermath(&expect, before.as_ref(), after).await
        }
        .await;
        self.after_text(&result, false).await;
        result
    }

    async fn go(&mut self, go: Go) -> Result<Report, Reason> {
        match go {
            Go::Home => self.leave(Leave::Home).await,
            Go::Recents => self.leave(Leave::Recents).await,
            Go::Back => self.back().await,
        }
    }

    /// The app switcher shows other apps, also those to keep out of.
    fn may_show(&self) -> Result<(), Reason> {
        if self.switcher.is_some() && (self.hides_switcher || !self.keep_out.is_empty()) {
            Err(Reason::AppSwitcher)
        } else {
            Ok(())
        }
    }

    async fn before_this(&mut self) -> Result<Option<String>, Reason> {
        Ok(match self.confirm().await? {
            Front::App(_) => self.earlier.clone(),
            _ => self.last_seen.clone(),
        })
    }

    /// Opening the app needs no touch, so it cannot hit anything that covers it.
    async fn back(&mut self) -> Result<Report, Reason> {
        let app = match self.agreed.take() {
            Some(app) => Some(app),
            None => self.before_this().await?,
        };
        let app = app.ok_or(Reason::NoEarlierApp)?;
        let app = Launch {
            app,
            ..Launch::default()
        };
        let mut report = self.open(app, None, None).await?;
        report.front_changed = report.front.as_ref().and_then(|front| match front {
            Front::Hidden | Front::Unclear(_) => None,
            _ => Some(true),
        });
        Ok(report)
    }

    /// Press a button that leaves whatever is in front. On a locked phone, it
    /// would wake it.
    async fn leave(&mut self, how: Leave) -> Result<Report, Reason> {
        // Doing it again does no harm, so nobody has to look first.
        if !self.held.is_empty() {
            return Err(Reason::StillDown);
        }
        let locked = || Reason::WrongApp {
            expected: Expect::Home,
            actual: Front::Locked,
        };
        let not_locked = |front| match front {
            Front::Locked => Err(locked()),
            front => Ok(front),
        };
        // Getting ready shows on the phone, so do not do it for nothing.
        let was_open = self.front.as_ref().is_some_and(|(front, asked)| {
            *front != Front::Locked && asked.elapsed() <= self.limits.seen
        });
        let home = how == Leave::Home && self.reached.is_none();
        if self.armed_at.is_none() && !was_open {
            if home {
                if ask!(self, self.limits.call, ask_lock()).map_err(Reason::Phone)? {
                    return Err(locked());
                }
            } else {
                not_locked(self.confirm().await?)?;
            }
        }
        self.still_wanted()?;
        self.prepare(Input::Buttons).await?;
        if home {
            self.wait_for_transition(None, Instant::now() + self.limits.settle, None)
                .await?;
        }
        let asked = Instant::now();
        // Home needs the old app only for Back and the switcher retry.
        // Check the lock independently even when the monitor is current.
        let watched = home.then(|| self.monitored_screen()).flatten();
        let before = if let Some(view) = &watched {
            self.saw(view.front.clone(), asked);
            view.front.clone()
        } else {
            not_locked(self.confirm().await?)?
        };
        if asked.elapsed() > self.limits.fresh {
            return Err(Reason::TooSlow);
        }
        self.go_on()?;
        let hold = self.limits.button_hold;
        let front = match how {
            Leave::Recents => return self.recents().await,
            Leave::Home => {
                let revision = self.device.as_ref().and_then(Device::front_revision);
                let events = batch::TapEvents::before_launch(
                    revision.as_ref(),
                    watched.as_ref().map(|v| v.front.clone()),
                );
                self.push_home(hold, watched.as_ref()).await?;
                let unchanged_home = home
                    && before == Front::Home
                    && watched.is_some()
                    && self.monitored_screen() == watched;
                let arrived = home
                    && (before != Front::Home || watched.is_some())
                    && !unchanged_home
                    && self
                        .wait_for_transition(
                            Some(&before),
                            Instant::now() + self.limits.settle,
                            self.last_input.map(|at| (&events, &Expect::Home, at)),
                        )
                        .await?;
                let front = if arrived || unchanged_home {
                    self.saw(Front::Home, Instant::now());
                    Front::Home
                } else {
                    self.arrive(&Front::Home, HOME_AGAIN).await?
                };
                if front == before && front != Front::Home && front != Front::Hidden {
                    // The first press only closed the app switcher.
                    self.push_home(hold, None).await?;
                    self.arrive(&Front::Home, self.limits.settle).await?
                } else if matches!(front, Front::Home | Front::Hidden) {
                    front
                } else {
                    self.arrive(&Front::Home, self.limits.settle).await?
                }
            }
            Leave::Lock => {
                self.push(Button::Lock, hold).await?;
                let front = self.arrive(&Front::Locked, self.limits.settle).await?;
                self.release().await;
                front
            }
        };
        self.last_app = None;
        if matches!(front, Front::Home | Front::Locked) {
            self.switcher = None;
        }
        let mut report = Report::new(Outcome::Sent, None);
        if matches!(front, Front::Hidden | Front::Unclear(_)) {
            report.reason = Some(Reason::AppNotChecked);
        } else {
            let wanted = if how == Leave::Lock {
                Front::Locked
            } else {
                Front::Home
            };
            report.front_changed = Some(front != wanted);
            report.reason = (front != wanted).then_some(Reason::NotMoved);
        }
        report.front = Some(front);
        Ok(report)
    }

    /// Not as the second half of a double press.
    async fn push_home(
        &mut self,
        time: Duration,
        watched: Option<&snapshot::View>,
    ) -> Result<(), Reason> {
        if let Some(up) = self.home_up {
            self.hold(HOME_APART.saturating_sub(up.elapsed())).await?;
        }
        let before = self.before_down();
        self.permitted()?;
        // A heartbeat can still name the old app after a lock. Check
        // independently after arming, spacing and permission, also on retry.
        let asked = Instant::now();
        if ask!(self, self.limits.call, ask_lock()).map_err(Reason::Phone)? {
            return Err(Reason::WrongApp {
                expected: Expect::Home,
                actual: Front::Locked,
            });
        }
        self.go_on()?;
        if asked.elapsed() > self.limits.fresh {
            return Err(Reason::TooSlow);
        }
        let latest = self.device.as_ref().and_then(Device::front_revision);
        self.check_dispatch(&before, latest.as_ref())?;
        if watched.is_some() && self.monitored_screen().as_ref() != watched {
            return Err(Reason::Interrupted);
        }
        self.push_permitted(Button::Home, time).await
    }

    async fn recents(&mut self) -> Result<Report, Reason> {
        let watched = self.watch(None);
        let before = (self.switcher.clone(), self.hides_switcher);
        // Opened again, it is the same one.
        self.hides_switcher =
            !self.keep_out.is_empty() || self.switcher.is_some() && self.hides_switcher;
        self.switcher = self.front.as_ref().map(|(front, _)| front.clone());
        let first = self.push_home(DOUBLE_PRESS_HOLD, None).await;
        // Once anything may have gone out, it counts as open.
        if first.is_err() && !self.touched {
            (self.switcher, self.hides_switcher) = before;
        }
        first?;
        self.hold(DOUBLE_PRESS_GAP).await?;
        self.push(Button::Home, DOUBLE_PRESS_HOLD).await?;
        self.last_app = None;
        let mut report = Report::new(Outcome::Sent, None);
        report.change = self.changed_since(&watched).await;
        report.checked = (report.change != Change::NotCompared).then_some(Basis::Stream);
        report.front = Some(self.confirm().await?);
        Ok(report)
    }

    /// Ask until this is in front, or for long enough.
    async fn arrive(&mut self, wanted: &Front, wait: Duration) -> Result<Front, Reason> {
        let until = Instant::now() + wait;
        loop {
            let front = self.confirm().await?;
            if front == *wanted || front == Front::Hidden || Instant::now() >= until {
                return Ok(front);
            }
            self.hold(POLL).await?;
        }
    }

    /// Whether the screen changes soon after an input.
    async fn changed_since(&mut self, watched: &Watched) -> Change {
        let Some(mut changes) = watched.changes.clone().filter(|_| watched.is_clear) else {
            return Change::NotCompared;
        };
        let first = watched.down + self.soonest();
        let change = changes.wait_for(|scene| scene.changed.is_some_and(|at| at >= first));
        match timeout(self.limits.change, change).await {
            Ok(Ok(_)) => Change::Changed,
            Ok(Err(_)) => Change::NotCompared,
            Err(_) => Change::Same,
        }
    }

    /// Remember what is in front, and the app before it.
    fn saw(&mut self, front: Front, asked: Instant) {
        self.protected_seen |= self.allowed(&front).is_err();
        if let Front::App(app) = &front
            && self.last_seen.as_ref() != Some(app)
        {
            self.earlier = self.last_seen.replace(app.clone());
        }
        let is_known = !matches!(front, Front::Unclear(_) | Front::Hidden);
        if is_known && self.switcher.as_ref().is_some_and(|under| *under != front) {
            self.switcher = None;
        }
        self.front = Some((front, asked));
    }

    async fn push(&mut self, button: Button, time: Duration) -> Result<(), Reason> {
        self.permitted()?;
        self.push_permitted(button, time).await
    }

    async fn push_permitted(&mut self, button: Button, time: Duration) -> Result<(), Reason> {
        self.begin_input();
        let mut result = ask!(self, self.limits.event, button(button, true)).map_err(Reason::Phone);
        if result.is_ok() {
            result = self.hold(time).await;
        }
        let released = self.let_go(|_| Event::Button(button), 1, false).await;
        if button == Button::Home {
            self.home_up = Some(Instant::now());
        }
        result.and(released)
    }

    // --- Typing ---

    /// Finds out if Caps Lock changes the keyboard, before anything is typed: it goes
    /// by the letters on the screen before and after. Where it does not, it would
    /// lock the capitals, so a second press takes that back. Gives the keyboard that
    /// is up then, if the screen shows it.
    ///
    /// `ready` is the keyboard that a reading has just shown, once ours is connected, and
    /// when the right app was in front.
    async fn try_caps_lock(
        &mut self,
        expect: &Expect,
        ready: Option<(Layout, Instant)>,
        editor: Option<&tree::FocusedField>,
        continuity: &mut Option<typing::Continuity>,
    ) -> Result<Option<Layout>, Reason> {
        let before = match ready {
            Some((before, _)) => Some(before),
            None => self.keyboard_on_screen(editor).await?,
        };
        let Some(before) = before else {
            return Ok(None);
        };
        let mut known = ready.map(|(_, known)| known);
        let mut now = None;
        for _ in 0..2 {
            let known = match known.take() {
                Some(known) => known,
                None => self.arm_keys(expect).await?,
            };
            self.press_sequence(expect, &[Stroke::SWITCH], Some(known), continuity)
                .await?;
            now = self.keyboard_on_screen(editor).await?;
            if now == Some(before.other()) {
                // Also when only the second press did it: then the first one got lost.
                self.caps_switches = Some(true);
                return Ok(now);
            }
        }
        if now == Some(before) {
            self.caps_switches = Some(false);
        }
        Ok(now)
    }

    /// Goes by the letters on the keys. The phone hides them while ours is connected.
    async fn keyboard_on_screen(
        &mut self,
        editor: Option<&tree::FocusedField>,
    ) -> Result<Option<Layout>, Reason> {
        self.show_keyboard().await;
        self.still_wanted()?;
        let reading = timeout(self.limits.read, self.start_reading(editor.is_none())?);
        let over = over(self.turn.clone(), self.closing.clone());
        let tree = tokio::select! {
            biased;
            () = over => return Err(self.why(Reason::Interrupted)),
            tree = reading => self.input_tree(tree.ok())?,
        };
        let Some(editor) = editor else {
            return Ok(tree.and_then(|tree| tree.keyboard()));
        };
        // A second Caps Lock press must not follow a change of field.
        let mut tree = tree.ok_or(Reason::FieldUnclear)?;
        if !tree.has_ids {
            tree = self.retry_field_ids(&tree, editor).await?;
        }
        let (field, keyboard) = tree.ready_field()?;
        if !field.may_have_moved_from(editor) {
            return Err(Reason::FieldChanged);
        }
        Ok(keyboard)
    }

    /// `found` is the field for [`Field::Focused`] in a batch, where nothing is deleted.
    async fn type_text(
        &mut self,
        mut request: Type,
        after: After,
        found: Option<Found>,
        initial: Option<typing::Continuity>,
    ) -> Result<Report, Reason> {
        let keeps = request.method == Method::KeepWords;
        if keeps {
            // Whoever looked cannot tell what the field is for.
            request.field = Field::Focused;
        }
        if request.method == Method::Multiline {
            request.text = request.text.replace("\r\n", "\n");
        }
        let expect = self.expected(request.expect.clone())?;
        check_text(&request)?;
        // Preserve notifications received while reading the field and arming.
        let initial = initial.unwrap_or_else(|| self.text_start());
        let vouched = request.field != Field::Read;
        let mut focused = None;
        let mut paste_target = None;
        let is_in_batch = found.is_some();
        let mut first = None;
        let (mut before, layout) = match request.field {
            Field::Focused => {
                let (field, layout) = match found {
                    Some(found) => {
                        first = found.first;
                        found.ready
                    }
                    None => {
                        let found = self
                            .find_field(&expect, &request.text, request.method, None, None)
                            .await;
                        found.map_err(|why| match why {
                            Reason::FieldUnclear | Reason::KeyboardUnknown if keeps => {
                                Reason::NoWordsKept { suggests: false }
                            }
                            why => why,
                        })?
                    }
                };
                if keeps {
                    match field.may_suggest() {
                        Some(false) => {}
                        suggests => {
                            return Err(Reason::NoWordsKept {
                                suggests: suggests.is_some(),
                            });
                        }
                    }
                }
                if request.method == Method::Multiline {
                    field.require_empty()?;
                    if field.may_suggest() != Some(false) {
                        return Err(Reason::Invalid(
                            "Return may start a search or accept a suggestion here. Choose an empty multiline text field".into(),
                        ));
                    }
                }
                focused = Some(field);
                (None, layout)
            }
            Field::Vouched(layout) => {
                let screen = self.read_screen().await.ok();
                self.uncovered(screen.as_ref())?;
                self.point_direction(screen.as_ref()).await?;
                if request.method == Method::Paste {
                    // Check for a password or a code before replacing the owner's clipboard.
                    // A paste does not need keys for the characters in the text.
                    let (field, _) = self
                        .find_field(&expect, "", Method::Keys, None, None)
                        .await?;
                    focused = Some(field);
                }
                (None, Some(layout))
            }
            Field::Read => {
                self.show_keyboard().await;
                let screen = self.read_screen().await?;
                let field = input_field(&screen, request.method)?;
                if request.method == Method::Paste {
                    paste_target = Some(field.clone());
                }
                self.uncovered(Some(&screen))?;
                self.point_direction(Some(&screen)).await?;
                (field.value.clone(), screen.keyboard())
            }
        };
        let has_keys = request.method.has_keys() && !request.text.is_empty();
        let keys = if has_keys { &*request.text } else { "" };
        let mut planned = Planned::new(keys, layout, request.method)?;
        // Before the first key, so that a text that is refused changes nothing.
        let mut slow = planned.strokes.clone();
        if self.caps_switches != Some(true) {
            let switches = slow.iter_mut().filter(|s| **s == Stroke::SWITCH);
            switches.for_each(|s| *s = Stroke::SLOW_SWITCH);
        }
        typing::check_length(&slow, &self.limits, self.deadline)?;
        let editor = focused.as_ref().filter(|field| field.safari_editor);
        let mut span = self.text_continuity(initial)?;
        span.recheck_front |= editor.is_some();
        let tries_switch = focused.is_some()
            && is_in_batch
            && planned.has_switch()
            && self.caps_switches.is_none();
        let (known, mut field) = match (&focused, &first) {
            // The whole screen is compared before any key, and Caps Lock is one.
            (Some(wanted), Some(first)) => {
                match self.arm_on_same(&expect, wanted, first, &mut span).await? {
                    Armed::Ready(known, field) => (known, field),
                    Armed::Moved(report) => return Ok(*report),
                }
            }
            (Some(wanted), None) if matches!(request.method, Method::Paste | Method::Multiline) => {
                self.arm_and_recheck(&expect, wanted).await?
            }
            // Nobody else has seen where the letters go.
            (Some(wanted), None) => self.arm_for(&expect, wanted, &mut span).await?,
            (None, _) if has_keys => self.arm_and_look(&expect).await?,
            (None, _) => (self.arm_keys(&expect).await?, None),
        };
        let mut continuity = Some(span);
        let mut known = Some(known);
        // A single run of keys can be reported as unconfirmed. A batch, a clear
        // or a submission needs a known starting value before it can go ahead.
        if field.as_ref().is_some_and(|field| field.lacks_value())
            && (is_in_batch || request.clear || request.submit)
        {
            return Err(Reason::NotConfirmed);
        }
        if request.method.has_keys()
            && layout.is_some()
            && let Some(device) = self.device.as_mut()
            && device.has_emoji_keyboard()
        {
            device.note("typing stopped: emoji keyboard in front".into());
            self.release().await;
            return Err(Reason::KeyboardUnknown);
        }
        if let Some(wanted) = focused.as_ref().filter(|_| tries_switch) {
            // Letters that show it might have to be deleted again.
            let ready = layout.zip(known);
            let up = self
                .try_caps_lock(&expect, ready, editor, &mut continuity)
                .await?;
            if self.caps_switches.is_none() {
                return Err(Reason::KeyboardUnknown);
            }
            let span = continuity.as_mut().ok_or(Reason::Interrupted)?;
            let (now, there) = match &first {
                Some(first) => match self.arm_on_same(&expect, wanted, first, span).await? {
                    Armed::Ready(known, field) => (known, field),
                    // No letter went out, but the keyboard may be another one now.
                    Armed::Moved(_) => return Err(Reason::Moved),
                },
                None => self.arm_for(&expect, wanted, span).await?,
            };
            (known, field) = (Some(now), there);
            planned = Planned::new(&request.text, up, request.method)?;
        }
        if field.is_none() && planned.has_switch() && self.caps_switches.is_none() {
            let up = self
                .try_caps_lock(&expect, None, None, &mut continuity)
                .await?;
            // That took a while, so look again where the letters go.
            let (now, there) = self.arm_and_look(&expect).await?;
            (known, field) = (Some(now), there);
            if up.is_some() {
                planned = Planned::new(&request.text, up, request.method)?;
            }
        }
        // What it held is gone then.
        let field = field.filter(|_| !request.clear);
        let mut layout = planned.end;

        if request.clear && before.as_deref() != Some("") {
            let clearing = [Stroke::SELECT_ALL, Stroke::BACKSPACE];
            self.press_sequence(&expect, &clearing, known.take(), &mut continuity)
                .await?;
            let mut report = self.aftermath(&expect, None, After::Settled).await?;
            let now = field_value(&report);
            if now.as_deref() != Some("") {
                report.outcome = Outcome::Unknown;
                report.reason = Some(Reason::NotCleared);
                report.typed = Some(Typed {
                    before,
                    after: now,
                    verdict: Verdict::NotCompared,
                    layout,
                    returned: false,
                });
                return Ok(report);
            }
            before = now;
        }

        let mut seen = None;
        let mut cleanup_unconfirmed = false;
        let mut report = if request.text.is_empty() {
            self.aftermath(&expect, None, After::Once).await?
        } else {
            if request.method == Method::Paste {
                if let Some(wanted) = &paste_target {
                    let screen = self.read_screen().await?;
                    self.uncovered(Some(&screen))?;
                    if !is_same(input_field(&screen, Method::Paste)?, wanted) {
                        return Err(Reason::FieldChanged);
                    }
                }
                self.check_front(&expect).await?;
                self.recheck_direction(&expect).await?;
                self.permitted()?;
                let state = continuity.as_mut().ok_or(Reason::Interrupted)?;
                self.before_paste(state, &expect)?;
                // The clipboard belongs to the owner, so changing it counts.
                self.begin_input();
                ask!(self, self.limits.call, set_clipboard(&request.text))
                    .map_err(Reason::Phone)?;
                self.press_sequence(&expect, &[Stroke::PASTE], None, &mut continuity)
                    .await?;
            } else if request.method == Method::Multiline {
                let field = field.as_ref().ok_or(Reason::NoField)?;
                (seen, layout) = self
                    .type_lines(
                        &expect,
                        &request.text,
                        planned.start,
                        field,
                        known,
                        &mut continuity,
                    )
                    .await?;
                cleanup_unconfirmed = seen.is_none();
            } else if let (Some(field), Some(known)) = (&field, known) {
                (seen, layout) = self
                    .type_checked(
                        &expect,
                        &request.text,
                        planned,
                        field,
                        Some(known),
                        &mut continuity,
                    )
                    .await?;
                cleanup_unconfirmed = seen.is_none();
            } else {
                self.press_text(&expect, &planned.strokes, known, &mut continuity)
                    .await?;
            }
            if let Some(span) = &mut continuity
                && span.recheck_front
            {
                self.check_history(span, &expect)?;
            }
            // When something else is there, a change of the keyboard may have got lost.
            self.keyboard_left &= seen.as_ref().is_some_and(Verdict::is_other);
            // Without a reading, there is nothing to compare anyway.
            let after = if vouched && !request.submit {
                after
            } else {
                After::Settled
            };
            if after.is_shown() && !request.submit {
                self.show_keyboard().await;
            }
            self.aftermath(&expect, None, after).await?
        };
        let after = if vouched { None } else { field_value(&report) };
        let verdict = match seen {
            None if cleanup_unconfirmed => Verdict::NotCompared,
            Some(seen) if vouched => seen,
            _ => keys::judge(before.as_deref(), after.as_deref(), &request.text),
        };
        report.reason = match &verdict {
            _ if cleanup_unconfirmed => Some(unread_to_tap(Unread::CleanupUnconfirmed)),
            Verdict::Exact | Verdict::Restyled
                if vouched && self.written.as_ref().is_some_and(|w| w.is_added) =>
            {
                Some(Reason::TextAdded)
            }
            Verdict::Exact => None,
            // Here the caller gets to see what the field holds.
            Verdict::Different | Verdict::Restyled if !vouched => None,
            other if vouched && other.is_other() => Some(Reason::OtherText),
            Verdict::Restyled => Some(Reason::Restyled),
            Verdict::OtherWords(words) => Some(Reason::WordsChanged(words.clone())),
            Verdict::MissingSpaces(_) => Some(Reason::SpacesMissing),
            Verdict::Different | Verdict::Unchanged | Verdict::Empty | Verdict::NotCompared => {
                Some(Reason::NotConfirmed)
            }
        };
        // Unlike a tap, text does not open another app, so some of it may have gone
        // there.
        if report.front_changed == Some(true)
            && let Some(front) = report.front.clone()
            && let Err(reason) = self.judge(front, &expect)
        {
            report.outcome = Outcome::Unknown;
            report.reason = Some(reason);
        }
        let mut typed = Typed {
            before,
            after,
            verdict,
            layout,
            returned: request.method == Method::Multiline && request.text.contains('\n'),
        };
        if request.submit {
            if report.outcome == Outcome::Unknown {
                // Nothing to add to the reason.
            } else if report.reason.is_some()
                || report.front_changed != Some(false)
                || typed.verdict != Verdict::Exact
            {
                report.outcome = Outcome::Unknown;
                report.reason = Some(Reason::ReturnHeldBack);
            } else {
                // Treat the submission as a separate attempt. Before the first
                // down report the confirmed text is still known, even on error.
                if let Some(span) = &mut continuity {
                    span.submitting = true;
                }
                let checking = Instant::now();
                if let Err(reason) = self
                    .press_sequence(&expect, &[Stroke::RETURN], None, &mut continuity)
                    .await
                {
                    if continuity.as_ref().is_none_or(|span| span.return_started) {
                        // A report already in flight may have reached the phone.
                        return Err(reason);
                    }
                    // The field was read before this check. It is not a new
                    // screen or evidence of the app that is now in front.
                    let mut reason = self.why(reason);
                    let mut stopped = Report::new(Outcome::Unknown, None);
                    if let Reason::WrongApp { actual, .. } = &reason {
                        if checking.elapsed() > self.limits.fresh {
                            reason = Reason::TooSlow;
                        } else if matches!(actual, Front::Home | Front::App(_))
                            && self.allowed(actual).is_ok()
                        {
                            stopped.front = Some(actual.clone());
                            stopped.front_changed = Some(true);
                        } else {
                            reason = Reason::AppNotChecked;
                        }
                    }
                    stopped.reason = Some(reason);
                    stopped.typed = Some(typed);
                    return Ok(stopped);
                }
                self.show_keyboard().await;
                typed.returned = true;
                report = self
                    .aftermath(&expect, report.screen.as_ref(), After::Settled)
                    .await
                    .unwrap_or_else(|why| Report::new(Outcome::Unknown, Some(why)));
            }
        }
        report.typed = Some(typed);
        Ok(report)
    }

    // Check again after keyboard cleanup, which can outlive permission.
    fn submission_result(
        &self,
        submit: bool,
        result: Result<Report, Reason>,
    ) -> Result<Report, Reason> {
        if !submit {
            return result;
        }
        let expired = self.unwanted().is_some() || self.protected_seen;
        let safe_reason = |why: Option<&Reason>| match why {
            Some(Reason::Refused(_)) => Reason::Refused("permission ended".into()),
            Some(Reason::TooSlow) => Reason::TooSlow,
            Some(Reason::OutOfTime) => Reason::OutOfTime,
            _ => Reason::Interrupted,
        };
        let private = |reason: &Reason| {
            matches!(
                reason,
                Reason::KeptOut(_)
                    | Reason::AppHidden
                    | Reason::Refused(_)
                    | Reason::CallerLeft
                    | Reason::Stopped
                    | Reason::StoppedBecause(_)
            ) || reason.front().is_some_and(|f| self.allowed(f).is_err())
        };
        let mut report = match result {
            Err(reason) if expired || private(&reason) => {
                // Returning Err would let conclude restore a private stop message.
                let outcome = if self.touched {
                    Outcome::Unknown
                } else {
                    Outcome::NotSent
                };
                return Ok(Report::new(outcome, Some(safe_reason(Some(&reason)))));
            }
            Err(reason) => return Err(reason),
            Ok(report) => report,
        };
        let restricted = report.reason.as_ref().is_some_and(private)
            || report
                .front
                .as_ref()
                .is_some_and(|f| self.allowed(f).is_err())
            || report
                .screen
                .as_ref()
                .is_some_and(|s| self.allowed(&s.front).is_err());
        if expired
            || restricted
            || (!self.keep_out.is_empty() && report.outcome == Outcome::Unknown)
        {
            let reason = if report.typed.as_ref().is_some_and(|typed| typed.returned) {
                Reason::AppNotChecked
            } else {
                safe_reason(report.reason.as_ref())
            };
            let mut safe = Report::new(Outcome::Unknown, Some(reason));
            if let Some(mut typed) = report.typed.take() {
                typed.before = None;
                typed.after = None;
                typed.layout = None;
                safe.typed = Some(typed);
            }
            return Ok(safe);
        }
        Ok(report)
    }

    // --- Apps ---

    fn remember_apps(&mut self, apps: &[App]) {
        self.reader.state.layouts.check_version(apps);
        let mut known = self.known_apps.lock().unwrap_or_else(|e| e.into_inner());
        if known.as_slice() != apps {
            self.practice.reset_samples();
            *known = Arc::new(apps.to_vec());
        }
        self.versions_at = Some(Instant::now());
    }

    /// Never make a tap wait for versions. Reuse the one listing task and
    /// its backoff, even when a normal request joins it. An expired or
    /// missing answer only costs the shortcut.
    async fn versions_ready(&mut self) -> bool {
        if self
            .versions_at
            .is_some_and(|at| at.elapsed() < APPS_AGAIN_MOST)
        {
            return true;
        }
        let finished = |listing: &mut ListingApps| listing.for_places && listing.task.is_finished();
        if let Some(mut listing) = self.listing.take_if(finished) {
            if let Ok(Ok(apps)) = (&mut listing.task).await
                && listing.began.elapsed() < APPS_AGAIN_MOST
            {
                self.apps_pace.answered(listing.began.elapsed());
                self.remember_apps(&apps);
                return true;
            }
            self.practice.reset_samples();
        }
        if self.listing.is_none()
            && (self.versions_at.is_some() || self.practice.another_button())
            && !self.apps_pace.is_resting()
            && self
                .versions_tried
                .is_none_or(|at| at.elapsed() >= APPS_AGAIN)
            && let Some(device) = self.device.as_mut()
        {
            self.versions_tried = Some(Instant::now());
            let mut listing = ListingApps::begin(device.apps(), self.apps_silent.clone());
            listing.for_places = true;
            self.listing = Some(listing);
        }
        false
    }

    /// Joins a reading that is still running, so that there is never a second one.
    async fn apps(&mut self) -> Result<Vec<App>, Reason> {
        let limit = self.limits.quiet;
        let is_over = |old: &mut ListingApps| old.task.is_finished() || old.began.elapsed() > limit;
        if let Some(old) = self.listing.take_if(is_over)
            && old.end(Duration::ZERO).await
        {
            self.apps_pace.gave_up();
        }
        if self.device.is_some() && self.listing.is_none() && self.apps_pace.is_resting() {
            return Err(self.without_answer(Reason::AppsUnlisted, None).await);
        }
        let listing = match (&mut self.listing, &mut self.device) {
            (Some(running), Some(_)) => running,
            (none, Some(device)) => {
                none.insert(ListingApps::begin(device.apps(), self.apps_silent.clone()))
            }
            (_, None) => return Err(Reason::Phone(Fault::Lost("not connected".into()))),
        };
        let answer = tokio::select! {
            biased;
            () = over(self.turn.clone(), self.closing.clone()) => {
                return Err(Reason::Phone(Fault::Slow));
            }
            answer = timeout(self.limits.open, &mut listing.task) => answer,
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(_) => {
                let why = self.without_answer(Reason::AppsUnlisted, None).await;
                let has_come = |listing: &mut ListingApps| listing.task.is_finished();
                let Some(mut late) = self.listing.take_if(has_come) else {
                    return Err(why);
                };
                // It came during that question.
                self.apps_silent.store(false, Ordering::Release);
                (&mut late.task).await
            }
        };
        let took = self.listing.take().map(|listing| listing.began.elapsed());
        let apps = answer.unwrap_or(Err(Fault::Slow));
        if let (Ok(_), Some(took)) = (&apps, took) {
            self.apps_pace.answered(took);
        }
        if let Ok(apps) = &apps {
            self.remember_apps(apps);
        } else {
            self.versions_at = None;
        }
        self.note(&apps);
        apps.map_err(Reason::Phone)
    }

    /// A request about apps got no answer in time. Another question tells whether the
    /// phone is silent about everything, and only if not, `why` is the reason. `opening`:
    /// the app that was asked for. When it is in front after all, only the answer is
    /// missing.
    async fn without_answer(&mut self, why: Reason, opening: Option<&Expect>) -> Reason {
        match ask!(self, self.limits.call, ask_front()) {
            Ok(front)
                if front != Front::Locked
                    && !opening.is_some_and(|app| is_expected(&front, app)) =>
            {
                if why == Reason::AppsSilent {
                    self.apps_silent.store(true, Ordering::Release);
                }
                why
            }
            Err(fault @ Fault::Lost(_)) => Reason::Phone(fault),
            Ok(_) | Err(_) => Reason::Phone(Fault::Slow),
        }
    }

    /// The bundle ID for an app name. An ID is returned as it is.
    async fn resolve(&mut self, app: String) -> Result<String, Reason> {
        if is_bundle_id(&app) {
            return Ok(app);
        }
        let named = |apps: &[App]| -> Vec<App> {
            let same = apps.iter().filter(|a| a.name == app);
            same.cloned().collect()
        };
        // The list can stay silent while apps open, so it is only asked for a new name.
        let known = self.known_apps.lock();
        let known = known.unwrap_or_else(|e| e.into_inner()).clone();
        if let [one] = &named(&known)[..] {
            return Ok(one.bundle_id.clone());
        }
        let apps = named(&self.apps().await?);
        match apps.as_slice() {
            [one] => Ok(one.bundle_id.clone()),
            _ => Err(Reason::AppChoice(apps)),
        }
    }

    async fn open(
        &mut self,
        mut app: Launch,
        gate: Option<&dyn Gate>,
        image_start: Option<Instant>,
    ) -> Result<Report, Reason> {
        // Only bringing an app to the front does no harm when it is done again.
        if app.restarts() || app.link.is_some() {
            self.is_settled()?;
        } else if !self.held.is_empty() {
            return Err(Reason::StillDown);
        }
        // iOS leaves some of its own apps out of the list, so an ID is used as it is.
        app.app = self.resolve(app.app).await?;
        let expect = Expect::App(app.app.clone());
        if app.ready
            && self.reached.is_none()
            && self.tracks.batch.is_some()
            && let Some(device) = &mut self.device
        {
            device.resume_screen_events();
        }
        self.cold = self.starts_cold(&app).then(Default::default);
        let entered = Instant::now();
        // Whoever asked for it has often just asked this too. Where the screen is
        // watched, it must not have moved since, as it does when the phone locks.
        // Otherwise a lock in that short time is not noticed here, and the phone is
        // asked to open the app.
        let scene = self.scene();
        // An unchanged Home has no new "since" timestamp. A reconciled
        // Home heartbeat after our press can cover the launch origin.
        // Calculator still has to arrive and pass its own lock checks.
        let recent = self.recent_observation().or_else(|| {
            let up = self.home_up?;
            (app.ready
                && app.app == crate::elements::CALCULATOR
                && !app.restarts()
                && app.link.is_none()
                && self.reader.state.layouts.enabled()
                && !self.reader.verify_front
                && !self.screen_blocked()
                && up.elapsed() <= self.limits.news
                && self.last_input.is_some_and(|at| at <= up)
                && self
                    .front
                    .as_ref()
                    .is_some_and(|(f, at)| *f == Front::Home && *at >= up)
                && self.monitored_screen()?.front == Front::Home
                && self.news()?.asked >= self.last_input?)
                .then_some(Front::Home)
        });
        let told = self.told.take().filter(|(front, asked)| {
            (!self.requires_direct() || recent.as_ref() == Some(front))
                && matches!(front, Front::App(_) | Front::Home)
                && asked.elapsed() <= WHILE_OPENING
                && scene.is_none_or(|scene| scene.is_still && scene.last_moved() < Some(*asked))
        });
        let asked = Instant::now();
        let front = match told {
            Some((front, asked)) => {
                self.saw(front.clone(), asked);
                front
            }
            None => match recent {
                Some(front) => front,
                None => self.confirm().await?,
            },
        };
        let answer = asked.elapsed();
        if front == Front::Locked {
            return Err(Reason::WrongApp {
                expected: expect,
                actual: Front::Locked,
            });
        }
        self.allowed(&Front::App(app.app.clone()))?;
        self.still_wanted()?;
        // The app under the app switcher counts as in front all the time, so only
        // the screen can show that the switcher went away.
        let is_under = self
            .switcher
            .as_ref()
            .is_some_and(|f| is_expected(f, &expect));
        if is_under {
            self.wait_until_still().await?;
        }
        let watched = is_under.then(|| self.watch(None));
        let learn = !app.ready
            && !app.restarts()
            && app.link.is_none()
            && !is_expected(&front, &expect)
            && matches!(front, Front::App(_) | Front::Home)
            && self.reached.is_none();
        let timing = learn
            .then(|| self.practice.opening(&app.app, &self.known_apps))
            .flatten();
        // Waiting for a reconciled Home spends part of the same settling
        // budget as confirming the launch and retrying a lagging list.
        let mut settle = self.limits.settle;
        if front == Front::Home && app.ready && app.app == crate::elements::CALCULATOR {
            let started = Instant::now();
            Box::pin(self.await_layout_origin(answer)).await?;
            settle = settle.saturating_sub(started.elapsed());
        }
        self.has_permit()?;
        gate.map_or(Ok(()), |gate| gate.last(&app).map_err(Reason::Refused))?;
        self.goes_out()?;
        self.may_send();
        let rev = self.device.as_ref().and_then(Device::front_revision);
        let origin = (matches!(front, Front::App(_) | Front::Home)
            && !is_expected(&front, &expect)
            && self.allowed(&front).is_ok())
        .then(|| front.clone());
        self.reader
            .state
            .layouts
            .before_launch(rev.as_ref(), &front);
        let mut launch_events = batch::TapEvents::before_launch(rev.as_ref(), origin);
        // A listener that settled before the launch proves the arrival, so
        // a pad from an earlier run needs nothing to overlap with. Where the
        // answers take long, that would still cost one before the pad is even
        // looked for, and another one if it is not there. A listener that has
        // to be confirmed first proves nothing.
        if answer <= APP_KNOWN
            && !self.reader.verify_front
            && self.reader.state.layouts.may_reuse()
            && launch_events.watched_origin()
        {
            self.warm = self.cold.take().map(|cold| cold.trace);
        }
        if self.cold.is_some() || self.warm.is_some() {
            let ms = entered.elapsed().as_millis();
            self.launch_trace().before_ms = u32::try_from(ms).ok();
        }
        let began = Instant::now();
        let launched = ask!(self, self.limits.open, launch(&app));
        note_apps(&self.apps_silent, &launched);
        // The phone opens apps, so a list that is still missing will not come. That says
        // nothing about the next one.
        let (is_open, limit) = (launched.is_ok(), self.limits.open);
        let stuck = |old: &mut ListingApps| is_open && old.began.elapsed() > limit;
        if let Some(old) = self.listing.take_if(stuck)
            && old.end(Duration::ZERO).await
        {
            self.apps_pace.gave_up();
        }
        // A refusal means that nothing happened. Without an answer, it may have.
        if !matches!(launched, Err(Fault::Failed(_) | Fault::Unsupported)) {
            self.begin_input();
        }
        if launched == Err(Fault::Slow)
            && began.elapsed() >= self.limits.open
            // Closing the app switcher comes first and can take the time.
            && self.switcher.is_none()
            && self.unwanted().is_none()
        {
            // The app in front does not show that it got the link too.
            let shows = !is_expected(&front, &expect) && app.link.is_none();
            let opening = shows.then_some(&expect);
            return Err(self.without_answer(Reason::AppsSilent, opening).await);
        }
        launched.map_err(Reason::Phone)?;
        let replied = Instant::now();
        if let Some(cold) = &mut self.cold {
            cold.begin(replied, replied + settle);
        }
        if app.ready
            && self.tracks.batch.is_some()
            && self.reached.is_none()
            && !app.restarts()
            && app.link.is_none()
            && app.app == crate::elements::CALCULATOR
        {
            self.start_layout_version();
            // A live decoder can start its key frame while the launch
            // notification and the first process list are still in flight.
            self.prime_keypad();
        }
        self.last_app = None;
        let mut until = replied + settle;
        let mut early = app.ready && self.armed_at.is_none();
        let standalone_arm = early && !self.reader.managed && self.tracks.batch.is_none();
        let mut last = None;
        // A notification often follows the launch reply by a few ticks.
        // A verified arrival can start AX even during a burst.
        if app.ready
            && self.tracks.batch.is_some()
            && self.cold.is_none()
            && launch_events.watched_origin()
        {
            self.wait_for_transition(Some(&front), until, Some((&launch_events, &expect, began)))
                .await?;
        }
        loop {
            let was_early = std::mem::take(&mut early);
            let arrival = app.ready
                && self.tracks.batch.is_some()
                && self.news().is_some_and(|heard| {
                    heard.since >= began && is_expected(&heard.front, &expect)
                })
                && self
                    .device
                    .as_ref()
                    .and_then(Device::front_revision)
                    .is_some_and(|rev| launch_events.saw_arrival(&rev, &expect));
            let front = if self.cold.is_some() {
                if was_early {
                    // It only saves time later, so it may fail here.
                    let _ = self.watch_screen().await;
                }
                let front = Box::pin(self.launch_front(&mut launch_events, &expect, began));
                match tokio::time::timeout_at(until, front).await {
                    Ok(front) => front?,
                    Err(_) if self.at_home() => Front::Home,
                    Err(_) => last.take().ok_or(Reason::TooSlow)?,
                }
            } else if arrival {
                // The notification can precede the launch reply. Do not
                // queue a full process list ahead of the closing AX check.
                if was_early && self.watch_screen().await.is_ok() {
                    self.prepared_view =
                        self.monitored().filter(|v| is_expected(&v.front, &expect));
                }
                let front = expected_front(&expect);
                self.saw(front.clone(), began);
                front
            } else if standalone_arm && (was_early || Instant::now() >= until) {
                // A standalone preparation can outlast settling. Its overlapping
                // question predates arming, so check again after a stale answer.
                if was_early {
                    self.confirm_and_arm().await?
                } else {
                    self.confirm().await?
                }
            } else {
                // A confirmation can itself retry a cancelled process list.
                // All of those attempts share the launch deadline.
                let confirm = async {
                    if was_early {
                        self.confirm_and_arm().await
                    } else {
                        self.confirm().await
                    }
                };
                match tokio::time::timeout_at(until, Box::pin(confirm)).await {
                    Ok(answer) => answer?,
                    Err(_) => {
                        if let Some(device) = &mut self.device {
                            device.note("launch confirmation deadline".into());
                        }
                        last.take().ok_or(Reason::TooSlow)?
                    }
                }
            };
            if front == Front::Locked {
                return Err(Reason::WrongApp {
                    expected: expect,
                    actual: front,
                });
            }
            if !is_expected(&front, &expect) {
                self.allowed(&front)?;
            }
            if front.asks().is_some() {
                return Err(Reason::NotInFront(front));
            }
            if front == Front::Hidden {
                // The phone did accept it, and only a capture can show the result.
                let _ = self.hold(BEFORE_CAPTURE).await;
                let mut report = Report::new(Outcome::Sent, Some(Reason::AppNotChecked));
                let picture = self.picture(self.limits.read, None).await.ok();
                report.capture = picture.map(|(shot, _)| shot);
                report.checked = report.capture.as_ref().map(|_| Basis::Capture);
                report.front = Some(front);
                report.restarted = Some(app.restarts());
                report.opened = Some(app.app);
                return Ok(report);
            }
            // Only an ambiguous image request spends its retry budget from
            // command entry. Launch itself and a normal arrival keep their
            // own deadlines, including Home transitions in a batch.
            if matches!(front, Front::Unclear(_))
                && let Some(start) = image_start
            {
                until = until.min(start + self.limits.settle.min(Duration::from_secs(5)));
            }
            let arrived = is_expected(&front, &expect);
            // Getting ready can take longer than the app, and this was asked before.
            if !arrived {
                last = Some(front.clone());
                if was_early && (standalone_arm || Instant::now() < until) {
                    continue;
                }
            }
            if arrived || Instant::now() >= until {
                let mut report = if arrived {
                    let is_gone = match &watched {
                        Some(watched) => self.changed_since(watched).await == Change::Changed,
                        None => true,
                    };
                    if is_gone {
                        let rev = self.device.as_ref().and_then(Device::front_revision);
                        self.opened = Some(launch_events.launched(rev.as_ref()).at(replied, until));
                        if let Some(time) = timing
                            && !self.protected_seen
                        {
                            self.practice.opened(time, began.elapsed());
                        }
                        self.switcher = None;
                    }
                    Report::new(Outcome::Sent, None)
                } else {
                    Report::new(Outcome::Unknown, Some(Reason::NotInFront(front.clone())))
                };
                report.front = Some(front);
                report.restarted = Some(app.restarts());
                report.opened = Some(app.app);
                return Ok(report);
            }
            let poll = timing.map_or(POLL, practice::LaunchTime::poll);
            self.hold(poll.min(until.saturating_duration_since(Instant::now())))
                .await?;
        }
    }
}

fn after_keys(wait: Wait) -> After {
    match wait {
        Wait::Settled => After::Settled,
        Wait::Drawn => After::Drawn,
        Wait::Sent | Wait::Seen | Wait::Checked => After::Front,
    }
}

/// Take a request into the queue. Dropping it instead tells its caller that
/// nothing was sent.
fn admit(waiting: &mut VecDeque<Job>, length: usize, job: Job) {
    waiting.retain(|job| !job.turn.is_over());
    if waiting.len() < length {
        waiting.push_back(job);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Leave {
    Home,
    Recents,
    Lock,
}

#[derive(Clone, Copy)]
enum Event {
    Touch(Touch),
    Key(u8),
    KeysUp,
    Button(Button),
}

fn after_tap(wait: Wait) -> After {
    match wait {
        Wait::Sent => After::Nothing,
        Wait::Seen => After::Change,
        Wait::Checked => After::Once,
        Wait::Drawn => After::Drawn,
        Wait::Settled => After::Settled,
    }
}

/// Why there is nothing to tap on.
fn unread_to_tap(unread: Unread) -> Reason {
    match unread {
        Unread::Refused(reason) => reason,
        Unread::Locked => Reason::NotInFront(Front::Locked),
        unread => Reason::NoScreen(Fault::Failed(unread.to_string())),
    }
}

/// The element that the caller wants. An error in its code only ends this request.
fn choose(pick: &mut Pick, tree: &Tree, hint: Option<usize>) -> Result<tree::Element, Reason> {
    let id = catch_unwind(AssertUnwindSafe(|| (pick.select)(tree, hint)))
        .unwrap_or_else(|_| Err("choosing an element failed".into()))
        .map_err(Reason::NotPicked)?;
    let element = tree.elements.iter().find(|e| e.id == id).cloned();
    element.ok_or_else(|| Reason::NotPicked(format!("no element is called {id}")))
}

fn check_press(press: Press) -> Result<(), Reason> {
    match press {
        Press::Long(time) if time > MAX_LONG_PRESS => Err(Reason::Invalid(format!(
            "a press can last at most {} seconds",
            MAX_LONG_PRESS.as_secs()
        ))),
        _ => Ok(()),
    }
}

/// Where the fingers are at each step. `tall` is the height of the screen divided by its
/// width: a circle is only round when both count.
fn paths_of(gesture: &Gesture, tall: f64) -> Result<Vec<(Touch, Duration)>, Reason> {
    let invalid = |why: &str| Err(Reason::Invalid(why.into()));
    match &gesture.fingers {
        Moves::Two { from, to, turn, .. } => {
            if ![from, to].iter().all(|apart| APART.contains(*apart)) {
                return invalid("two fingers are between 0.1 and 1 of the width apart");
            }
            if !turn.is_finite() || turn.abs() > 360.0 {
                return invalid("two fingers turn by up to 360 degrees");
            }
            if from == to && *turn == 0.0 {
                return invalid("the two fingers have to move");
            }
        }
        Moves::Paths(paths) => {
            if !(2..=MAX_FINGERS).contains(&paths.len()) {
                return invalid("give the paths of 2 to 5 fingers");
            }
        }
    }
    let steps = steps_of(gesture.time, gesture.hold)?;
    let mut path = (0..steps)
        .map(|i| {
            let part = f64::from(i) / f64::from(steps - 1);
            let between = |a: f64, b: f64| a + (b - a) * part;
            let places = match &gesture.fingers {
                Moves::Two {
                    around,
                    from,
                    to,
                    turn,
                } => {
                    let (sin, cos) = (turn * part).to_radians().sin_cos();
                    let away = between(*from, *to) / 2.0;
                    let (x, y) = (away * cos, away * sin / tall);
                    vec![
                        (around.x() - x, around.y() - y),
                        (around.x() + x, around.y() + y),
                    ]
                }
                Moves::Paths(paths) => paths
                    .iter()
                    .map(|(a, b)| (between(a.x(), b.x()), between(a.y(), b.y())))
                    .collect(),
            };
            let places = places
                .into_iter()
                .map(|(x, y)| Point::new(x, y))
                .collect::<Result<Vec<_>, _>>();
            match places.ok().and_then(|places| Fingers::down(&places)) {
                Some(fingers) => Ok((Touch::Several(fingers), gesture.time / steps)),
                None => Err(Reason::Invalid("a finger would leave the screen".into())),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    path[0].1 += gesture.hold;
    Ok(path)
}

fn steps_of(time: Duration, hold: Duration) -> Result<u32, Reason> {
    if time < 2 * SWIPE_FRAME || time.saturating_add(hold) > MAX_LONG_PRESS {
        return Err(Reason::Invalid(format!(
            "a swipe lasts between {} milliseconds and {} seconds, with the hold",
            (2 * SWIPE_FRAME).as_millis(),
            MAX_LONG_PRESS.as_secs()
        )));
    }
    Ok((time.as_millis() / SWIPE_FRAME.as_millis()) as u32)
}

/// Even steps after the hold, with the finger at the end for the last one.
fn path_of(swipe: &Swipe) -> Result<Vec<(Point, Duration)>, Reason> {
    let invalid = |why: String| Err(Reason::Invalid(why));
    if swipe.from == swipe.to {
        return invalid("a swipe needs two different points".into());
    }
    let steps = steps_of(swipe.time, swipe.hold)?;
    let (from, to) = (swipe.from, swipe.to);
    let mut path = (0..steps)
        .map(|i| {
            let part = f64::from(i) / f64::from(steps - 1);
            let at = |a: f64, b: f64| (a + (b - a) * part).clamp(0.0, 1.0);
            Point::new(at(from.x(), to.x()), at(from.y(), to.y()))
                .map(|point| (point, swipe.time / steps))
                .map_err(|e| Reason::Invalid(e.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    path[0].1 += swipe.hold;
    Ok(path)
}

fn check_scroll(until: Option<&Selector>, max_steps: u32) -> Result<(), Reason> {
    if !(1..=MAX_STEPS).contains(&max_steps) {
        return Err(Reason::Invalid(format!(
            "scroll between 1 and {MAX_STEPS} steps"
        )));
    }
    match until {
        Some(s) if s.is_blank() => Err(Reason::BlankSelector),
        Some(s) if s.mark.is_some() => Err(Reason::Invalid(
            "marks do not outlive a scroll; look for a name instead".into(),
        )),
        _ => Ok(()),
    }
}

/// None for the buttons.
fn stroke_of(key: Key) -> Option<Stroke> {
    Some(match key {
        Key::Button(_) => return None,
        Key::Return => Stroke::RETURN,
        Key::Backspace => Stroke::BACKSPACE,
        Key::Tab => Stroke::TAB,
        Key::Up => Stroke::UP,
        Key::Down => Stroke::DOWN,
        Key::Left => Stroke::LEFT,
        Key::Right => Stroke::RIGHT,
    })
}

/// Text without keys is refused before the phone is bothered at all.
fn check_text(request: &Type) -> Result<(), Reason> {
    if request.text.is_empty() && !request.clear {
        return Err(Reason::Invalid("there is no text to type".into()));
    }
    if request.field != Field::Read && (request.clear || request.submit) {
        return Err(Reason::Invalid(
            "emptying a field and pressing Return need the screen to be read".into(),
        ));
    }
    if !request.method.has_keys() && request.field == Field::Focused {
        return Err(Reason::Invalid(
            "only keys go into a field that nobody has seen".into(),
        ));
    }
    if request.method == Method::Multiline && request.field != Field::Focused {
        return Err(Reason::Invalid(
            "multiline typing needs a field that can be checked before and after Return".into(),
        ));
    }
    if request.method.has_keys() {
        keys::plan_words(&request.text, Some(Layout::English), request.method)
            .map_err(Reason::CannotType)?;
    }
    Ok(())
}

fn expected_front(expect: &Expect) -> Front {
    match expect {
        Expect::App(app) => Front::App(app.clone()),
        Expect::Home => Front::Home,
    }
}

fn is_expected(front: &Front, expect: &Expect) -> bool {
    match (front, expect) {
        (Front::App(actual), Expect::App(wanted)) => actual == wanted,
        (Front::Home, Expect::Home) => true,
        _ => false,
    }
}

pub(super) fn is_bundle_id(app: &str) -> bool {
    app.contains('.')
        && app
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
}

fn input_field(screen: &Screen, method: Method) -> Result<&Element, Reason> {
    let mut focused = screen.elements.iter().filter(|field| field.focused);
    if focused.clone().any(|field| {
        field.secure
            || [&field.name, &field.id]
                .into_iter()
                .flatten()
                .any(|text| tree::names_a_secret(text) == Some(true))
            || method == Method::Paste
                && field.value.as_deref().and_then(tree::names_a_secret) == Some(true)
    }) {
        return Err(Reason::SecureField);
    }
    match (focused.next(), focused.next()) {
        (Some(field), None) => Ok(field),
        (None, _) => Err(Reason::NoField),
        _ => Err(Reason::FieldUnclear),
    }
}

fn is_same(a: &Element, b: &Element) -> bool {
    let close = |x: f64, y: f64| (x - y).abs() < 0.005;
    a.kind == b.kind
        && a.name == b.name
        && a.id == b.id
        && close(a.frame.x, b.frame.x)
        && close(a.frame.y, b.frame.y)
        && close(a.frame.width, b.frame.width)
        && close(a.frame.height, b.frame.height)
}

fn candidates(screen: &Screen) -> Vec<Candidate> {
    screen
        .visible()
        .filter(|(_, e)| e.name.is_some())
        .take(20)
        .map(|(_, e)| e.into())
        .collect()
}

fn pick(screen: &Screen, selector: &Selector) -> Result<Mark, Reason> {
    let targets = screen.find_targets(selector);
    let none = || Reason::NotFound {
        on_screen: candidates(screen),
    };
    match (selector.nth, targets.as_slice()) {
        (_, []) => Err(none()),
        (Some(n), all) => n
            .checked_sub(1)
            .and_then(|i| all.get(i))
            .copied()
            .ok_or_else(none),
        (None, [one]) => Ok(*one),
        (None, all) => Err(Reason::Ambiguous(
            all.iter()
                .filter_map(|m| screen.element(*m))
                .map(Candidate::from)
                .collect(),
        )),
    }
}

fn target_point(screen: &Screen, mark: Mark) -> Result<Point, Reason> {
    let element = screen.element(mark).ok_or(Reason::OldMark)?;
    let point = element.frame.center().ok_or(Reason::OffScreen)?;
    if element.enabled == Some(false) {
        return Err(Reason::Disabled);
    }
    if screen.is_covered(mark.index) {
        return Err(Reason::Covered);
    }
    Ok(point)
}

fn first_in_view(screen: &Screen, wanted: &Selector) -> Option<Mark> {
    let mut hits = screen.find_targets(wanted).into_iter().filter(|m| {
        screen
            .element(*m)
            .is_some_and(|e| e.frame.center().is_some())
    });
    hits.nth(wanted.nth.unwrap_or(1).checked_sub(1)?)
}

fn field_value(report: &Report) -> Option<String> {
    let field = report.screen.as_ref()?.focused()?;
    if field.secure {
        return None;
    }
    field.value.clone()
}

/// Starts and ends like a PNG file, so it was not cut off.
fn is_whole_png(data: &[u8]) -> bool {
    data.starts_with(b"\x89PNG\r\n\x1a\n") && data.ends_with(b"IEND\xAE\x42\x60\x82")
}

// A value anywhere (including past the public element limit) can require
// a different secret scan without identifiers. Never project those trees.
fn calculator_trees(raw: RawTree, front: Option<&Front>) -> (Tree, Option<Box<Tree>>) {
    if raw.elements.iter().any(|e| e.value.is_some()) {
        let quick = Tree::new(raw.without_identifiers(), true, front);
        return (Tree::new(raw, false, front), Some(Box::new(quick)));
    }
    let mut full = Tree::new(raw, false, front);
    if !full.is_known_screen() || full.elements.iter().any(|e| e.kind.is_field()) {
        return (full, None);
    }
    let mut quick = snapshot::copy_without_handles(&mut full, true);
    quick.not_requested.push("identifier");
    (full, Some(Box::new(quick)))
}

#[test]
#[ignore]
fn perf_t3_suite_calculator() {
    let front = Front::App(crate::elements::CALCULATOR.into());
    let raw = RawTree {
        app_name: Some("Calculator".into()),
        has_ids: true,
        has_ended: true,
        elements: (0..32)
            .map(|i| tree::RawElement {
                name: Some(((42 + i) % 10).to_string()),
                identifier: Some(format!("button{i}")),
                traits: Some(1),
                handle: Some(vec![42; 256]),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    crate::control::perf_t3("calculator 32", || {
        let raw = std::hint::black_box(raw.clone());
        let at = std::time::Instant::now();
        let (full, quick) = calculator_trees(raw, Some(&front));
        let quick = quick.unwrap();
        let elapsed = at.elapsed();
        assert_eq!(full.elements.len(), quick.elements.len());
        assert!(quick.elements.iter().all(|e| e.identifier.is_none()));
        std::hint::black_box((full, quick));
        elapsed
    });
}

#[test]
fn calculator_projection_matches_a_separately_sanitized_quick_read() {
    let front = Front::App(crate::elements::CALCULATOR.into());
    for field in [false, true] {
        let raw = RawTree {
            app_name: Some("Calculator".into()),
            has_ids: true,
            has_ended: true,
            elements: vec![tree::RawElement {
                name: Some("Entry".into()),
                identifier: Some("password".into()),
                value: field.then(|| "814209".into()),
                traits: Some(if field { (1 << 17) | (1 << 18) } else { 1 }),
                handle: Some(vec![42; 512]),
                ..Default::default()
            }],
            ..Default::default()
        };
        let expected = Tree::new(raw.without_identifiers(), true, Some(&front));
        let (full, quick) = calculator_trees(raw, Some(&front));
        let quick = quick.unwrap();
        assert_eq!(
            serde_json::to_value(&quick.elements).unwrap(),
            serde_json::to_value(&expected.elements).unwrap()
        );
        assert_eq!(quick.not_requested, expected.not_requested);
        assert_eq!(quick.repeats_withheld, expected.repeats_withheld);
        assert_ne!(quick.screen_id, full.screen_id);
        assert!(full.elements[0].handle.is_some());
        assert!(quick.elements[0].value.is_none());
    }
}
