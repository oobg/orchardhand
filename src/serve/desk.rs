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
    collections::{HashMap, VecDeque},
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
    access::{Access, Caller, DISCONNECTED, NO_PERMISSION, Need, TAKEN},
    live::{Live, Working},
    state::is_bundle_id,
};
use crate::{
    control::{
        Connect, Control, Direction, Expect, Fault, Field, Front, HiddenApp, Launch, Limits, Link,
        Method, Outcome, Press, Reason, Report, Scroll, Shot, ShotId, Tap, Target, Type,
        keys::Layout,
    },
    phone::Point,
};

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
        capture: Option<u64>,
    },
    Type {
        text: String,
        keyboard: Layout,
        capture: u64,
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
                taken_over: false,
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
    /// It was stopped or refused because the owner has taken control.
    pub taken_over: bool,
}

struct Job {
    caller: Caller,
    order: Order,
    reply: oneshot::Sender<Answer>,
    /// How often the owner had taken control when it was asked for.
    takes: u64,
    /// Its number among the events, unless it only looks.
    input: Option<u64>,
    _place: Place,
}

impl Job {
    fn finish(self, live: &Live, answer: Answer) {
        live.ended(self.input, &answer);
        let _ = self.reply.send(answer);
    }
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

    fn all(&self) -> usize {
        self.counts().values().sum()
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
    access: Arc<dyn Access>,
    live: Live,
    places: Places,
    closing: CancellationToken,
    /// Whether nothing is held down any more, once it is closed.
    released: Arc<AtomicBool>,
    stopped: CancellationToken,
}

impl Desk {
    /// The connection that `phone` makes is opened at once and stays open. While
    /// the owner has control, that waits until an agent may ask for something.
    pub fn open<C: Connect>(
        phone: impl FnOnce() -> C + Send + 'static,
        access: Arc<dyn Access>,
        limits: Limits,
    ) -> std::io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<Job>(QUEUE);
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
        std::thread::Builder::new()
            .name("desk".into())
            .stack_size(crate::STACK_SIZE)
            .spawn(move || {
                let _guard = guard; // also reports a panic
                runtime.block_on(async {
                    let mut worker = Worker {
                        phone: Some(phone),
                        queue,
                        waiting: VecDeque::new(),
                        access,
                        live,
                        stopped_for: None,
                        looked: HashMap::new(),
                        limits,
                        control: None,
                        trust: Cell::new(false),
                        captures: HashMap::new(),
                        numbers: 0,
                        latest: None,
                        dead: false,
                    };
                    if worker.access.takes().is_ok_and(|(_, taken)| !taken) {
                        worker.control();
                    }
                    while !worker.dead && !close.is_cancelled() {
                        worker.notice_take().await;
                        let job = tokio::select! {
                            biased;
                            () = close.cancelled() => break,
                            job = worker.next() => job,
                            () = sleep(WATCH) => continue,
                        };
                        let Some(job) = job else { break };
                        worker.handle(job, &close).await;
                    }
                    worker.queue.close();
                    while let Ok(job) = worker.queue.try_recv() {
                        worker.waiting.push_back(job);
                    }
                    for job in worker.waiting.drain(..) {
                        let answer = job.order.failed(false, "the server is stopping");
                        job.finish(&worker.live, answer);
                    }
                    let_go.store(worker.let_go().await, Ordering::SeqCst);
                });
            })?;
        Ok(Self {
            jobs,
            access: asked,
            live: shown,
            places: Places::default(),
            closing,
            released,
            stopped,
        })
    }

    /// What happens right now.
    pub fn live(&self) -> &Live {
        &self.live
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
        let _ = timeout(2 * LET_GO + Duration::from_secs(1), self.stopped()).await;
        self.released.load(Ordering::SeqCst)
    }

    pub async fn submit(&self, caller: Caller, order: Order) -> Answer {
        let input = self.live.queued(&caller, &order);
        let lost = order.failed(true, "the server stopped while working on this");
        match self.enter(caller, order, input) {
            Ok(answer) => answer.await.unwrap_or(lost),
            Err(refused) => {
                self.live.ended(input, &refused);
                refused
            }
        }
    }

    /// Puts a request into the queue, or says why not.
    fn enter(
        &self,
        caller: Caller,
        order: Order,
        input: Option<u64>,
    ) -> Result<oneshot::Receiver<Answer>, Answer> {
        let takes = match self.access.takes() {
            Ok((takes, false)) => takes,
            // Not even into the queue, which may be busy letting go.
            Ok((_, true)) => return Err(refuse(&*self.access, &caller, &order, TAKEN, true)),
            Err(why) => return Err(refuse(&*self.access, &caller, &order, &why, false)),
        };
        let Some(place) = self.places.take(&caller.connection) else {
            return Err(order.failed(false, TOO_MANY));
        };
        let (reply, answer) = oneshot::channel();
        let job = Job {
            caller,
            order,
            reply,
            takes,
            input,
            _place: place,
        };
        match self.jobs.try_send(job) {
            Ok(()) => Ok(answer),
            Err(mpsc::error::TrySendError::Full(job)) => Err(job
                .order
                .failed(false, "too many requests are waiting for the iPhone")),
            Err(mpsc::error::TrySendError::Closed(job)) => {
                Err(job.order.failed(false, "the server stopped"))
            }
        }
    }
}

/// The newest picture of one agent, which its inputs rely on.
struct Capture {
    number: u64,
    shot: ShotId,
    front: Front,
    at: Instant,
    /// How often the owner had taken control by then.
    takes: u64,
}

struct Worker<F> {
    /// Until it is used.
    phone: Option<F>,
    queue: mpsc::Receiver<Job>,
    /// Taken out of the queue already. They come first.
    waiting: VecDeque<Job>,
    access: Arc<dyn Access>,
    live: Live,
    /// The take that everything before was stopped for.
    stopped_for: Option<u64>,
    /// After which take each connection last saw the screen.
    looked: HashMap<String, u64>,
    limits: Limits,
    control: Option<Control>,
    /// The owner's choice for hidden apps, as the control module knows it.
    trust: Cell<bool>,
    /// By connection. Nobody else sent an input since any of them.
    captures: HashMap<String, Capture>,
    numbers: u64,
    /// The only picture that the control module accepts.
    latest: Option<ShotId>,
    /// The control module broke down. Only a restart helps.
    dead: bool,
}

/// About the request that is running.
struct Run<'a> {
    caller: &'a Caller,
    order: &'a Order,
    takes: u64,
    input: Option<u64>,
    /// Whether the control module has the input.
    given: &'a Cell<bool>,
    /// How the input ended.
    ended: &'a Cell<Option<Outcome>>,
    /// Only that is still of interest.
    stopping: &'a Cell<bool>,
    /// Nobody knows which app is in front, and the owner accepts that.
    unchecked: &'a Cell<bool>,
    /// The apps that this is about. The owner can protect one at any time.
    apps: &'a RefCell<Vec<String>>,
}

const HIDDEN: &str = "blocked: this iPhone does not say which app is in front, so it could be one \
that the user protects. Only the user can allow this, on the computer that runs ohand";
const PROTECTED: &str =
    "blocked: the user protects the app that is in front. Ask the user to do this step";
const HELD: &str = "The iPhone did not confirm that the finger or key was lifted";
const CHANGED: &str =
    "the app in front is no longer the one in that capture. Take a new screenshot";

/// Answers a request that never got its turn.
fn refuse(access: &dyn Access, caller: &Caller, order: &Order, why: &str, taken: bool) -> Answer {
    let mut answer = order.failed(false, why);
    let mut result = result_name(&answer).to_owned();
    if taken {
        mark_taken(&mut answer, &mut result);
    }
    access.record(caller, order.name(), &result);
    answer
}

fn mark_taken(answer: &mut Answer, result: &mut String) {
    if let Answer::Acted(acted) = answer {
        acted.taken_over = true;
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
    queue: &mut mpsc::Receiver<Job>,
    waiting: &mut VecDeque<Job>,
) {
    while let Ok(job) = queue.try_recv() {
        waiting.push_back(job);
    }
    for job in std::mem::take(waiting) {
        if is_taken_over(access, job.takes) {
            let answer = refuse(access, &job.caller, &job.order, TAKEN, true);
            job.finish(live, answer);
        } else {
            waiting.push_back(job);
        }
    }
}

/// Stops everything that the control module still does. `false` when the iPhone
/// did not confirm that nothing is held down.
async fn stop(control: &Control) -> bool {
    timeout(LET_GO, control.stop()).await == Ok(true)
}

impl<C: Connect, F: FnOnce() -> C> Worker<F> {
    async fn next(&mut self) -> Option<Job> {
        match self.waiting.pop_front() {
            Some(job) => Some(job),
            None => self.queue.recv().await,
        }
    }

    /// Asks what the apps are called, once, without waiting for the answer.
    fn ask_names(&self, taken: bool) {
        let Some(control) = self.control.as_ref().filter(|c| !taken && is_connected(c)) else {
            return;
        };
        if self.live.should_ask_names() {
            let (control, live) = (control.clone(), self.live.clone());
            tokio::spawn(async move { live.name_apps(control.apps().await.ok()) });
        }
    }

    /// Stops whatever is left when the owner has taken control, and says so.
    async fn notice_take(&mut self) {
        self.live.connected(self.control.as_ref().map(is_connected));
        let Ok((takes, taken)) = self.access.takes() else {
            return;
        };
        self.live.control(taken);
        self.ask_names(taken);
        if self.stopped_for == Some(takes) {
            return;
        }
        drop_waiting(
            &*self.access,
            &self.live,
            &mut self.queue,
            &mut self.waiting,
        );
        self.captures.clear();
        // Without a connection nothing can be held down.
        let released = match &self.control {
            Some(control) => stop(control).await,
            None => true,
        };
        self.stopped_for = Some(takes);
        self.access.let_go(takes, released);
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
        let (access, takes) = (self.access.clone(), *takes);
        let early = if reply.is_closed() {
            Err("the agent left".into())
        } else {
            check_allowed(&*access, caller, order.need(), takes)
        };
        if let Err(why) = early {
            let taken = is_taken_over(&*access, takes);
            let answer = refuse(&*access, caller, order, &why, taken);
            job.finish(&self.live, answer);
            return;
        }
        self.live.work(Some(Working {
            agent: caller.app.clone(),
            input: *input,
        }));
        let (given, unchecked) = (Cell::new(false), Cell::new(false));
        let (ended, stopping) = (Cell::new(None), Cell::new(false));
        let apps = RefCell::new(Vec::new());
        let run = Run {
            caller,
            order,
            takes,
            input: *input,
            given: &given,
            ended: &ended,
            stopping: &stopping,
            unchecked: &unchecked,
            apps: &apps,
        };
        let control = self.control();
        let refused = async {
            loop {
                self.live.connected(Some(is_connected(&control)));
                if let Err(why) = check_allowed(&*access, caller, order.need(), takes) {
                    break why;
                }
                if let Err(why) = check_protected(&*access, &apps.borrow()) {
                    break why;
                }
                if !update_trust(&*access, &control, &self.trust) && unchecked.get() {
                    break HIDDEN.into();
                }
                sleep(WATCH).await;
            }
        };
        let mut hands = Hands {
            phone: &control,
            access: &*access,
            live: &self.live,
            limits: &self.limits,
            captures: &mut self.captures,
            looked: &mut self.looked,
            numbers: &mut self.numbers,
            latest: &mut self.latest,
            dead: &mut self.dead,
        };
        let mut work = Box::pin(hands.work(&run, reply));
        let answer = tokio::select! {
            biased;
            why = refused => Err(why),
            () = close.cancelled() => Err("the server is stopping".into()),
            () = sleep(LONGEST) => Err("the iPhone did not answer in time".into()),
            answer = &mut work => Ok(answer),
        };
        let mut held = false;
        let mut answer = match answer {
            Ok(answer) => answer,
            Err(mut why) => {
                // Before letting go, which can take a while.
                self.live
                    .control(access.takes().is_ok_and(|(_, taken)| taken));
                drop_waiting(&*access, &self.live, &mut self.queue, &mut self.waiting);
                if given.get() {
                    stopping.set(true);
                    let released = if ended.get().is_some() {
                        stop(&control).await
                    } else {
                        // Its own report says best whether anything went out.
                        tokio::join!(stop(&control), timeout(LET_GO, &mut work)).0
                    };
                    held = !released;
                    if held {
                        why = format!("{why}. {HELD}");
                    }
                }
                let mut answer = order.failed(given.get(), why);
                if let (Answer::Acted(acted), Some(outcome)) = (&mut answer, ended.get()) {
                    acted.outcome = outcome;
                }
                answer
            }
        };
        drop(work);
        if stopping.get() {
            self.captures.clear();
        }
        let mut result = result_name(&answer).to_owned();
        let stopped = !matches!(result.as_str(), "ok" | "sent");
        if stopped && is_taken_over(&*access, takes) {
            mark_taken(&mut answer, &mut result);
        }
        if unchecked.get() {
            result.push_str(" (app not checked)");
        }
        if held {
            result.push_str(" (may still be pressed)");
            eprintln!("warning: {HELD}. Check its screen");
        }
        access.record(caller, order.name(), &result);
        self.live.work(None);
        job.finish(&self.live, answer);
    }

    /// The control module, which connects as soon as it is started.
    fn control(&mut self) -> Control {
        if let Some(phone) = self.phone.take() {
            let trust = self.access.trusts_captures() == Ok(true);
            self.trust.set(trust);
            let control =
                Control::start_with(phone(), self.limits.clone(), hidden_app(trust), &say);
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

fn say(message: &str) {
    eprintln!("warning: {message}");
}

fn hidden_app(trust: bool) -> HiddenApp {
    if trust {
        HiddenApp::TrustCapture
    } else {
        HiddenApp::Refuse
    }
}

/// Passes on the owner's current choice, and returns it. A running input follows
/// it from its next step.
fn update_trust(access: &dyn Access, control: &Control, known: &Cell<bool>) -> bool {
    let trust = access.trusts_captures() == Ok(true);
    if known.replace(trust) != trust {
        control.set_hidden(hidden_app(trust), &say);
    }
    trust
}

fn check_protected(access: &dyn Access, apps: &[String]) -> Result<(), String> {
    for app in apps {
        if access.is_protected(app)? {
            return Err(PROTECTED.into());
        }
    }
    Ok(())
}

/// Carries out one request.
struct Hands<'a> {
    phone: &'a Control,
    access: &'a dyn Access,
    live: &'a Live,
    limits: &'a Limits,
    captures: &'a mut HashMap<String, Capture>,
    looked: &'a mut HashMap<String, u64>,
    numbers: &'a mut u64,
    latest: &'a mut Option<ShotId>,
    dead: &'a mut bool,
}

impl Hands<'_> {
    async fn work(&mut self, run: &Run<'_>, reply: &oneshot::Sender<Answer>) -> Answer {
        let result = match run.order {
            Order::Status => Ok(Answer::Status(self.status(run).await)),
            Order::Screenshot => self.screenshot(run).await.map(Answer::View),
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
        let mut status = match not_yet {
            Some(why) => why,
            None => match self.front(run).await {
                Ok(Front::Locked) => LOCKED.into(),
                Ok(Front::Hidden) => "ready, but the iPhone does not say which app is in front. \
                                      Name a new capture for every action, within 30 seconds"
                    .into(),
                Ok(_) => "ready".into(),
                Err(why) => why,
            },
        };
        if self.access.trusts_captures() == Ok(true) {
            status.push_str(
                ". The user allows inputs that rely on a capture alone, which cannot be kept away \
                 from protected apps",
            );
        }
        status
    }

    /// What is in front, unless it is or could be a protected app.
    async fn front(&mut self, run: &Run<'_>) -> Result<Front, String> {
        let front = self.phone.front().await.map_err(|reason| {
            *self.dead = reason == Reason::Stopped;
            explain(&reason)
        })?;
        run.apps.borrow_mut().clear();
        match &front {
            Front::App(id) => {
                check_protected(self.access, std::slice::from_ref(id))?;
                run.apps.borrow_mut().push(id.clone());
                Ok(front)
            }
            Front::Home | Front::Locked => Ok(front),
            Front::Hidden => {
                if !self.access.trusts_captures()? {
                    return Err(HIDDEN.into());
                }
                // Then the agent's own look at the screen is the only check.
                self.access.permit(run.caller, Need::Look)?;
                run.unchecked.set(true);
                Ok(front)
            }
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

    async fn capture(&mut self) -> Result<Shot, Reason> {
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

    async fn act(
        &mut self,
        run: &Run<'_>,
        reply: &oneshot::Sender<Answer>,
    ) -> Result<Acted, String> {
        let named = match run.order {
            Order::Tap { capture, .. }
            | Order::Scroll { capture, .. }
            | Order::Type { capture, .. } => Some(*capture),
            Order::Open { capture, .. } => *capture,
            Order::Status | Order::Screenshot => None,
        };
        let front = self.front(run).await?;
        if front == Front::Locked {
            return Err(LOCKED.into());
        }
        let seen = match named {
            None if front == Front::Hidden => {
                return Err(UNNAMED.into());
            }
            None => {
                self.check_looked(run)?;
                None
            }
            Some(number) => Some(self.seen(run, number, &front).await?),
        };
        let opened = match run.order {
            Order::Open { app, .. } => Some(self.app_to_open(run, app).await?),
            _ => None,
        };
        match (&opened, &front) {
            (Some(app), _) | (None, Front::App(app)) => self.live.aim(run.input, app),
            _ => {}
        }
        // The control module compares this again right before every input.
        let expect = Some(match &front {
            Front::App(id) => Expect::App(id.clone()),
            Front::Home => Expect::Home,
            // No app has this ID, so it stops when the iPhone does name one.
            _ => Expect::App("hidden".into()),
        });
        if reply.is_closed() {
            return Err("the agent left".into());
        }
        check_allowed(self.access, run.caller, Need::Act, run.takes)?;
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
                    settle: show,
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
            Order::Status | Order::Screenshot => return Err("this is not an action".into()),
        };
        run.ended.set(Some(report.outcome));
        if run.stopping.get() {
            return Err("it was stopped".into());
        }
        Ok(self.outcome(run, &front, report).await)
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
        let capture = self
            .captures
            .get(&run.caller.connection)
            .filter(|c| c.number == number && c.takes == run.takes)
            .ok_or(NOT_NEWEST)?;
        if capture.front != *front {
            return Err(CHANGED.into());
        }
        let longest = match front {
            Front::Hidden => self.limits.seen_hidden,
            _ => self.limits.seen,
        };
        if capture.at.elapsed() > longest {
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
                return Err(NO_SUCH_APP.into());
            }
            Err(reason) => return Err(explain(&reason)),
        };
        if self.access.is_protected(&id)? {
            return Err(PROTECTED_TO_OPEN.into());
        }
        run.apps.borrow_mut().push(id.clone());
        Ok(id)
    }

    /// What the agent learns about an input, with a picture where possible.
    async fn outcome(&mut self, run: &Run<'_>, before: &Front, report: Report) -> Acted {
        let mut acted = Acted {
            outcome: report.outcome,
            detail: report.reason.as_ref().map(explain),
            view: None,
            taken_over: false,
        };
        if report.outcome == Outcome::NotSent {
            return acted;
        }
        // It can also stop saying so while an input runs.
        let hidden = matches!(
            report.reason,
            Some(Reason::AppNotChecked | Reason::AppHidden)
        );
        if hidden || report.front == Some(Front::Hidden) {
            run.unchecked.set(true);
        }
        let opened = matches!(run.order, Order::Open { .. });
        if report.outcome == Outcome::Unknown || *before == Front::Hidden || opened {
            self.captures.clear();
        } else {
            // The others have not seen what this one did.
            let own = &run.caller.connection;
            self.captures.retain(|connection, _| connection == own);
        }
        let opened = opened && report.outcome == Outcome::Sent;
        let may_look = self.access.permit(run.caller, Need::Look).is_ok();
        let at = Instant::now();
        let shot = match report.capture {
            Some(shot) => {
                *self.latest = Some(shot.id);
                self.captures.clear();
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
const NOT_NEWEST: &str = "that is not your newest capture. Take a new screenshot";
const NOT_LOOKED: &str = "the user had control of the iPhone. Take a new screenshot first";
const LOOK_FIRST: &str =
    "an earlier input may or may not have arrived. Take a new screenshot first";
const UNNAMED: &str = "this iPhone does not say which app is in front, so name a new capture";
const NO_SUCH_APP: &str = "no single installed app has this name. Give its bundle ID, such as \
com.apple.calculator";
const PROTECTED_TO_OPEN: &str = "blocked: the user protects this app. Ask the user to do this";
const TOO_MANY: &str = "too many of your requests are waiting. Send one after the other";

/// Reasons that tell the agent what to do, and what the owner reads instead.
const FOR_OWNER: [(&str, &str); 14] = [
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
        UNNAMED,
        "The agent did not say which picture of the screen it used.",
    ),
    (NO_SUCH_APP, "No single installed app has this name."),
    (PROTECTED, "You protect the app that is in front."),
    (PROTECTED_TO_OPEN, "You protect this app."),
    (HIDDEN, "The iPhone does not say which app is in front."),
    (LOCKED, "The iPhone is locked."),
    (TOO_MANY, "The agent sent too many requests at once."),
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

fn result_name(answer: &Answer) -> &'static str {
    match answer {
        Answer::Status(_) | Answer::View(_) => "ok",
        Answer::Failed(_) => "failed",
        Answer::Acted(acted) => match acted.outcome {
            Outcome::Sent => "sent",
            Outcome::NotSent => "not_sent",
            Outcome::Unknown => "unknown",
        },
    }
}

/// For the agent. The control module's own words may name the app in front,
/// which could be a protected one.
fn explain(reason: &Reason) -> String {
    match reason {
        Reason::WrongApp { .. } => CHANGED.into(),
        Reason::NotInFront(_) => "the app was opened, but something else is in front".into(),
        Reason::MayBeCovered | Reason::NeedsNewCapture => OLD.into(),
        Reason::AppHidden => HIDDEN.into(),
        Reason::LookFirst => LOOK_FIRST.into(),
        reason => reason.to_string(),
    }
}
