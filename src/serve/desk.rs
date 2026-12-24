//! Hands requests to the iPhone one at a time, and decides for each one whether
//! the owner allows it.
//!
//! An agent that disconnects drops its HTTP request at any moment. Work that
//! already started goes on, so that its result is in the activity log. Only the
//! owner, by pausing or disconnecting, stops started work. The control module
//! then lifts the finger or key that is still down.

use std::{cell::Cell, sync::Arc, time::Duration};

use tokio::{
    sync::{mpsc, oneshot},
    time::{Instant, sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use super::access::{Access, Caller, Need};
use crate::{
    control::{
        Connect, Control, Direction, Expect, Field, Front, HiddenApp, Launch, Limits, Link, Method,
        Outcome, Press, Reason, Report, Scroll, Shot, ShotId, Tap, Target, Type, keys::Layout,
    },
    phone::Point,
};

const QUEUE: usize = 8;
/// How often a running request looks whether it may still run.
const WATCH: Duration = Duration::from_millis(100);
/// The control module has its own limits. This one is for when they fail.
const LONGEST: Duration = Duration::from_secs(240);
/// An app needs a moment to draw itself.
const OPENING: Duration = Duration::from_secs(1);
/// How long letting go of the iPhone may take when the server stops.
const LET_GO: Duration = Duration::from_secs(5);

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
        bundle_id: String,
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
}

struct Job {
    caller: Caller,
    order: Order,
    reply: oneshot::Sender<Answer>,
}

#[derive(Clone)]
pub struct Desk {
    jobs: mpsc::Sender<Job>,
    closing: CancellationToken,
    stopped: CancellationToken,
}

impl Desk {
    /// `phone` makes a new way to connect to the iPhone. The connection is
    /// opened at once and stays open.
    pub fn open<C: Connect>(
        phone: impl Fn() -> C + Send + 'static,
        access: Arc<dyn Access>,
        limits: Limits,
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
        std::thread::Builder::new()
            .name("desk".into())
            .stack_size(crate::STACK_SIZE)
            .spawn(move || {
                let _guard = guard; // also reports a panic
                runtime.block_on(async {
                    let mut worker = Worker {
                        phone,
                        access,
                        limits,
                        control: None,
                        newest: None,
                        captures: 0,
                        dead: false,
                    };
                    worker.control();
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
                    worker.let_go().await;
                });
            })?;
        Ok(Self {
            jobs,
            closing,
            stopped,
        })
    }

    /// Ends when no more requests can be handled.
    pub async fn stopped(&self) {
        self.stopped.cancelled().await;
    }

    /// Stops what is running and waits until nothing is held down any more.
    pub async fn close(&self) {
        self.closing.cancel();
        let _ = timeout(LET_GO + Duration::from_secs(1), self.stopped()).await;
    }

    pub async fn submit(&self, caller: Caller, order: Order) -> Answer {
        let (reply, answer) = oneshot::channel();
        let lost = order.failed(true, "the server stopped while working on this");
        let job = Job {
            caller,
            order,
            reply,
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

/// The newest picture. Inputs rely on it, and only the agent that got it may
/// name it.
struct Capture {
    number: u64,
    shot: ShotId,
    connection: String,
    front: Front,
    at: Instant,
}

struct Worker<F> {
    phone: F,
    access: Arc<dyn Access>,
    limits: Limits,
    /// With the owner's choice it was started with.
    control: Option<(bool, Control)>,
    newest: Option<Capture>,
    captures: u64,
    /// The control module broke down. Only a restart helps.
    dead: bool,
}

/// About the request that is running.
struct Run<'a> {
    caller: &'a Caller,
    order: &'a Order,
    /// Whether the iPhone may have received something.
    given: &'a Cell<bool>,
    /// Nobody knows which app is in front, and the owner accepts that.
    unchecked: &'a Cell<bool>,
}

const HIDDEN: &str = "blocked: this iPhone does not say which app is in front, so it could be one \
that the user protects. Only the user can allow this, on the computer that runs ohand";
const PROTECTED: &str =
    "blocked: the user protects the app that is in front. Ask the user to do this step";
const CHANGED: &str =
    "the app in front is no longer the one in that capture. Take a new screenshot";

impl<C: Connect, F: Fn() -> C> Worker<F> {
    async fn handle(&mut self, job: Job, close: &CancellationToken) {
        let Job {
            caller,
            order,
            reply,
        } = &job;
        let (given, unchecked) = (Cell::new(false), Cell::new(false));
        let access = self.access.clone();
        let run = Run {
            caller,
            order,
            given: &given,
            unchecked: &unchecked,
        };
        let refused = async {
            loop {
                if let Err(why) = access.permit(caller, order.need()) {
                    break why;
                }
                if unchecked.get() && access.trusts_captures() != Ok(true) {
                    break HIDDEN.into();
                }
                sleep(WATCH).await;
            }
        };
        // Leaving this early drops the call to the control module, which then
        // stops within a moment and lets go of whatever is down.
        let answer = tokio::select! {
            biased;
            why = refused => Err(why),
            () = close.cancelled() => Err("the server is stopping".into()),
            () = sleep(LONGEST) => Err("the iPhone did not answer in time".into()),
            answer = self.work(&run, reply) => Ok(answer),
        };
        let answer = answer.unwrap_or_else(|why| {
            if given.get() {
                self.newest = None;
            }
            order.failed(given.get(), why)
        });
        let mut result = result_name(&answer).to_owned();
        if unchecked.get() {
            result.push_str(" (app not checked)");
        }
        access.record(caller, order.name(), &result);
        let _ = job.reply.send(answer);
    }

    /// The control module, started again when the owner changed their mind.
    fn control(&mut self) -> Control {
        let trust = self.access.trusts_captures() == Ok(true);
        if let Some((started_with, control)) = &self.control
            && *started_with == trust
        {
            return control.clone();
        }
        self.control = None;
        self.newest = None;
        let hidden = if trust {
            HiddenApp::TrustCapture
        } else {
            HiddenApp::Refuse
        };
        let say = |message: &str| eprintln!("warning: {message}");
        let control = Control::start_with((self.phone)(), self.limits.clone(), hidden, &say);
        self.control = Some((trust, control.clone()));
        control
    }

    /// An answer proves that the last input is over and nothing is held down.
    async fn let_go(&self) {
        if let Some((_, control)) = &self.control
            && matches!(control.link(), Link::Up | Link::Quiet)
        {
            let _ = timeout(LET_GO, control.front()).await;
        }
    }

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
        let not_yet = match self.control().link() {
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
        let front = self.control().front().await.map_err(|reason| {
            self.dead = reason == Reason::Stopped;
            explain(&reason)
        })?;
        match &front {
            Front::App(id) if self.access.is_protected(id)? => Err(PROTECTED.into()),
            Front::App(_) | Front::Home | Front::Locked => Ok(front),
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
        let shot = self.control().capture().await;
        let shot = shot.map_err(|reason| explain(&reason))?;
        self.view(run, before, shot, at).await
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
        self.newest = None;
        let after = self.front(run).await?;
        if after != before {
            return Err("the app in front changed while the picture was taken. Try again".into());
        }
        self.captures += 1;
        let app = match &after {
            Front::App(id) => Some(id.clone()),
            Front::Home => Some("the Home Screen".into()),
            Front::Locked => Some("the lock screen".into()),
            _ => None,
        };
        self.newest = Some(Capture {
            number: self.captures,
            shot: shot.id,
            connection: run.caller.connection.clone(),
            front: after,
            at,
        });
        Ok(View {
            png: shot.png,
            capture: self.captures,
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
        if let Order::Open { bundle_id, .. } = run.order {
            // The control module also takes names of apps, which nobody could
            // compare with the protected ones.
            if !is_bundle_id(bundle_id) {
                return Err("give the app's bundle ID, such as com.apple.calculator".into());
            }
            if self.access.is_protected(bundle_id)? {
                return Err("blocked: the user protects this app. Ask the user to do this".into());
            }
        }
        let front = self.front(run).await?;
        if front == Front::Locked {
            return Err(LOCKED.into());
        }
        let seen = match named {
            None if front == Front::Hidden => {
                return Err(
                    "this iPhone does not say which app is in front, so name a new capture".into(),
                );
            }
            None => None,
            Some(number) => {
                let capture = self
                    .newest
                    .as_ref()
                    .filter(|c| c.number == number && c.connection == run.caller.connection)
                    .ok_or("that is not your newest capture. Take a new screenshot")?;
                if capture.front != front {
                    return Err(CHANGED.into());
                }
                if front == Front::Hidden && capture.at.elapsed() > self.limits.seen_hidden {
                    return Err(OLD.into());
                }
                Some(capture.shot)
            }
        };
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
        self.access.permit(run.caller, Need::Act)?;
        let control = self.control();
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
            Order::Open { bundle_id, .. } => {
                let app = Launch {
                    app: bundle_id,
                    ..Launch::default()
                };
                control.open(app).await
            }
            Order::Status | Order::Screenshot => return Err("this is not an action".into()),
        };
        Ok(self.outcome(run, &control, &front, report).await)
    }

    /// What the agent learns about an input, with a picture where possible.
    async fn outcome(
        &mut self,
        run: &Run<'_>,
        control: &Control,
        before: &Front,
        report: Report,
    ) -> Acted {
        let mut acted = Acted {
            outcome: report.outcome,
            detail: report.reason.as_ref().map(explain),
            view: None,
        };
        if report.outcome == Outcome::NotSent {
            return acted;
        }
        if report.outcome == Outcome::Unknown || *before == Front::Hidden {
            self.newest = None; // good for one input
        }
        let opened = matches!(run.order, Order::Open { .. }) && report.outcome == Outcome::Sent;
        let may_look = self.access.permit(run.caller, Need::Look).is_ok();
        let at = Instant::now();
        let shot = match report.capture {
            Some(shot) => {
                self.newest = None; // there is a newer one now
                Some(shot)
            }
            None if opened && may_look => {
                sleep(OPENING).await;
                control.capture().await.ok()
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
        Reason::LookFirst => "an earlier input may or may not have arrived. Take a new \
                              screenshot first"
            .into(),
        reason => reason.to_string(),
    }
}

/// Exactly what the control module uses as it is.
fn is_bundle_id(app: &str) -> bool {
    app.contains('.')
        && app
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
}
