//! Hands requests to the iPhone one at a time, and decides for each one whether
//! the owner allows it.
//!
//! An agent that disconnects drops its HTTP request at any moment. Work that
//! already started goes on, so that its result is in the activity log. Only the
//! owner, by pausing, disconnecting or protecting the app, stops started work. The
//! control module then lifts the finger or key that is still down.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::{
    sync::{mpsc, oneshot},
    time::{Instant, sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use super::{
    access::{Access, Caller, Need},
    state::is_bundle_id,
};
use crate::{
    cli::saved,
    control::{
        Connect, Control, Direction, Expect, Fault, Field, Front, Launch, Limits, Link, Method,
        Outcome, Press, Reason, Report, Scroll, Shot, ShotId, Tap, Target, Type, Wait,
        keys::Layout,
    },
    phone::Point,
};

mod batch;

use batch::Progress;
pub use batch::{Batched, Move, Stopped};

/// Requests that wait or run, of all agents and of one connection.
const QUEUE: usize = 32;
const QUEUE_OF_ONE: usize = 4;
/// How often a running request looks whether it may still run.
const WATCH: Duration = Duration::from_millis(100);
/// The control module has its own limits. This one is for when they fail.
const LONGEST: Duration = Duration::from_secs(240);
/// An app needs a moment to draw itself.
const OPENING: Duration = Duration::from_secs(1);
/// How long letting go of the iPhone may take. One finger or key can take 6
/// seconds, and there are at most two.
const LET_GO: Duration = Duration::from_secs(15);

/// `capture` is the number of the picture that the agent decided on.
#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    Status,
    Screenshot,
    Tap {
        at: Point,
        press: Press,
        capture: u64,
        /// Answer with a picture of the result.
        show: bool,
    },
    Scroll {
        direction: Direction,
        capture: u64,
    },
    Open {
        /// A bundle ID or the exact name of an installed app.
        app: String,
    },
    Type {
        text: String,
        keyboard: Layout,
        capture: u64,
    },
    Batch {
        steps: Vec<Move>,
        /// Needed for taps and scrolls.
        capture: Option<u64>,
        /// Answer with a picture of the result.
        show: bool,
    },
}

impl Order {
    /// Its name in the activity log.
    fn name(&self) -> &'static str {
        match self {
            Self::Status => "iphone_status",
            Self::Screenshot => "iphone_screenshot",
            Self::Tap { .. } => "iphone_tap",
            Self::Scroll { .. } => "iphone_scroll",
            Self::Open { .. } => "iphone_open_app",
            Self::Type { .. } => "iphone_enter_text",
            Self::Batch { .. } => "iphone_batch",
        }
    }

    fn need(&self) -> Need {
        match self {
            Self::Status | Self::Screenshot => Need::Look,
            _ => Need::Act,
        }
    }

    /// The answer when it did not work. `sent`: the iPhone may have received
    /// something.
    fn failed(&self, sent: bool, why: impl Into<String>) -> Answer {
        if let Self::Batch { steps, .. } = self {
            return Answer::Batch(Batched::failed(steps.len(), sent, why.into()));
        }
        match self.need() {
            Need::Look => Answer::Failed(why.into()),
            Need::Act => Answer::Acted(Acted {
                outcome: if sent {
                    Outcome::Unknown
                } else {
                    Outcome::NotSent
                },
                detail: Some(why.into()),
                view: None,
            }),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Answer {
    Status(String),
    View(View),
    /// Looking did not work.
    Failed(String),
    Acted(Acted),
    Batch(Batched),
}

impl Answer {
    /// What may have reached the iPhone, for requests that change something.
    fn outcome(&self) -> Option<Outcome> {
        match self {
            Self::Acted(acted) => Some(acted.outcome),
            Self::Batch(batch) => Some(batch.outcome),
            _ => None,
        }
    }

    fn shows(&self) -> bool {
        match self {
            Self::View(_) => true,
            Self::Acted(acted) => acted.view.is_some(),
            Self::Batch(batch) => batch.view.is_some(),
            _ => false,
        }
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
    pub detail: Option<String>,
    pub view: Option<View>,
}

struct Job {
    caller: Caller,
    order: Order,
    reply: oneshot::Sender<Answer>,
    _place: Place,
}

/// How many requests each connection has here.
#[derive(Clone, Default)]
struct Places(Arc<Mutex<HashMap<String, usize>>>);

/// One of them, until it is dropped.
struct Place {
    connection: String,
    all: Places,
}

impl Places {
    fn counts(&self) -> MutexGuard<'_, HashMap<String, usize>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take(&self, connection: &str) -> Option<Place> {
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
    jobs: mpsc::Sender<Job>,
    places: Places,
    closing: CancellationToken,
    /// Whether nothing is held down any more, once it is closed.
    released: Arc<AtomicBool>,
    stopped: CancellationToken,
}

impl Desk {
    /// The connection that `phone` makes is opened at once and stays open. While
    /// all agents are paused, that waits until one may ask for something.
    pub fn open<C: Connect>(
        phone: impl FnOnce() -> C + Send + 'static,
        access: Arc<dyn Access>,
        limits: Limits,
        switcher: Option<PathBuf>,
    ) -> std::io::Result<Self> {
        let (jobs, mut queue) = mpsc::channel::<Job>(QUEUE);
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
        std::thread::Builder::new()
            .name("desk".into())
            .stack_size(crate::STACK_SIZE)
            .spawn(move || {
                let _guard = guard; // also reports a panic
                runtime.block_on(async {
                    let mut worker = Worker {
                        phone: Some(phone),
                        access,
                        limits,
                        control: None,
                        captures: HashMap::new(),
                        must_look: HashSet::new(),
                        numbers: 0,
                        latest: None,
                        dead: false,
                        switcher: Switcher::new(switcher),
                    };
                    if worker.access.pauses().is_ok_and(|(_, paused)| !paused) {
                        worker.control();
                    }
                    while !worker.dead {
                        let job = tokio::select! {
                            biased;
                            () = close.cancelled() => break,
                            job = queue.recv() => job,
                        };
                        let Some(job) = job else { break };
                        worker.handle(job, &close).await;
                    }
                    queue.close();
                    while let Ok(job) = queue.try_recv() {
                        let answer = job.order.failed(false, "the server is stopping");
                        let _ = job.reply.send(answer);
                    }
                    let_go.store(worker.let_go().await, Ordering::SeqCst);
                });
            })?;
        Ok(Self {
            jobs,
            places: Places::default(),
            closing,
            released,
            stopped,
        })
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
        let _ = timeout(2 * LET_GO + Duration::from_secs(1), self.stopped()).await;
        self.released.load(Ordering::SeqCst)
    }

    pub async fn submit(&self, caller: Caller, order: Order) -> Answer {
        let Some(place) = self.places.take(&caller.connection) else {
            let why = "too many of your requests are waiting. Send one after the other";
            return order.failed(false, why);
        };
        let (reply, answer) = oneshot::channel();
        let lost = order.failed(true, "the server stopped while working on this");
        let job = Job {
            caller,
            order,
            reply,
            _place: place,
        };
        if let Err(e) = self.jobs.try_send(job) {
            return match e {
                mpsc::error::TrySendError::Full(job) => job
                    .order
                    .failed(false, "too many requests are waiting for the iPhone"),
                mpsc::error::TrySendError::Closed(job) => {
                    job.order.failed(false, "the server stopped")
                }
            };
        }
        answer.await.unwrap_or(lost)
    }
}

/// The newest picture of one agent, which its inputs rely on.
struct Capture {
    number: u64,
    shot: ShotId,
    front: Front,
    at: Instant,
    /// How often the owner had paused by then.
    pauses: u64,
}

struct Worker<F> {
    /// Until it is used.
    phone: Option<F>,
    access: Arc<dyn Access>,
    limits: Limits,
    control: Option<Control>,
    /// By connection. Nobody sent an input since any of them.
    captures: HashMap<String, Capture>,
    /// Connections that left before they learned how their input ended.
    must_look: HashSet<String>,
    numbers: u64,
    /// The only picture that the control module accepts.
    latest: Option<ShotId>,
    /// The control module broke down. Only a restart helps.
    dead: bool,
    switcher: Switcher,
}

/// Whether a command left the app switcher open before the server started. It
/// shows other apps, also protected ones, while the app from before still counts as
/// in front.
struct Switcher {
    folder: Option<PathBuf>,
    is_open: bool,
    /// What counted as in front at first.
    under: Option<Front>,
}

impl Switcher {
    fn new(folder: Option<PathBuf>) -> Self {
        Self {
            is_open: folder.as_deref().is_some_and(saved::in_switcher),
            folder,
            under: None,
        }
    }

    /// Something else in front means that the owner left it.
    fn saw(&mut self, front: &Front) {
        if !self.is_open || !matches!(front, Front::App(_) | Front::Home) {
            return;
        }
        if self.under.get_or_insert_with(|| front.clone()) != front {
            self.left();
        }
    }

    fn left(&mut self) {
        if std::mem::take(&mut self.is_open)
            && let Some(folder) = &self.folder
        {
            saved::left_switcher(folder);
        }
    }
}

/// About the request that is running.
struct Run<'a> {
    caller: &'a Caller,
    order: &'a Order,
    /// Whether the iPhone may have received something.
    given: &'a Cell<bool>,
    /// A finger or key may still be down.
    held: &'a Cell<bool>,
    /// The apps that this is about. The owner can protect one at any time.
    apps: &'a RefCell<Vec<String>>,
    /// The protected apps when a batch began, which could lead to any app.
    keep_out: &'a RefCell<Option<Vec<String>>>,
    progress: &'a Progress,
}

const HIDDEN: &str = "blocked: this iPhone does not say which app is in front, so it could be one \
that the user protects. Ask the user to turn on Developer Mode";
const PROTECTED: &str =
    "blocked: the user protects the app that is in front. Ask the user to do this step";
const HELD: &str = "The iPhone did not confirm that the finger or key was lifted";
const LEFT: &str = "your connection ended before you learned what your last action did. Take a new \
screenshot first";
const CHANGED: &str =
    "the app in front is no longer the one in that capture. Take a new screenshot";

impl<C: Connect, F: FnOnce() -> C> Worker<F> {
    async fn handle(&mut self, job: Job, close: &CancellationToken) {
        let Job {
            caller,
            order,
            reply,
            ..
        } = &job;
        let access = self.access.clone();
        let early = if reply.is_closed() {
            Err("the agent left".into())
        } else {
            access.permit(caller, order.need())
        };
        if let Err(why) = early {
            let answer = order.failed(false, why);
            access.record(caller, order.name(), &result_name(&answer));
            let _ = job.reply.send(answer);
            return;
        }
        let (given, held) = (Cell::new(false), Cell::new(false));
        let apps = RefCell::new(Vec::new());
        let (keep_out, progress) = (RefCell::new(None), Progress::default());
        let run = Run {
            caller,
            order,
            given: &given,
            held: &held,
            apps: &apps,
            keep_out: &keep_out,
            progress: &progress,
        };
        let control = self.control();
        let refused = async {
            loop {
                if let Err(why) = access.permit(caller, order.need()) {
                    break why;
                }
                if let Err(why) = check_protected(&*access, &apps.borrow()) {
                    break why;
                }
                if let Err(why) = check_kept_out(&*access, keep_out.borrow().as_deref()) {
                    break why;
                }
                sleep(WATCH).await;
            }
        };
        let mut hands = Hands {
            phone: &control,
            access: &access,
            limits: &self.limits,
            captures: &mut self.captures,
            must_look: &self.must_look,
            numbers: &mut self.numbers,
            latest: &mut self.latest,
            dead: &mut self.dead,
            switcher: &mut self.switcher,
        };
        let answer = tokio::select! {
            biased;
            why = refused => Err(why),
            () = close.cancelled() => Err("the server is stopping".into()),
            () = sleep(LONGEST) => Err("the iPhone did not answer in time".into()),
            answer = hands.work(&run, reply) => Ok(answer),
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(mut why) => {
                if given.get() {
                    self.captures.clear();
                    let released = timeout(LET_GO, control.stop()).await;
                    if released != Ok(true) {
                        held.set(true);
                        why = format!("{why}. {HELD}");
                    }
                }
                match order {
                    Order::Batch { steps, .. } if given.get() => {
                        Answer::Batch(progress.cut(steps, why))
                    }
                    order => order.failed(given.get(), why),
                }
            }
        };
        let mut result = result_name(&answer);
        if held.get() {
            result.push_str(" (may still be pressed)");
            eprintln!("warning: {HELD}. Check its screen");
        }
        access.record(caller, order.name(), &result);
        let shown = answer.shows();
        let connection = caller.connection.clone();
        if let Err(answer) = job.reply.send(answer) {
            // It has not seen the picture, and does not know about its input.
            self.captures.remove(&connection);
            if answer.outcome().is_some_and(|o| o != Outcome::NotSent) {
                self.must_look.insert(connection);
            }
        } else if shown {
            self.must_look.remove(&connection);
        }
    }

    /// The control module, which connects as soon as it is started.
    fn control(&mut self) -> Control {
        if let Some(phone) = self.phone.take() {
            let control = Control::start(phone(), self.limits.clone());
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

fn check_protected(access: &dyn Access, apps: &[String]) -> Result<(), String> {
    for app in apps {
        if access.is_protected(app)? {
            return Err(PROTECTED.into());
        }
    }
    Ok(())
}

/// Ends a batch when the owner protects another app.
fn check_kept_out(access: &dyn Access, kept_out: Option<&[String]>) -> Result<(), String> {
    let Some(kept_out) = kept_out else {
        return Ok(());
    };
    if access.protected()?.iter().all(|app| kept_out.contains(app)) {
        return Ok(());
    }
    Err("the user protected another app meanwhile".into())
}

/// Carries out one request.
struct Hands<'a> {
    phone: &'a Control,
    access: &'a Arc<dyn Access>,
    limits: &'a Limits,
    captures: &'a mut HashMap<String, Capture>,
    must_look: &'a HashSet<String>,
    numbers: &'a mut u64,
    latest: &'a mut Option<ShotId>,
    dead: &'a mut bool,
    switcher: &'a mut Switcher,
}

impl Hands<'_> {
    async fn work(&mut self, run: &Run<'_>, reply: &oneshot::Sender<Answer>) -> Answer {
        let result = match run.order {
            Order::Status => Ok(Answer::Status(self.status(run).await)),
            Order::Screenshot => self.screenshot(run).await.map(Answer::View),
            Order::Batch {
                steps,
                capture,
                show,
            } => Box::pin(self.batch(run, reply, (steps, *capture, *show)))
                .await
                .map(Answer::Batch),
            _ => self.act(run, reply).await.map(Answer::Acted),
        };
        result.unwrap_or_else(|why| run.order.failed(false, why))
    }

    /// Says nothing about what is on the screen.
    async fn status(&mut self, run: &Run<'_>) -> String {
        let not_yet = match self.phone.link() {
            Link::Up | Link::Quiet => None,
            Link::Connecting => Some("connecting to the iPhone".to_owned()),
            Link::Preparing(what) => Some(format!("connected, but not ready: {what}")),
            Link::Down { error, .. } => Some(format!("not connected, trying again: {error}")),
        };
        match not_yet {
            Some(why) => why,
            None => match self.front(run).await {
                Ok(Front::Locked) => LOCKED.into(),
                Ok(_) => "ready".into(),
                Err(why) => why,
            },
        }
    }

    /// What is in front, unless it is or could be a protected app.
    async fn front(&mut self, run: &Run<'_>) -> Result<Front, String> {
        let front = self.phone.front().await.map_err(|reason| {
            *self.dead = reason == Reason::Stopped;
            explain(&reason)
        })?;
        self.switcher.saw(&front);
        run.apps.borrow_mut().clear();
        match &front {
            Front::App(id) => {
                check_protected(&**self.access, std::slice::from_ref(id))?;
                run.apps.borrow_mut().push(id.clone());
                Ok(front)
            }
            Front::Home | Front::Locked => Ok(front),
            Front::Hidden => Err(HIDDEN.into()),
            Front::Unclear(_) => Err("blocked: it is not clear which app is in front, and it \
                                      could be one that the user protects"
                .into()),
        }
    }

    async fn screenshot(&mut self, run: &Run<'_>) -> Result<View, String> {
        let before = self.front(run).await?;
        let at = Instant::now();
        let shot = self.picture(run).await?;
        self.view(run, before, shot, at).await
    }

    /// A picture, or what the agent may know about why there is none.
    async fn picture(&mut self, run: &Run<'_>) -> Result<Shot, String> {
        let reason = match self.capture().await {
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

    /// Whether the screen could show an app that the user protects.
    fn may_be_in_switcher(&self) -> bool {
        self.switcher.is_open && !self.access.protected().is_ok_and(|apps| apps.is_empty())
    }

    async fn capture(&mut self) -> Result<Shot, Reason> {
        if self.may_be_in_switcher() {
            return Err(Reason::AppSwitcher);
        }
        let shot = self.phone.capture().await?;
        *self.latest = Some(shot.id);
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
            return Err(explain(&Reason::AppSwitcher));
        }
        let (pauses, _) = self.access.pauses()?;
        let after = self.front(run).await?;
        if after != before {
            return Err("the app in front changed while the picture was taken. Try again".into());
        }
        *self.numbers += 1;
        let app = match &after {
            Front::App(id) => Some(id.clone()),
            Front::Home => Some("the Home Screen".into()),
            Front::Locked => Some("the lock screen".into()),
            _ => None,
        };
        let capture = Capture {
            number: *self.numbers,
            shot: shot.id,
            front: after,
            at,
            pauses,
        };
        self.captures
            .retain(|_, c| c.at.elapsed() < self.limits.seen);
        self.captures.insert(run.caller.connection.clone(), capture);
        Ok(View {
            png: shot.png,
            capture: *self.numbers,
            app,
        })
    }

    async fn act(
        &mut self,
        run: &Run<'_>,
        reply: &oneshot::Sender<Answer>,
    ) -> Result<Acted, String> {
        if self.must_look.contains(&run.caller.connection) {
            return Err(LEFT.into());
        }
        let front = self.front(run).await?;
        if front == Front::Locked {
            return Err(LOCKED.into());
        }
        let seen = match run.order {
            Order::Tap { capture, .. }
            | Order::Scroll { capture, .. }
            | Order::Type { capture, .. } => Some(self.seen(run, *capture, &front).await?),
            _ => None,
        };
        let opened = match run.order {
            Order::Open { app, .. } => Some(self.app_to_open(run, app).await?),
            _ => None,
        };
        // The control module compares this again right before every input.
        let expect = Some(match &front {
            Front::App(id) => Expect::App(id.clone()),
            _ => Expect::Home,
        });
        if reply.is_closed() {
            return Err("the agent left".into());
        }
        self.access.permit(run.caller, Need::Act)?;
        let control = self.phone;
        run.given.set(true);
        let report = match run.order.clone() {
            Order::Tap {
                at, press, show, ..
            } => {
                let tap = Tap {
                    expect,
                    seen,
                    target: Target::Point(at),
                    press,
                    wait: if show { Wait::Settled } else { Wait::Checked },
                };
                control.tap(tap).await
            }
            Order::Scroll { direction, .. } => {
                let scroll = Scroll {
                    expect,
                    seen,
                    direction,
                    until: None,
                    max_steps: 1,
                };
                control.scroll(scroll).await
            }
            Order::Type { text, keyboard, .. } => {
                let text = Type {
                    expect,
                    seen,
                    text,
                    field: Field::Vouched(keyboard),
                    method: Method::Keys,
                    clear: false,
                    submit: false,
                };
                control.type_text(text).await
            }
            Order::Open { app, .. } => {
                let app = Launch {
                    app: opened.unwrap_or(app),
                    ..Launch::default()
                };
                control.open(app).await
            }
            Order::Status | Order::Screenshot | Order::Batch { .. } => {
                return Err("this is not an action".into());
            }
        };
        Ok(self.outcome(run, report).await)
    }

    /// Checks the picture that the agent decided on, and returns the one to name
    /// to the control module.
    async fn seen(&mut self, run: &Run<'_>, number: u64, front: &Front) -> Result<ShotId, String> {
        let (pauses, _) = self.access.pauses()?;
        let capture = self
            .captures
            .get(&run.caller.connection)
            .filter(|c| c.number == number && c.pauses == pauses)
            .ok_or("that is not your newest capture. Take a new screenshot")?;
        if capture.front != *front {
            return Err(CHANGED.into());
        }
        if capture.at.elapsed() > self.limits.seen {
            return Err(OLD.into());
        }
        if *self.latest == Some(capture.shot) {
            return Ok(capture.shot);
        }
        // Another agent has looked since, but nobody sent an input. The control
        // module accepts only the newest picture of all, so it needs one.
        Ok(self.picture(run).await?.id)
    }

    /// The bundle ID, unless the owner protects that app.
    async fn app_to_open(&mut self, run: &Run<'_>, app: &str) -> Result<String, String> {
        let id = match self.phone.resolve(app).await {
            Ok(id) if is_bundle_id(&id) => id,
            Ok(_) | Err(Reason::AppChoice(_)) => {
                return Err(
                    "no single installed app has this name. Give its bundle ID, such as \
                            com.apple.calculator"
                        .into(),
                );
            }
            Err(reason) => return Err(explain(&reason)),
        };
        if self.access.is_protected(&id)? {
            return Err("blocked: the user protects this app. Ask the user to do this".into());
        }
        run.apps.borrow_mut().push(id.clone());
        Ok(id)
    }

    /// What the agent learns about an input, with a picture where possible.
    async fn outcome(&mut self, run: &Run<'_>, report: Report) -> Acted {
        let mut acted = Acted {
            outcome: report.outcome,
            detail: report.reason.as_ref().map(explain),
            view: None,
        };
        if report.reason == Some(Reason::StillDown) {
            run.held.set(true);
        }
        if report.outcome == Outcome::NotSent {
            return acted;
        }
        // They show the screen as it was before this.
        self.captures.clear();
        let opened = matches!(run.order, Order::Open { .. }) && report.outcome == Outcome::Sent;
        if opened && report.reason.is_none() {
            self.switcher.left();
        }
        let may_look = self.access.permit(run.caller, Need::Look).is_ok();
        let at = Instant::now();
        let shot = match report.capture {
            Some(shot) => {
                *self.latest = Some(shot.id);
                Some(shot)
            }
            None if opened && may_look => {
                sleep(OPENING).await;
                self.capture().await.ok()
            }
            None => None,
        };
        if let (Some(shot), Some(front), true) = (shot, report.front, may_look) {
            match self.view(run, front, shot, at).await {
                Ok(view) => acted.view = Some(view),
                Err(why) => {
                    let detail = acted
                        .detail
                        .take()
                        .map_or(String::new(), |d| format!("{d}. "));
                    acted.detail = Some(format!("{detail}No picture: {why}"));
                }
            }
        }
        acted
    }
}

const LOCKED: &str = "the iPhone is locked. Ask the user to unlock it";
const OLD: &str = "that capture is too old or was already used. Take a new screenshot";

fn result_name(answer: &Answer) -> String {
    let name = match answer {
        Answer::Batch(batch) => return batch.log(),
        Answer::Status(_) | Answer::View(_) => "ok",
        Answer::Failed(_) => "failed",
        Answer::Acted(acted) => match acted.outcome {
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
        Reason::NotInFront(_) => "the app was opened, but something else is in front".into(),
        Reason::MayBeCovered => OLD.into(),
        Reason::AppHidden => HIDDEN.into(),
        Reason::KeptOut(_) => PROTECTED.into(),
        Reason::NoEarlierApp => "no earlier app is known. Open the one you mean instead".into(),
        Reason::LookFirst => "an earlier input may or may not have arrived. Take a new \
                              screenshot first"
            .into(),
        reason => reason.to_string(),
    }
}
