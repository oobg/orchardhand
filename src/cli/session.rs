//! Carries out requests on one iPhone, within the owner's rules.
//!
//! Everything goes through [`Control`], which checks the app in front and the
//! lock right before each input. A session adds what the control module does not
//! know: pausing, protected apps, and which picture the caller has seen.

use std::{
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use tokio::time::{sleep, timeout};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

use super::{
    SWIPE_SECONDS,
    answer::{
        self, Answer, Ending, Glance, Go, Installed, Key, Keyboard, Move, Noticed, Path, Press,
        Problem, Request, Step, Unchecked, Wait, Way, Why,
    },
    calls::{Calls, Measured},
    checks::{self, Kind},
    devices::Found,
    labs::{self, Used},
    links,
    logins::{self, Allowed, Went, screens},
    names, picture,
    reason::Code,
    rules::{NO_LINK, Policy, Rules},
    saved::Address,
    status::{self, Health},
    steps::{Steps, Trail},
    switcher::{Apart, Memory, Watch, Watched},
    times::Observer,
    zones::{self, Zone},
};
use crate::{
    app_link::Checked,
    check,
    control::{
        self, APPS_SILENT, Batch, BatchReport, Change, Connect, Control, Direction, Expect, Field,
        Front, Gate, Gesture, Halt, KeyPress, Launch, Limits, Link, Method, Moves, Next, Outcome,
        Reason, Report, RowReport, Say, Scroll, Shot, ShotId, SlideRead, Swipe, SwipeRead, Tap,
        TapRead, TapRow, Target, TypeRead, Unsure,
        keys::Layout,
        screen::Selector,
        tree::{ChoiceLayout, Frame, Read, Tree, Unread},
    },
    elements::{
        self, Choice, Lists, Named, NoSection, Part, Row, Slider, Spot, Unclear, Wanted, WhyNot,
    },
    guide,
    phone::Point,
    serve::{
        guiding::{self, Guiding},
        state::is_bundle_id,
    },
    vault::{self, Failure, OnePassword, Vault},
};

/// How often a running input looks whether the owner took control.
const WATCH: Duration = Duration::from_millis(100);
const OTHER_APP: &str = "the app in front is not the one that this place was saved for";
const POLL: Duration = Duration::from_millis(20);
const ENDED: &str = "this login was ended";
/// How long `ohand status` waits for its turn, for example until a request that was
/// given up has ended. After that the iPhone is in use, and not silent.
const TURN: Duration = Duration::from_secs(10);
const CONNECTING: Duration = Duration::from_secs(45);
const SOON: Duration = Duration::from_secs(5);
const SWITCHER: &str = "the app switcher may be open; open an app first, and another one if that is not enough. \
                        Going home only counts when an app was in front before";
/// The first move of a slider, and two to correct it.
const SLIDES: usize = 3;
const CHANGED_WHILE_READING: &str = "the app in front changed while the screen was read";
/// Restoring the developer image can wait for the owner to unlock the iPhone.
const PREPARING: Duration = Duration::from_secs(20 * 60);
/// An app needs a moment to draw itself.
const OPENING: Duration = Duration::from_secs(1);

/// All commands together. No connection of an agent has this ID.
const READER: &str = "-";
const NOT_OPENED: &str = "the owner may be busy in Settings, so nothing of it is told or tapped. Ask the owner to leave \
                          it, and then open it yourself to begin";
const READ_AGAIN: &str = "you last read Settings more than 30 seconds ago, and the owner may be busy there. Read the \
                          screen again before you tap";

/// How long the steps of a command may take, also while `ohand serve` runs. Its own
/// limit is for agents, which give up sooner.
pub fn batch_time() -> Duration {
    Limits::default().batch
}

/// A partial read used for an action still needs fresh data.
#[derive(Clone, Copy, PartialEq)]
enum Query {
    Screen,
    Partial,
    Inspect,
}

/// The last picture that was handed out.
#[derive(Clone)]
struct Seen {
    name: String,
    shot: ShotId,
    watch: Option<control::PictureWatch>,
    orientation: Option<control::tree::Orientation>,
    front: Front,
    png: Arc<[u8]>,
    delivered_at: tokio::time::Instant,
    /// An input has relied on it, so the next one has to compare it with the
    /// screen first.
    is_used: bool,
}

/// The agent that a login is for. Without one, it is for a command of this computer.
#[derive(Clone)]
pub(crate) struct For {
    pub agent: logins::Agent,
    /// Whether this agent may still see and control the iPhone. Asked before every few keys.
    pub may_go_on: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    /// Cancelled right before the first key.
    pub typing: CancellationToken,
}

pub struct Session {
    control: Control,
    calls: Calls,
    rules: Rules,
    /// Part of every capture name, so that names from another process never fit.
    id: String,
    seen: Option<Seen>,
    // A refused lock screen carries no pixels or authority for input.
    picture_locked: bool,
    /// How long a picture counts.
    fresh: Duration,
    /// Whether there has been a connection.
    was_up: bool,
    /// While it may be open, the app from before still counts as in front.
    switcher: Memory,
    /// How often the owner had taken control at the last request.
    pauses: Option<u64>,
    /// The rules when the current request began.
    policy: Option<Policy>,
    /// The apps that the current request uses, as far as they are known.
    uses: Uses,
    /// Ends a batch before its next step.
    halt: Halt,
    /// The last lists of what can be tapped.
    lists: Lists,
    zone_address: Option<Address>,
    steps: Steps,
    /// Whether commands may use Settings now.
    guiding: Guiding,
    /// Ends that when the iPhone tells of another app.
    _hearing: Option<AbortOnDropHandle<()>>,
    /// Where `ohand login` gets passwords.
    vault: Arc<dyn Vault>,
    /// How long the owner may take to agree there.
    agreeing: Duration,
    last_letter: Duration,
    /// Cancelled for good when the current request is to end, before [`Control::stop`],
    /// which only ends what the iPhone does at that moment. From then on, a login asks the
    /// vault nothing and types nothing.
    ending: CancellationToken,
    /// What the current request used.
    labs: Used,
    /// Stands for the place where a lab asks, because there is none yet.
    #[cfg(test)]
    pub(crate) tried: Option<&'static super::labs::Lab>,
    login_for: Option<For>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Tap,
    Drag,
    Other,
}

/// An app that was looked up by name.
struct Located {
    bundle_id: String,
    /// Its name, when only the sound fits.
    by_sound: Option<String>,
}

impl Located {
    fn sure(bundle_id: &str) -> Self {
        Self {
            bundle_id: bundle_id.into(),
            by_sound: None,
        }
    }
}

/// Whether an input ended because of [`Control::stop`].
trait Interrupted {
    fn was_interrupted(&self) -> bool;
}

impl Interrupted for Report {
    fn was_interrupted(&self) -> bool {
        self.reason == Some(Reason::Interrupted)
    }
}

impl Interrupted for Result<Tree, Unread> {
    fn was_interrupted(&self) -> bool {
        matches!(self, Err(Unread::Refused(Reason::Interrupted)))
    }
}

impl Interrupted for control::TreeReply {
    fn was_interrupted(&self) -> bool {
        self.0.was_interrupted()
    }
}

impl<T> Interrupted for Result<T, Reason> {
    fn was_interrupted(&self) -> bool {
        self.is_err()
    }
}

impl Interrupted for BatchReport {
    fn was_interrupted(&self) -> bool {
        let stopped = self.stopped.as_ref();
        stopped.is_some_and(|stopped| stopped.report.was_interrupted())
    }
}

impl Interrupted for RowReport {
    fn was_interrupted(&self) -> bool {
        // Also during the look after the last tap.
        self.taps.was_interrupted() || self.unsure == Some(Reason::Interrupted)
    }
}

struct Timer {
    started: tokio::time::Instant,
    steps: Vec<Step>,
}

impl Timer {
    async fn time<T>(&mut self, step: &str, work: impl Future<Output = T>) -> T {
        let began = Instant::now();
        let result = work.await;
        self.add(&[(step, began.elapsed())]);
        result
    }

    fn add(&mut self, steps: &[(&str, Duration)]) {
        self.steps.extend(steps.iter().map(|(step, time)| Step {
            step: (*step).into(),
            ms: u64::try_from(time.as_millis()).unwrap_or(u64::MAX),
        }));
    }
}

pub(crate) fn measured(connect: impl Connect, watch: Watch, calls: Calls) -> impl Connect {
    Measured::new(Watched::new(connect, watch), calls)
}

impl Session {
    /// Starts connecting at once.
    pub fn start(connect: impl Connect, limits: Limits, rules: Rules) -> Self {
        let calls = Calls::default();
        let (fresh, last_letter) = (limits.seen, limits.last_letter);
        let switcher = Memory::new(Some(rules.folder().to_owned()));
        let connect = measured(connect, switcher.watch.clone(), calls.clone());
        let control = Control::start(connect, limits);
        let guiding = Guiding::default();
        Self {
            _hearing: Some(guiding.follow(&switcher)),
            guiding,
            ..Self::over(control, calls, rules, switcher, fresh, Steps::default())
        }
        .ending_after(last_letter)
    }

    /// Takes passwords from there instead.
    #[must_use]
    pub fn with_vault(self, vault: Arc<dyn Vault>) -> Self {
        Self { vault, ..self }
    }

    /// Knows from there who opened Settings.
    pub(crate) fn guiding_with(self, guiding: Guiding) -> Self {
        Self { guiding, ..self }
    }

    pub(super) fn guiding(&self) -> Guiding {
        self.guiding.clone()
    }

    /// See [`Limits::last_letter`].
    pub(crate) fn ending_after(self, last_letter: Duration) -> Self {
        Self {
            last_letter,
            ..self
        }
    }

    /// Gives the owner only this long to agree, because others wait meanwhile.
    pub(crate) fn agreeing_within(self, agreeing: Duration) -> Self {
        Self { agreeing, ..self }
    }

    /// On a connection that others use too. `calls` and `switcher` have to hear of
    /// everything that goes over it.
    pub(crate) fn over(
        control: Control,
        calls: Calls,
        rules: Rules,
        switcher: Memory,
        fresh: Duration,
        steps: Steps,
    ) -> Self {
        let id = uuid::Uuid::new_v4().simple().to_string();
        Self {
            control,
            calls,
            rules,
            id: id[..8].to_owned(),
            seen: None,
            picture_locked: false,
            fresh,
            was_up: false,
            switcher,
            pauses: None,
            policy: None,
            uses: Uses::default(),
            lists: Lists::default(),
            zone_address: None,
            halt: Halt::default(),
            steps,
            guiding: Guiding::default(),
            _hearing: None,
            vault: Arc::new(OnePassword),
            agreeing: vault::PATIENCE,
            last_letter: Limits::default().last_letter,
            ending: CancellationToken::new(),
            labs: Used::default(),
            #[cfg(test)]
            tried: None,
            login_for: None,
        }
    }

    pub(crate) fn with_zones(mut self, address: &Address) -> Self {
        self.control
            .avoiding(zones::off_limits(self.rules.folder().to_owned(), address));
        self.zone_address = Some(address.clone());
        self
    }

    pub(crate) fn zones(&self) -> Option<(&std::path::Path, &Address)> {
        Some((self.rules.folder(), self.zone_address.as_ref()?))
    }

    /// What was done here, for a draft.
    pub(super) fn steps(&self) -> Steps {
        self.steps.clone()
    }

    /// For the next request.
    pub(crate) fn stop_with(&mut self, halt: Halt, ending: CancellationToken) {
        self.halt = halt;
        self.ending = ending;
    }

    /// For the next request.
    pub(crate) fn log_in_for(&mut self, agent: Option<For>) {
        self.login_for = agent;
    }

    /// Someone else has used the iPhone. After an input the last picture is worth
    /// nothing. Otherwise it is compared with the screen before it is used.
    pub(crate) fn others_were_here(&mut self, sent: bool) {
        if sent {
            self.seen = None;
            self.steps.note(Trail::forget);
        } else if let Some(seen) = &mut self.seen {
            seen.is_used = true;
        }
    }

    /// Learns from what passes by how long an app takes.
    pub(super) fn observer(&self) -> Observer {
        self.calls.observer().clone()
    }

    /// Asks for all of the owner's rules again right before every input.
    fn asking(&self) -> Control {
        let (rules, before) = (self.rules.clone(), self.policy.clone());
        let uses = self.uses.clone();
        let may_begin = move || {
            let still = still_permitted(&rules, before.as_ref(), &uses);
            still.map(|_| ()).map_err(|why| why.message)
        };
        self.control
            .asking_first(may_begin)
            .with_layouts(super::times::LayoutFile::new(
                self.rules.folder(),
                READER,
                self.pauses.unwrap_or_default(),
            ))
    }

    pub(super) fn screen_memory(&self) -> Memory {
        self.switcher.clone()
    }

    /// For what may happen while a request is running.
    pub(super) fn control(&self) -> Control {
        self.control.clone()
    }

    /// For `ohand devices`. It never says which app is in front.
    pub async fn describe(&self) -> Found {
        describe(&self.control).await
    }

    /// Lets go of the iPhone and closes the connection. `false` when the iPhone did
    /// not confirm that nothing is held down.
    pub async fn close(&self) -> bool {
        self.control.close().await
    }

    /// When this is dropped halfway, the control module stops the input and lets
    /// go of whatever is held down.
    pub async fn handle(&mut self, request: &Request, say: Say<'_>) -> Answer {
        match self.rules.arrive() {
            Ok(asked) => self.handle_asked(request, asked, say).await,
            Err(_) if request.only_locks() => self.handle_asked(request, 0, say).await,
            Err(why) => Answer::refused(request, why),
        }
    }

    /// Like [`Session::handle`], for a request that has waited. `asked` is what
    /// [`Rules::arrive`] said when it came.
    pub(crate) async fn handle_asked(
        &mut self,
        request: &Request,
        asked: u64,
        say: Say<'_>,
    ) -> Answer {
        self.rules.asked_at(asked);
        let (rules, memory) = (self.rules.clone(), self.switcher.clone());
        self.control = self.control.synchronizing(READER, move || {
            if memory.is_open() || memory.watch.is_leaving() {
                return None;
            }
            Some(rules.permit().ok()?.protected())
        });
        let pauses = self.rules.arrive().ok();
        if self.pauses != pauses {
            // The owner may have used the iPhone meanwhile.
            self.seen = None;
            self.lists = Lists::default();
            self.steps.note(Trail::forget);
            self.pauses = pauses;
        }
        let start = tokio::time::Instant::now();
        let mut timer = Timer {
            started: start,
            steps: Vec::new(),
        };
        self.calls.clear();
        // The one before may have been cut off.
        self.labs.take();
        if request.is_input() {
            self.steps.note(Trail::begins);
        }
        // These look at what is in front themselves.
        let leaves = request.is_input()
            && !matches!(
                request,
                Request::Open { .. }
                    | Request::TapNamed { .. }
                    | Request::SwipeRead { .. }
                    | Request::Focus { .. }
                    | Request::GuideFocus { .. }
            );
        let leaving = leaves.then(|| self.guiding.leaving());
        // The command can hold a batch and its result reading. Keep that
        // future out of the caller's stack, including on Windows.
        let mut answer = match Box::pin(self.work(request, say, &mut timer)).await {
            Ok(answer) => answer,
            Err(why) => Answer::refused(request, why),
        };
        if let Some(leaving) = leaving
            && matches!(answer.outcome, Ending::NotSent | Ending::Failed)
        {
            leaving.stayed();
        }
        // The control module only knows that something stopped or refused it.
        let is_told = |r: &Why| r.code == "stopped" || r.code == "refused";
        let is_check = matches!(
            request,
            Request::CheckRun { .. } | Request::CheckLogin { .. }
        );
        if (is_check || answer.reason.as_ref().is_some_and(is_told))
            && let Err(why) = self.rules.permit()
        {
            match is_check {
                // Whatever it found is from before.
                true => answer = Answer::refused(request, why),
                false => answer.reason = Some(why),
            }
        }
        self.steps
            .count_since(super::history::since(self.rules.folder()));
        self.steps.note(|trail| trail.command(request, &answer));
        if request.is_input() && answer.outcome == Ending::Sent {
            let dir = self.rules.folder();
            let offers = self
                .steps
                .offers(|app, lines| super::own::has(dir, app, lines));
            answer.repeated = offers;
        }
        answer.labs = self.labs.take();
        if matches!(request, Request::Screen | Request::Open { show: true, .. })
            && answer.capture.is_none()
            && let Some(why) = &answer.reason
        {
            let stage = match why.code.as_str() {
                "app_unclear" => "foreground unclear",
                "protected" | "locked" => "foreground veto",
                "app_changed" => "foreground changed",
                "no_picture" => "picture unavailable",
                _ if matches!(request, Request::Screen) => "capture refused",
                _ => "launch refused",
            };
            timer.add(&[(stage, Duration::ZERO)]);
        }
        answer.timing = timer.steps;
        answer.calls = self.calls.since(start);
        if let Request::Login { .. } | Request::CheckLogin { .. } = request {
            // One call for each key would say how long the password is.
            answer.timing.clear();
            answer.calls.clear();
        } else {
            answer.skips = *self.calls.skips();
            match answer.reason.as_ref().map(|why| why.code.as_str()) {
                Some("stopped") => {
                    answer
                        .skips
                        .stop_kind
                        .get_or_insert(control::StopKind::Interrupted);
                    answer
                        .skips
                        .stop_stage
                        .get_or_insert(control::StopStage::Request);
                }
                Some("taken_over") => {
                    answer.skips.stop_kind = Some(control::StopKind::Takeover);
                    answer
                        .skips
                        .stop_stage
                        .get_or_insert(control::StopStage::Request);
                }
                _ => {
                    answer.skips.stop_kind = None;
                    answer.skips.stop_stage = None;
                }
            }
        }
        answer
    }

    async fn work(
        &mut self,
        request: &Request,
        say: Say<'_>,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        request.check_size()?;
        if matches!(request, Request::Focus { .. } | Request::GuideFocus { .. })
            && !self.labs.tries(self.rules.folder(), &labs::FOCUS)
        {
            return Err(Why::new(Code::Invalid, FOCUS_IS_OFF));
        }
        let always = request.only_locks();
        self.uses = Uses::default();
        if !always {
            self.policy = Some(self.rules.permit()?);
        }
        // Before anything is looked up, also when that is refused then.
        match request {
            Request::CheckRun { .. } => checks::count(self.rules.folder(), Kind::Steps)?,
            // The server has counted those of an agent.
            Request::CheckLogin { .. } if self.login_for.is_none() => {
                checks::count(self.rules.folder(), Kind::Login)?;
            }
            _ => {}
        }
        timer.time("connect", self.connected(always, say)).await?;
        #[cfg(test)]
        if let Some(lab) = self.tried {
            self.labs.tries(self.rules.folder(), lab);
        }
        // Poll just the selected command. Separate await points for every
        // command in this frame can exhaust a 1 MiB stack in debug builds.
        let action: futures_util::future::BoxFuture<'_, Result<Answer, Why>> = match request {
            Request::Key {
                key: Key::Lock,
                show,
                ..
            } => Box::pin(self.lock(*show, timer)),
            Request::Apps => Box::pin(self.apps(timer)),
            Request::Screen => Box::pin(self.screen(timer)),
            Request::Read { json, ids, part } => Box::pin(async move {
                match self.read(*json, *ids, part, timer).await {
                    Err(why) if self.is_guided(&why).await => {
                        self.read_guided(*json, part, timer).await
                    }
                    read => read,
                }
            }),
            Request::Check { json } => Box::pin(self.check(*json, timer)),
            Request::Open { app, show } => Box::pin(self.open(app, None, *show, timer)),
            Request::Follow { app, link, show } => Box::pin(async move {
                let link = self.rules.check_link(app, link)?;
                self.follow(app, link.into_link(), *show, timer).await
            }),
            Request::Link { app, url, show } => Box::pin(async move {
                if !is_bundle_id(app) {
                    return Err(Why::new(Code::Invalid, "this needs a bundle ID"));
                }
                let url =
                    links::read(app, url).map_err(|e| Why::new(Code::Invalid, e.to_string()))?;
                self.open(app, Some(url.as_str()), *show, timer).await
            }),
            Request::Batch {
                steps, show, read, ..
            }
            | Request::Taps { steps, show, read } => Box::pin(async move {
                let (capture, sequence) = match request {
                    Request::Batch { capture, .. } => (capture.as_deref(), false),
                    _ => (None, true),
                };
                let mut answer = self
                    .batch(steps, capture, *show, sequence, *read, timer)
                    .await?;
                if *read && answer.outcome == Ending::Sent && answer.reason.is_none() {
                    let how = Read {
                        is_result: sequence,
                        ..Read::default()
                    };
                    tell_after(&mut answer, self.read_tree(how, Query::Screen, timer).await);
                }
                Ok(answer)
            }),
            Request::Keys { row, show } => Box::pin(self.keys(row, *show, false, timer)),
            Request::CheckScreen => Box::pin(async move {
                let (front, tree) = self.tree(false, Query::Partial, timer).await?;
                if !matches!(front, Front::App(_))
                    || !tree.complete
                    || !tree.warnings.is_empty()
                    || !tree.is_of_an_app()
                {
                    return Err(Why::new(Code::ScreenDiffers, "no complete app screen"));
                }
                Ok(Answer::new(Ending::Ok, None))
            }),
            Request::TrySeven => Box::pin(async move {
                let row = super::preset::seven()?;
                self.keys(&row, false, true, timer).await
            }),
            Request::Key {
                key: Key::Home,
                show,
                ..
            } => Box::pin(self.go(Go::Home, *show, timer)),
            Request::Go { to, show } => Box::pin(self.go(*to, *show, timer)),
            Request::Key { key, show, .. } if key.is_button() => {
                Box::pin(async move { self.button(*key, *show, timer).await })
            }
            Request::Choices { goal } => Box::pin(self.choices(goal, timer)),
            Request::Pick {
                screen,
                number,
                press,
                look,
                goal,
            } => Box::pin(async move {
                let next = look.then_some(goal.as_deref());
                self.pick((screen, *number), *press, next, timer).await
            }),
            Request::TapNamed {
                named,
                press,
                wait,
                show,
            } => Box::pin(async move {
                let wanted = Wanted::Named(named.clone());
                match self.tap_named(wanted, *press, *wait, *show, timer).await {
                    // Nothing was sent yet.
                    Err(why) if self.is_guided(&why).await => {
                        self.tap_guided(named, *press, *wait, timer).await
                    }
                    tapped => tapped,
                }
            }),
            Request::Login { entry, submit } => Box::pin(self.log_in(entry, *submit, timer)),
            Request::CheckRun { steps, capture } => {
                Box::pin(async move { self.check_run(steps, capture.as_deref(), timer).await })
            }
            Request::CheckLogin { entry } => Box::pin(self.check_login(entry, timer)),
            Request::SwipeRead {
                way,
                screen,
                show,
                read,
            } => Box::pin(async move {
                match self.by_reading(request, *show, timer).await {
                    // Nothing was sent yet.
                    Err(why) if self.is_guided(&why).await => {
                        self.swipe_guided(*way, screen, *read, timer).await
                    }
                    swiped => swiped,
                }
            }),
            Request::TypeRead { show, .. } => Box::pin(self.by_reading(request, *show, timer)),
            Request::GuideFocus {
                name,
                before,
                lease,
            } => Box::pin(async move {
                lease.check_focus(&self.rules)?;
                let (front, how) = self.guided_front(false, timer).await?;
                let named = Named::only(name.clone(), Some(elements::Kind::Switch));
                self.focus_on(&named, &front, how, true, Some((before, *lease)), timer)
                    .await
            }),
            Request::Focus { named } => Box::pin(async move {
                match self.focus(named, timer).await {
                    // Nothing was sent yet.
                    Err(why) if self.is_guided(&why).await => self.focus_guided(named, timer).await,
                    focused => focused,
                }
            }),
            Request::Slide { named, to } => Box::pin(self.slide(named, f64::from(*to), timer)),
            Request::Spot { named } => Box::pin(self.spot(named, timer)),
            Request::GuideSwitch { name } => Box::pin(self.guide_switch(name, false, timer)),
            Request::TrackedSwitch { name } => Box::pin(self.guide_switch(name, true, timer)),
            Request::Glance { named } => Box::pin(async move {
                match self.glance(named, timer).await {
                    Err(why) if self.is_guided(&why).await => {
                        self.glance_guided(named, timer).await
                    }
                    glance => glance,
                }
            }),
            Request::TapSpot {
                spot,
                press,
                wait,
                show,
            } => Box::pin(async move {
                let wanted = Wanted::Spot(spot.clone());
                self.tap_named(wanted, *press, *wait, *show, timer).await
            }),
            Request::TapInside {
                wanted,
                press,
                wait,
                show,
            } => Box::pin(async move {
                let wanted = wanted.clone();
                self.tap_named(wanted, *press, *wait, *show, timer).await
            }),
            Request::TapBeside {
                spot,
                by,
                press,
                wait,
                capture,
                show,
            } => Box::pin(async move {
                // Before the screen is read for it.
                self.last_picture(capture.as_deref())?;
                let (x, y) = self.beside(spot, *by, timer).await?;
                let tap = Request::Tap {
                    x,
                    y,
                    press: *press,
                    wait: *wait,
                    capture: capture.clone(),
                    show: *show,
                };
                self.input(&tap, capture.as_deref(), *show, timer).await
            }),
            Request::Tap { capture, show, .. }
            | Request::Key { capture, show, .. }
            | Request::Swipe { capture, show, .. }
            | Request::Type { capture, show, .. } => {
                Box::pin(async move { self.input(request, capture.as_deref(), *show, timer).await })
            }
        };
        action.await
    }

    async fn connected(&mut self, always: bool, say: Say<'_>) -> Result<(), Why> {
        let rules = (!always).then_some(&self.rules);
        until_connected(&self.control, self.was_up, rules, say).await?;
        self.was_up = true;
        Ok(())
    }

    /// What is in front, unless the owner protects it or it could be protected.
    async fn front(&self) -> Result<Front, Why> {
        self.initial_front(false).await
    }

    async fn initial_front(&self, sequence: bool) -> Result<Front, Why> {
        let front = self
            .control
            .keeping_out(self.rules.permit()?.protected())
            .initial_front(sequence)
            .await
            .map_err(|r| Why::from(&r))?;
        self.guiding.saw(&front);
        self.allowed(&front)?;
        Ok(front)
    }

    /// The bundle ID for each name. When it is not clear which app is meant, this
    /// only names those that are near, because the nearest could be the wrong one.
    /// `by_sound` also takes an app that only sounds like the name.
    async fn locate(&self, wanted: &[&str], by_sound: bool) -> Result<Vec<Located>, Why> {
        const MOST: usize = 5;
        if wanted.iter().all(|name| is_bundle_id(name)) {
            return Ok(wanted.iter().map(|id| Located::sure(id)).collect());
        }
        if wanted
            .iter()
            .any(|name| !is_bundle_id(name) && names::is_too_long(name))
        {
            return Err(Why::from(&Reason::AppChoice(Vec::new())));
        }
        // The iPhone may not answer with a list, and still open what is known already.
        let known = self.control.known_apps();
        let sure = wanted.iter().map(|name| match is_bundle_id(name) {
            true => Some(Located::sure(name)),
            false => names::known(&known, name).map(|app| Located::sure(&app.bundle_id)),
        });
        if let Some(sure) = sure.collect::<Option<Vec<_>>>() {
            return Ok(sure);
        }
        let apps = self.control.apps().await.map_err(|r| Why::from(&r))?;
        let mut home = None;
        let mut located = Vec::with_capacity(wanted.len());
        for name in wanted {
            if is_bundle_id(name) {
                located.push(Located::sure(name));
                continue;
            }
            let mut found = names::exact(&apps, name);
            let mut what = ". Similar names: ";
            if found.is_none() && names::may_be_at_home(name) {
                // Asked once, and only when it is needed.
                let home = match &mut home {
                    Some(home) => home,
                    none => {
                        none.insert(self.control.home_names().await.map_err(|r| Why::from(&r))?)
                    }
                };
                found = names::at_home(&apps, home, name);
                if found.is_some() {
                    what = ". Apps with this name on the Home Screen: ";
                }
            }
            let near = match found.unwrap_or_else(|| names::by_sound(&apps, name)) {
                names::Found::One(app) => {
                    located.push(Located::sure(&app.bundle_id));
                    continue;
                }
                names::Found::Heard(app) if by_sound => {
                    located.push(Located {
                        bundle_id: app.bundle_id.clone(),
                        by_sound: Some(shown(&app.name)),
                    });
                    continue;
                }
                names::Found::Heard(app) => vec![app],
                names::Found::Several(near) => near,
            };
            let near: Vec<_> = near
                .iter()
                .take(MOST)
                .map(|app| format!("{} ({})", shown(&app.name), app.bundle_id))
                .collect();
            let mut why = Why::from(&Reason::AppChoice(Vec::new()));
            if !near.is_empty() {
                why.message += what;
                why.message += &near.join(", ");
            }
            return Err(why);
        }
        Ok(located)
    }

    /// Right before steps that can open the app switcher.
    fn will_go(&mut self, moves: &[Move]) -> Result<(), Why> {
        let recents = |step: &Move| matches!(step, Move::Go { to: Go::Recents });
        if moves.iter().any(recents) {
            self.switcher.opens().map_err(|e| {
                Why::new(
                    Code::Refused,
                    format!("cannot remember that the app switcher is open: {e}"),
                )
            })?;
        }
        Ok(())
    }

    /// What is in front before steps that could leave the app switcher.
    async fn under_switcher(&self) -> Option<Front> {
        if !self.switcher.is_open() {
            self.switcher.watch.end();
            return None;
        }
        self.switcher.watch.begin();
        self.control.front().await.ok()
    }

    /// Whether these steps, which were all done, left the app switcher. iOS confirms
    /// that it opened an app, but not that it noticed the Home button. That only shows
    /// when an app was in front before.
    fn has_left(&self, moves: &[Move], done: &[Report], before: Option<Front>) -> bool {
        let leaves = |step: &Move| matches!(step, Move::Go { .. } | Move::Open { .. });
        let Some(last) = moves.iter().rposition(leaves) else {
            return false;
        };
        let Some(report) = done.get(last) else {
            return false;
        };
        let earlier = done[..last].last().map_or(before, |r| r.front.clone());
        let has_left = match &moves[last] {
            Move::Go { to: Go::Recents } => false,
            Move::Go { to: Go::Home } => {
                report.front == Some(Front::Home) && matches!(earlier, Some(Front::App(_)))
            }
            _ => true,
        };
        has_left && report.outcome == Outcome::Sent && report.reason.is_none()
    }

    /// After steps that left the app switcher.
    async fn leave_switcher(&mut self, front: Option<&Front>, timer: &mut Timer) {
        self.switcher.watch.has_left();
        if let Some(front) = front {
            self.wait_for_switcher(front, timer).await;
        }
    }

    /// Forgets the app switcher once it is surely gone from the screen. Without
    /// protected apps nobody waits for that, but it is not forgotten either,
    /// because the owner could protect one at any time.
    async fn wait_for_switcher(&mut self, front: &Front, timer: &mut Timer) {
        let keep_out = match self.rules.permit() {
            Ok(policy) if self.switcher.is_open() => policy.protected(),
            _ => return,
        };
        if keep_out.is_empty() {
            return;
        }
        let (control, watch) = (self.control.clone(), self.switcher.watch.clone());
        let waiting = self.watched(watch.gone(&control, front, keep_out));
        if timer.time("app switcher", waiting).await.0.is_ok() {
            self.switcher.is_gone();
        }
    }

    fn still_permitted(&self) -> Result<Policy, Why> {
        still_permitted(&self.rules, self.policy.as_ref(), &self.uses)
    }

    fn allowed(&self, front: &Front) -> Result<(), Why> {
        let policy = self.rules.permit()?;
        if let Some(kind) = front.unclear_kind() {
            self.calls.skips().unclear_kind = Some(kind);
        }
        if self.switcher.is_open() && !policy.protected().is_empty() {
            let mut why = Why::from(&Reason::AppSwitcher);
            why.message = SWITCHER.into();
            return Err(why);
        }
        match front {
            Front::App(id) if policy.protects(id) => Err(Why::new(
                Code::Protected,
                match policy.may_open(id) {
                    true => GUIDED,
                    false => "the owner protects the app in front",
                },
            )),
            Front::App(id) => {
                self.uses.add(id);
                Ok(())
            }
            Front::Home | Front::Locked => Ok(()),
            Front::Hidden => Err(Why::new(
                Code::AppHidden,
                "this iPhone does not say which app is in front, so it could be a protected one. \
                 This happens when Developer Mode is off",
            )),
            Front::Unclear(_) if front.asks().is_some() => {
                let actual = front.clone();
                Err(Why::from(&Reason::NotInFront(actual)))
            }
            Front::Unclear(_) => Err(Why::new(
                Code::AppUnclear,
                "it is not clear which app is in front, so it could be a protected one",
            )),
        }
    }

    async fn apps(&self, timer: &mut Timer) -> Result<Answer, Why> {
        let apps = timer.time("apps", self.control.apps()).await;
        let mut apps: Vec<Installed> = apps
            .map_err(|r| Why::from(&r))?
            .into_iter()
            .map(|a| Installed {
                name: shown(&a.name),
                bundle_id: a.bundle_id,
                version: a.version.as_deref().map(shown),
            })
            .collect();
        apps.sort_by_cached_key(|a| a.name.to_lowercase());
        let mut answer = Answer::new(Ending::Ok, None);
        answer.apps = Some(apps);
        Ok(answer)
    }

    /// It may have kept moving when an app was opened.
    async fn recheck_switcher(&mut self, timer: &mut Timer) {
        if self.switcher.is_open()
            && self.switcher.watch.is_leaving()
            && let Ok(front) = self.control.front().await
        {
            self.wait_for_switcher(&front, timer).await;
        }
    }

    async fn screen(&mut self, timer: &mut Timer) -> Result<Answer, Why> {
        self.recheck_switcher(timer).await;
        self.seen = None;
        self.picture_locked = false;
        let before = timer.time("front", self.front()).await?;
        if before == Front::Locked {
            self.picture_locked = true;
            return Err(Why::from(&Unread::Locked));
        }
        let control = self
            .control
            .keeping_out(self.still_permitted()?.protected());
        let shot = timer.time("capture", control.capture()).await;
        let shot = shot.map_err(|r| Why::from(&r))?;
        let mut answer = Answer::new(Ending::Ok, None);
        timer
            .time("check", self.hand_out(before, shot, &mut answer))
            .await?;
        Ok(answer)
    }

    /// It does not count as a picture, so an input at a point still needs one.
    async fn read(
        &mut self,
        json: bool,
        ids: bool,
        part: &Part,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let query = if json || *part == Part::All {
            Query::Screen
        } else {
            Query::Inspect
        };
        let (front, tree) = self.tree(ids, query, timer).await.map_err(|mut why| {
            if why.code == Code::NoData.as_str()
                || (why.code == Code::Iphone.as_str() && why.message == control::Fault::Slow.to_string())
            {
                why.message.push_str(". For a picture without waiting for screen text, run `ohand screen --image now.png`");
            }
            why
        })?;
        let mut answer = Answer::new(Ending::Ok, None);
        answer.app = name_of(&front);
        answer.text = Some(if json {
            elements::json(&tree)
        } else {
            text_of(&tree, part)?
        });
        tree.told.set();
        Ok(answer)
    }

    /// Whether it was refused because of a protected app that agents may open.
    async fn is_guided(&self, why: &Why) -> bool {
        let Ok(policy) = self.still_permitted() else {
            return false;
        };
        why.code == Code::Protected.as_str()
            && policy.protected() != policy.closed()
            && matches!(self.control.front().await, Ok(front) if is_guided(&policy, &front))
    }

    /// Before a protected app that agents may open is read or used. The owner may have opened
    /// it, and then it is not for agents, see [`Guiding`]. Also what it is read with.
    async fn guided_front(
        &mut self,
        only_reads: bool,
        timer: &mut Timer,
    ) -> Result<(Front, Read), Why> {
        self.recheck_switcher(timer).await;
        self.allowed(&Front::Home)?;
        let policy = self.still_permitted()?;
        let front = timer.time("front", self.control.front()).await;
        let front = front.map_err(|r| Why::from(&r))?;
        self.guiding.saw(&front);
        if !is_guided(&policy, &front) {
            return Err(Why::new(Code::AppChanged, CHANGED_WHILE_READING));
        }
        if let Front::App(id) = &front {
            self.uses.add(id);
        }
        if !self.guiding.may_read(READER, self.takes()).await {
            return Err(Why::new(Code::Protected, NOT_OPENED));
        }
        if !only_reads && !self.guiding.may_act(READER, self.takes()).await {
            return Err(Why::new(Code::Protected, READ_AGAIN));
        }
        let how = Read {
            keep_out: policy.closed(),
            reader: READER.into(),
            ..Read::default()
        };
        Ok((front, how))
    }

    /// How often the owner had taken control when this request came.
    fn takes(&self) -> u64 {
        self.pauses.unwrap_or_default()
    }

    /// Reads a protected app that agents may open. Comes back with only what [`guide`]
    /// knows of it, and what marks the reading as told.
    async fn guided_tree(&mut self, timer: &mut Timer) -> Result<(Front, Tree), Why> {
        self.read_rows(timer, false, None).await
    }

    async fn read_rows(
        &mut self,
        timer: &mut Timer,
        observing: bool,
        tracked: Option<(&str, [u8; 16])>,
    ) -> Result<(Front, Tree), Why> {
        let (_, how) = self.guided_front(true, timer).await?;
        let how = Read {
            is_part: true,
            ..how
        };
        let asked = tokio::time::Instant::now();
        let control = self.control.clone();
        let check = tracked.map(|(name, grant)| {
            let name = name.to_owned();
            let guiding = self.guiding.clone();
            let same = move |a: &Tree, b: &Tree| {
                if guide::is_typing(a) || guide::is_typing(b) {
                    guiding.typing();
                    return false;
                }
                let at = |tree: &Tree| Self::tracked_switch(tree, &name, grant);
                matches!((at(a),at(b)),(Ok(first),Ok(next)) if first==next)
            };
            Box::new(same) as control::CheckPair
        });
        let reading = self.watched(control.read_checked(how, check));
        let (tree, stopped) = timer.time("read", reading).await;
        if let Some(why) = stopped {
            return Err(why);
        }
        let changed = || Why::new(Code::AppChanged, CHANGED_WHILE_READING);
        let tree = tree.map_err(|unread| match &unread {
            Unread::Refused(Reason::KeptChanging) if tracked.is_some() => Why::from(&unread),
            Unread::Refused(_) => changed(),
            unread => Why::from(unread),
        })?;
        let policy = self.still_permitted()?;
        let front = tree.front.clone();
        front.iter().for_each(|front| self.guiding.saw(front));
        let front = front.filter(|front| is_guided(&policy, front));
        // Polling must not keep permission to tap alive.
        if observing {
            if !front.as_ref().is_some_and(guiding::is_settings) {
                return Err(changed());
            }
            if guide::is_typing(&tree) {
                self.guiding.typing();
                return Err(Why::new(Code::Protected, NOT_OPENED));
            }
            if !self.guiding.may_read(READER, self.takes()).await {
                return Err(Why::new(Code::Protected, NOT_OPENED));
            }
            if !tree.complete || !tree.has_everything() {
                return Err(Why::new(
                    Code::Incomplete,
                    "the screen reading is incomplete",
                ));
            }
        } else {
            self.guiding.read(READER, self.takes(), asked, &tree);
        }
        if let Some((name, grant)) = tracked {
            Self::tracked_switch(&tree, name, grant)?;
        }
        Ok((front.ok_or_else(changed)?, guide::told(&tree)))
    }

    async fn read_guided(
        &mut self,
        json: bool,
        part: &Part,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let (_, view) = self.guided_tree(timer).await?;
        let mut answer = Answer::new(Ending::Ok, None);
        answer.text = Some(match json {
            true => elements::json(&view),
            false => text_of(&view, part)?,
        });
        view.told.set();
        Ok(answer)
    }

    /// Unlike a general glance, never fall back to reading an unprotected app.
    async fn guide_switch(
        &mut self,
        name: &str,
        tracked: bool,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let grant = self.guiding.grant_id();
        let (_, view) = self
            .read_rows(timer, true, tracked.then_some((name, grant)))
            .await?;
        if grant != self.guiding.grant_id() {
            return Err(Why::new(Code::Protected, NOT_OPENED));
        }
        let row = Self::switch_at(&view, name, grant)?;
        let mut answer = Answer::new(Ending::Ok, None);
        answer.guide_switch = Some(Box::new(row));
        Ok(answer)
    }

    fn tracked_switch(
        tree: &Tree,
        name: &str,
        grant: [u8; 16],
    ) -> Result<answer::GuideSwitch, Why> {
        if !tree.front.as_ref().is_some_and(guiding::is_settings) || !tree.is_of_an_app() {
            return Err(Why::from(&Reason::CoveredBySystem));
        }
        if !tree.has_ended() {
            return Err(Why::from(&Unread::CleanupUnconfirmed));
        }
        if !tree.complete || !tree.has_everything() {
            return Err(Why::from(&Reason::Incomplete));
        }
        let view = guide::told(tree);
        let observed = Self::switch_at(&view, name, grant)?;
        let row = view
            .elements
            .iter()
            .find(|row| row.name.as_deref() == Some(name));
        if !row.is_some_and(|row| row.enabled != Some(false) && row.unique_focus(tree)) {
            return Err(Why::new(
                Code::NotFound,
                "cannot identify one available switch",
            ));
        }
        Ok(observed)
    }

    fn switch_at(view: &Tree, name: &str, grant: [u8; 16]) -> Result<answer::GuideSwitch, Why> {
        use control::tree::{Kind, Orientation};
        match view.screen.orientation {
            Some(Orientation::Portrait) => {}
            None | Some(Orientation::UpsideDown) => {
                return Err(Why::from(&Reason::OrientationUnknown));
            }
            _ => return Err(Why::new(Code::ScreenChanged, "the screen turned")),
        }
        let missing = || Why::new(Code::NotFound, "no single visible switch with this name");
        let mut rows = view
            .elements
            .iter()
            .filter(|e| e.name.as_deref() == Some(name));
        let row = rows.next().ok_or_else(missing)?;
        if rows.next().is_some() || row.kind != Kind::Switch || !guide::is_whole(view, row) {
            return Err(missing());
        }
        let frame = row.frame.ok_or_else(missing)?;
        Ok(answer::GuideSwitch {
            grant,
            row: row.identifier.clone().ok_or_else(missing)?,
            frame: [frame.x, frame.y, frame.width, frame.height].map(f64::to_bits),
            focus_mark: row.focus_mark(grant),
            on: row.on.ok_or_else(missing)?,
        })
    }

    /// Only the known rows that are on or off. For everything else the answer is the same
    /// as when nothing has this name, whether it is there or not.
    async fn glance_guided(&mut self, named: &Named, timer: &mut Timer) -> Result<Answer, Why> {
        let (front, mut view) = self.guided_tree(timer).await?;
        view.elements.retain(|element| element.on.is_some());
        glance_at(&front, &view, named)
    }

    /// Taps only what leads to another screen of the app, see [`guide`].
    async fn tap_guided(
        &mut self,
        named: &Named,
        press: Press,
        wait: Wait,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        if press != Press::Once {
            return Err(Why::new(Code::Protected, ONLY_ROWS));
        }
        let (front, how) = self.guided_front(false, timer).await?;
        let tap = TapRead {
            how,
            seen: named.screen.clone(),
            expect: expected(&front),
            press: control::Press::Once,
            // Never a picture.
            wait: wait_of(wait, false),
        };
        let (mut pick, unclear) = elements::picker(Wanted::Named(named.clone()));
        self.guiding.tapped(READER);
        let guiding = self.guiding.clone();
        let pick = move |tree: &Tree| {
            if guide::is_typing(tree) {
                guiding.typing();
            }
            let picked = pick(&guide::told(tree))?;
            guide::to_press(tree, &picked).ok_or_else(|| ONLY_ROWS.into())
        };
        self.seen = None;
        let control = self.asking();
        let mut done = timer
            .time("input", self.watched(control.tap_read(tap, pick)))
            .await;
        if done.0.tree.as_ref().is_some_and(guide::is_typing) {
            self.guiding.typing();
        }
        hide(&mut done.0);
        if matches!(done.0.reason, Some(Reason::Overlapped(_))) {
            done.0.reason = Some(Reason::Covered);
        }
        if let (None, Some(Reason::NotPicked(why))) = (&done.1, &done.0.reason) {
            self.still_permitted()?;
            done.1 = Some(match unclear() {
                Some(unclear) => Why::from(&unclear),
                None => Why::new(Code::Protected, why.clone()),
            });
        }
        Ok(self.conclude(done, false, timer).await)
    }

    /// Moves the accessibility focus to one element, and presses nothing.
    async fn focus(&mut self, named: &Named, timer: &mut Timer) -> Result<Answer, Why> {
        self.recheck_switcher(timer).await;
        let front = timer.time("front", self.front()).await?;
        let how = Read {
            keep_out: self.still_permitted()?.protected(),
            quick: true,
            reader: READER.into(),
            ..Read::default()
        };
        self.focus_on(named, &front, how, false, None, timer).await
    }

    /// Only a row that agents are told, see [`guide`].
    async fn focus_guided(&mut self, named: &Named, timer: &mut Timer) -> Result<Answer, Why> {
        let (front, how) = self.guided_front(false, timer).await?;
        self.focus_on(named, &front, how, true, None, timer).await
    }

    async fn focus_on(
        &mut self,
        named: &Named,
        front: &Front,
        how: Read,
        is_guided: bool,
        before: Option<(&answer::GuideSwitch, super::rules::GuideLease)>,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let expected_switch =
            before.map(|(row, lease)| (named.name.clone(), row.clone(), lease, self.rules.clone()));
        let tap = TapRead {
            how,
            seen: named.screen.clone(),
            expect: expected(front),
            press: control::Press::Once,
            wait: control::Wait::Drawn,
        };
        let (mut pick, unclear) = elements::picker(Wanted::Named(named.clone()));
        if is_guided {
            self.guiding.tapped(READER);
        }
        let guiding = self.guiding.clone();
        let pick = move |tree: &Tree| {
            if !is_guided {
                return pick(tree);
            }
            if guide::is_typing(tree) {
                guiding.typing();
            }
            let view = guide::told(tree);
            if let Some((name, before, lease, rules)) = &expected_switch
                && (lease.check(rules).is_err()
                    || before.focus_mark.is_none()
                    || !tree.complete
                    || !tree.has_everything()
                    || guide::is_typing(tree)
                    || Self::tracked_switch(tree, name, guiding.grant_id())
                        .as_ref()
                        .ok()
                        != Some(before))
            {
                return Err(NOT_SHOWN.into());
            }
            let picked = pick(&view)?;
            guide::to_show(tree, &picked).ok_or_else(|| NOT_SHOWN.into())
        };
        self.seen = None;
        let control = self.asking();
        let mut done = timer
            .time("input", self.watched(control.focus_read(tap, pick)))
            .await;
        if done.0.tree.as_ref().is_some_and(guide::is_typing) {
            self.guiding.typing();
        }
        hide(&mut done.0);
        if let (None, Some(Reason::NotPicked(why))) = (&done.1, &done.0.reason) {
            self.still_permitted()?;
            if !is_guided {
                self.front().await?;
            }
            done.1 = Some(match unclear() {
                Some(unclear) => Why::from(&unclear),
                None => Why::new(Code::Protected, why.clone()),
            });
        }
        Ok(self.conclude(done, false, timer).await)
    }

    /// Swipes only where that cannot change a setting, see [`guide`].
    async fn swipe_guided(
        &mut self,
        way: Way,
        screen: &str,
        read: bool,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let (_, how) = self.guided_front(false, timer).await?;
        let swipe = SwipeRead {
            how,
            seen: screen.into(),
            direction: direction(way),
            // Never a picture.
            wait: control::Wait::Drawn,
        };
        self.guiding.tapped(READER);
        let guiding = self.guiding.clone();
        let may_start = move |tree: &Tree, point| {
            if guide::is_typing(tree) {
                guiding.typing();
            }
            guide::may_swipe_from(tree, point)
        };
        self.seen = None;
        let control = self.asking();
        let swiping = control.swipe_read_from(swipe, may_start);
        let mut done = timer.time("input", self.watched(swiping)).await;
        if done.0.tree.as_ref().is_some_and(guide::is_typing) {
            self.guiding.typing();
        }
        hide(&mut done.0);
        if let (None, Some(Reason::NotPicked(_))) = (&done.1, &done.0.reason) {
            self.still_permitted()?;
            done.1 = Some(Why::new(Code::Protected, NO_SWIPE));
        }
        let was_sent = done.0.outcome != Outcome::NotSent;
        let mut answer = self.conclude(done, false, timer).await;
        if was_sent && read {
            tell_after(&mut answer, self.guided_tree(timer).await);
        }
        Ok(answer)
    }

    /// What is wrong on the screen for people who use it with VoiceOver, without the
    /// names on it.
    async fn check(&mut self, json: bool, timer: &mut Timer) -> Result<Answer, Why> {
        // Only what is wrong comes back.
        let (front, tree) = self.tree(false, Query::Partial, timer).await?;
        if front == Front::Home {
            return Err(Why::new(
                Code::NotInFront,
                "the Home Screen is in front, and only apps are checked. Open one first",
            ));
        }
        let policy = self.still_permitted()?;
        let report = check::check(&tree.json(), policy.protected());
        let report = report.map_err(|refusal| Why::from(&refusal))?;
        let report = report.without_names();
        tree.told.set();
        let mut answer = Answer::new(Ending::Ok, None);
        answer.app = name_of(&front);
        answer.text = Some(if json {
            report.json()
        } else {
            report.plain(check::Language::English)
        });
        Ok(answer)
    }

    /// What is on the screen, and the app that was in front all the time. The same
    /// rules as for a picture.
    async fn tree(
        &mut self,
        ids: bool,
        query: Query,
        timer: &mut Timer,
    ) -> Result<(Front, Tree), Why> {
        let how = Read {
            quick: !ids,
            is_part: query != Query::Screen,
            ..Read::default()
        };
        self.read_tree(how, query, timer).await
    }

    async fn read_tree(
        &mut self,
        how: Read,
        query: Query,
        timer: &mut Timer,
    ) -> Result<(Front, Tree), Why> {
        self.recheck_switcher(timer).await;
        // The switcher can still be open after a restart or a partial reading.
        self.allowed(&Front::Home)?;
        let how = Read {
            keep_out: self.still_permitted()?.protected(),
            reader: READER.into(),
            ..how
        };
        let control = self.control.clone();
        let asked = self.switcher.asks();
        let reading = self.watched(control.read_for_state(how, query == Query::Inspect));
        let ((tree, cover), stopped) = timer.time("read", reading).await;
        if let Some(why) = stopped {
            return Err(why);
        }
        let changed = || Why::new(Code::AppChanged, CHANGED_WHILE_READING);
        let tree = match tree {
            Ok(tree) => tree,
            Err(unread @ Unread::Refused(_)) => {
                self.still_permitted()?;
                // What is in front now says more.
                let front = timer.time("check", self.front()).await?;
                self.switcher.was_refused(cover, &front, asked);
                return Err(match &unread {
                    Unread::Refused(
                        Reason::ScreenMoved | Reason::KeptOut(_) | Reason::NotInFront(_),
                    ) => changed(),
                    unread => Why::from(unread),
                });
            }
            Err(unread) => return Err(Why::from(&unread)),
        };
        self.still_permitted()?;
        let front = tree.front.clone().ok_or_else(changed)?;
        self.guiding.saw(&front);
        self.allowed(&front)?;
        self.switcher.was_told(&tree, asked);
        Ok((front, tree))
    }

    /// Puts a picture into the answer, if the same allowed app was in front
    /// before and after it was taken.
    async fn hand_out(
        &mut self,
        before: Front,
        shot: Shot,
        answer: &mut Answer,
    ) -> Result<(), Why> {
        self.allowed(&before)?;
        let after = self.front().await?;
        if after != before {
            return Err(Why::new(
                Code::AppChanged,
                "the app in front changed while the picture was taken",
            ));
        }
        self.control.accept_image(&shot);
        let name = format!("{}-{}", self.id, shot.id.0);
        answer.app = name_of(&after);
        answer.capture = Some(name.clone());
        let png = Arc::from(shot.png.as_slice());
        answer.png = Some(shot.png);
        self.picture_locked = false;
        self.seen = Some(Seen {
            name,
            shot: shot.id,
            watch: self.control.picture_watch(shot.id),
            orientation: shot.orientation,
            front: after,
            png,
            delivered_at: tokio::time::Instant::now(),
            is_used: false,
        });
        Ok(())
    }

    async fn input(
        &mut self,
        request: &Request,
        capture: Option<&str>,
        show: bool,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let mut seen = self.last_picture(capture)?;
        let inside;
        let request = match request {
            Request::Swipe {
                path: Path::In { way, zones },
                ..
            } => {
                inside = Request::Swipe {
                    path: way_in(zones, *way, &seen.front)?,
                    capture: None,
                    show,
                };
                &inside
            }
            _ => request,
        };
        match request {
            Request::Tap { x, y, press, .. } => {
                point(*x, *y)?;
                press_of(*press)?;
            }
            Request::Swipe {
                path:
                    Path::Points {
                        from,
                        to,
                        seconds,
                        hold,
                    },
                ..
            } => {
                point(from.0, from.1)?;
                point(to.0, to.1)?;
                seconds_of(*seconds)?;
                seconds_of(*hold)?;
            }
            Request::Swipe {
                path: Path::Two {
                    around, seconds, ..
                },
                ..
            } => {
                point(around.0, around.1)?;
                seconds_of(*seconds)?;
            }
            _ => {}
        }
        if let Request::Swipe { path, .. } = request
            && !matches!(path, Path::Way(_))
            && !self.still_permitted()?.protected().is_empty()
        {
            let edge = match fingers(path, None, None)? {
                control::Step::Swipe(swipe) => swipe.begins_at_an_edge(),
                control::Step::Gesture(gesture) => gesture.begins_at_an_edge(),
                _ => None,
            };
            if let Some(reason) = edge {
                return Err(Why::from(&reason));
            }
        }
        let expect = Some(self.app_in(&seen)?);
        let app = name_of(&seen.front);
        self.steps.note(|trail| trail.aims(app, None));
        let points = match request {
            Request::Tap { x, y, .. } => vec![point(*x, *y)?],
            Request::Swipe {
                path: Path::Points { from, .. },
                ..
            } => vec![point(from.0, from.1)?],
            Request::Swipe {
                path: Path::Two { around, .. },
                ..
            } => vec![point(around.0, around.1)?],
            _ => Vec::new(),
        };
        let check = match request {
            Request::Tap { .. } => Comparison::Tap,
            Request::Swipe {
                path: Path::Points { .. },
                ..
            } => Comparison::Drag,
            _ => Comparison::Other,
        };
        let canvas = self.compare(&mut seen, points, check, timer).await?;
        let shot = Some(seen.shot);
        let control = self.asking();
        // Until it is clear how this ends, also when it is dropped halfway.
        self.seen = None;
        let wait = if show {
            control::Wait::Settled
        } else {
            control::Wait::Checked
        };
        let report = match request {
            Request::Tap {
                x, y, press, wait, ..
            } => {
                let tap = Tap {
                    expect,
                    seen: shot,
                    target: Target::Point(point(*x, *y)?),
                    press: press_of(*press)?,
                    wait: wait_of(*wait, show),
                };
                let control = control.keeping_out(self.still_permitted()?.protected());
                let decision = control::PictureDecision {
                    unused_watch: seen
                        .watch
                        .filter(|_| !seen.is_used && *press == Press::Once),
                    delivered_at: seen.delivered_at,
                    original: seen.png.clone(),
                    canvas,
                };
                timer
                    .time(
                        "input",
                        self.watched(control.tap_checked(tap, Some(decision))),
                    )
                    .await
            }
            Request::Swipe {
                path: Path::Way(way),
                ..
            } => {
                let scroll = Scroll {
                    expect,
                    seen: shot,
                    direction: direction(*way),
                    until: None,
                    max_steps: 1,
                };
                timer
                    .time("input", self.watched(control.scroll(scroll)))
                    .await
            }
            Request::Swipe { path, .. } => match fingers(path, expect, shot)? {
                control::Step::Gesture(gesture) => {
                    timer
                        .time("input", self.watched(control.gesture(gesture)))
                        .await
                }
                control::Step::Swipe(swipe) => {
                    let decision = control::PictureDecision {
                        unused_watch: None,
                        delivered_at: seen.delivered_at,
                        original: seen.png.clone(),
                        canvas,
                    };
                    timer
                        .time(
                            "input",
                            self.watched(control.swipe_checked(swipe, Some(Box::new(decision)))),
                        )
                        .await
                }
                _ => return Err(Why::new(Code::Invalid, "this swipe does not work here")),
            },
            Request::Key { key, .. } => {
                let press = KeyPress {
                    key: (*key).into(),
                    expect,
                    seen: shot,
                };
                timer
                    .time("input", self.watched(control.press_key_and(press, wait)))
                    .await
            }
            Request::Type {
                text,
                keyboard,
                keep_words,
                multiline,
                paste,
                ..
            } => {
                let text = control::Type {
                    expect,
                    seen: shot,
                    text: text.clone(),
                    field: field(*keyboard),
                    method: match (keep_words, multiline, paste) {
                        (false, false, false) => Method::Keys,
                        (true, false, false) => Method::KeepWords,
                        (false, true, false) => Method::Multiline,
                        (false, false, true) => Method::Paste,
                        _ => return Err(Why::new(Code::Invalid, "choose one way to type")),
                    },
                    clear: false,
                    submit: false,
                };
                timer
                    .time("input", self.watched(control.type_text_and(text, wait)))
                    .await
            }
            _ => return Err(Why::new(Code::Invalid, "this is not an input")),
        };
        let reusable = report.0.outcome == Outcome::NotSent
            || (matches!(request, Request::Tap { .. })
                && report.0.outcome == Outcome::Sent
                && report.0.capture.is_none()
                && report.0.front.as_ref().is_none_or(|f| *f == seen.front));
        let answer = self.conclude(report, show, timer).await;
        if reusable && self.seen.is_none() {
            seen.is_used |= answer.outcome == Ending::Sent;
            self.seen = Some(seen);
        }
        Ok(answer)
    }

    /// The control module reads the screen and taps in one go. What it read right
    /// before stands in for a picture.
    async fn tap_named(
        &mut self,
        wanted: Wanted,
        press: Press,
        wait: Wait,
        show: bool,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let (mut answer, changed) = self
            .tap_chosen(wanted, None, press, wait, show, timer)
            .await?;
        answer.screen = changed.map(|tree| elements::text(&tree));
        Ok(answer)
    }

    /// Ends well only when the slider says the value. All rules count again for every
    /// move and every reading.
    async fn slide(&mut self, named: &Named, to: f64, timer: &mut Timer) -> Result<Answer, Why> {
        self.recheck_switcher(timer).await;
        let front = timer.time("front", self.front()).await?;
        let expect = expected(&front).ok_or_else(|| Why::from(&Unread::Locked))?;
        let mut first: Option<Slider> = None;
        let direction = control::SlideDirection::default();
        let mut moves = 0;
        loop {
            let goal = (moves < SLIDES).then_some(to);
            let before = first.map(|slider| slider.frame);
            let step = self
                .slide_once(named, goal, before, &expect, direction.clone(), timer)
                .await;
            let (done, slider) = match step {
                Ok(step) => step,
                Err(why) if moves == 0 => return Err(why),
                Err(why) => return Ok(lost(why)),
            };
            first = first.or(slider);
            if let Some(done) = done {
                self.seen = None;
                let is_known = done.0.outcome == Outcome::Sent && done.1.is_none();
                if !is_known {
                    let mut answer = self.conclude(done, false, timer).await;
                    answer.outcome = Ending::Unknown;
                    return Ok(answer);
                }
                moves += 1;
                continue;
            }
            let Some(now) = slider else {
                return Ok(lost(Why::new(Code::ValueUnknown, "no slider was found")));
            };
            let is_there = now.is_at(to);
            let mut answer = match (is_there, moves) {
                (true, 0) => Answer::new(Ending::Ok, None),
                (true, _) => Answer::new(Ending::Sent, None),
                (false, _) => {
                    let why = format!("the slider says {}% and not {to}%", now.value);
                    Answer::new(Ending::Partial, Some(Why::new(Code::OtherValue, why)))
                }
            };
            answer.value = Some(now.value);
            answer.app = name_of(&front);
            return Ok(answer);
        }
    }

    /// Moves it once, or only reads it without `to` or when it is there. An error means
    /// that nothing was sent.
    async fn slide_once(
        &mut self,
        named: &Named,
        to: Option<f64>,
        before: Option<Frame>,
        expect: &Expect,
        direction: control::SlideDirection,
        timer: &mut Timer,
    ) -> Result<(Option<(Report, Option<Why>)>, Option<Slider>), Why> {
        let slide = SlideRead {
            how: Read {
                keep_out: self.still_permitted()?.protected(),
                quick: true,
                reader: READER.into(),
                ..Read::default()
            },
            expect: Some(expect.clone()),
            to: to.unwrap_or_default(),
        };
        let (pick, found) = elements::slider(named.clone(), to, before);
        let control = self.asking();
        let done = timer
            .time(
                "input",
                self.watched(control.slide_in(slide, pick, direction)),
            )
            .await;
        let found = found();
        if done.0.outcome != Outcome::NotSent {
            return Ok((Some(done), found.slider));
        }
        // What it says is on the screen, so it only comes back while the rules hold.
        self.still_permitted()?;
        self.front().await?;
        match (done, found.unfit) {
            ((_, Some(why)), _) => Err(why),
            ((_, None), Some(unfit)) => Err(Why::from(&unfit)),
            ((report, None), None) => match &report.reason {
                Some(Reason::NotPicked(_)) => Ok((None, found.slider)),
                Some(reason @ Reason::NoScreen(_)) => {
                    Err(Why::new(Code::NoData, reason.to_string()))
                }
                Some(reason) => Err(Why::from(reason)),
                None => Err(Why::new(Code::ValueUnknown, "the slider was not moved")),
            },
        }
    }

    async fn glance(&mut self, named: &Named, timer: &mut Timer) -> Result<Answer, Why> {
        let (front, tree) = self.tree(false, Query::Inspect, timer).await?;
        glance_at(&front, &tree, named)
    }

    async fn spot(&mut self, named: &Named, timer: &mut Timer) -> Result<Answer, Why> {
        let (front, tree) = self.tree(false, Query::Partial, timer).await?;
        let app = name_of(&front).ok_or_else(|| Why::from(&Unclear::NoApp))?;
        tree.screen.direction().map_err(|r| Why::from(&r))?;
        let found = elements::spot(&tree, &app, named);
        let mut answer = Answer::new(Ending::Ok, None);
        answer.spot = Some(found.map_err(|why| Why::from(&why))?);
        answer.app = Some(app);
        Ok(answer)
    }

    /// Where a point beside a place is now. What is there has no name, so all rules for a
    /// point count for it.
    async fn beside(
        &mut self,
        spot: &Spot,
        by: (f64, f64),
        timer: &mut Timer,
    ) -> Result<(f64, f64), Why> {
        let (front, tree) = self.tree(false, Query::Partial, timer).await?;
        if front != Front::App(spot.app.clone()) {
            return Err(Why::new(Code::WrongApp, OTHER_APP));
        }
        tree.screen.direction().map_err(|r| Why::from(&r))?;
        if self.seen.as_ref().and_then(|s| s.orientation) != tree.screen.orientation {
            return Err(Why::from(&Reason::Landscape));
        }
        let at = spot.beside(&tree, by).map_err(|why| Why::from(&why))?;
        point(at.0, at.1).map_err(|_| {
            Why::new(
                Code::Invalid,
                "this point beside the place is not on the screen",
            )
        })?;
        Ok(at)
    }

    fn list(&mut self, tree: &Tree, goal: &str) -> Result<elements::List, Why> {
        let allowed =
            zones::for_choices(self.zones(), tree.front.as_ref()).map_err(|r| Why::from(&r))?;
        self.lists
            .add_where(tree, goal, allowed)
            .map_err(|why| Why::from(&why))
    }

    async fn choices(&mut self, goal: &str, timer: &mut Timer) -> Result<Answer, Why> {
        // Most of the screen is left out.
        let (_, tree) = self.tree(false, Query::Inspect, timer).await?;
        let mut answer = Answer::new(Ending::Ok, None);
        answer.app = tree.app.bundle_id.clone();
        answer.list = Some(self.list(&tree, goal)?);
        tree.told.set();
        Ok(answer)
    }

    async fn pick(
        &mut self,
        (screen, number): (&str, usize),
        press: Press,
        next: Option<Option<&str>>,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let (named, goal, layout) = self.lists.resolve(screen, number)?;
        let goal = next.flatten().unwrap_or(&goal);
        let tapped = self.tap_chosen(
            Wanted::Named(named),
            Some(layout),
            press,
            Wait::Seen,
            false,
            timer,
        );
        let (mut answer, changed) = tapped.await?;
        if let Some(tree) = changed {
            answer.app = tree.app.bundle_id.clone();
            answer.list = self.list(&tree, goal).ok();
        } else if next.is_some() && answer.outcome == Ending::Sent {
            // The tap stays sent whatever becomes of this.
            match self.choices(goal, timer).await {
                Ok(now) => (answer.app, answer.list) = (now.app, now.list),
                Err(why) => answer.reason = answer.reason.or(Some(why)),
            }
        }
        Ok(answer)
    }

    /// Also the new screen, if it changed before the tap.
    async fn tap_chosen(
        &mut self,
        wanted: Wanted,
        layout: Option<ChoiceLayout>,
        press: Press,
        wait: Wait,
        show: bool,
        timer: &mut Timer,
    ) -> Result<(Answer, Option<Tree>), Why> {
        let press = press_of(press)?;
        self.recheck_switcher(timer).await;
        let front = timer.time("front", self.front()).await?;
        let expect = expected(&front).ok_or_else(|| Why::from(&Unread::Locked))?;
        let screen = match wanted.what() {
            Wanted::Named(named) => named.screen.clone(),
            Wanted::Spot(spot) if expect != Expect::App(spot.app.clone()) => {
                return Err(Why::new(Code::WrongApp, OTHER_APP));
            }
            _ => None,
        };
        let tap = TapRead {
            how: Read {
                keep_out: self.still_permitted()?.protected(),
                quick: true,
                reader: READER.into(),
                ..Read::default()
            },
            seen: screen,
            expect: Some(expect),
            press,
            wait: wait_of(wait, show),
        };
        let (key, pick, unclear) = elements::with_hint(wanted);
        let (steps, app) = (self.steps.clone(), name_of(&front));
        let pick = move |tree: &Tree, hint| {
            let picked = pick.choose(tree, hint)?;
            let named = elements::named(tree, &picked);
            steps.note(|trail| trail.aims(app.clone(), named));
            Ok(picked)
        };
        let seen = self.seen.take();
        let control = self.asking();
        let mut done = timer
            .time(
                "input",
                self.watched(control.tap_with_hint(tap, key, layout, pick)),
            )
            .await;
        self.steps.tapped(done.0.input);
        // Says what is on the screen, so it only comes back while the rules hold.
        let is_unclear = matches!(done.0.reason, Some(Reason::NotPicked(_)));
        let why = unclear.take().filter(|_| is_unclear && done.1.is_none());
        let changed = self.changed(&mut done).await?;
        if let Some(why) = &why {
            self.still_permitted()?;
            self.front().await?;
            done.1 = Some(Why::from(why));
        }
        done.1 = done.1.or_else(|| after_reading(&done.0, changed.is_some()));
        let was_sent = done.0.outcome != Outcome::NotSent;
        let mut answer = self.conclude(done, show, timer).await;
        if let Some(Unclear::Ambiguous(choices)) = why {
            answer.choices = choices;
        }
        if !was_sent {
            self.seen = seen;
        }
        Ok((answer, changed))
    }

    /// The new screen, if it changed before an input.
    async fn changed(&mut self, done: &mut (Report, Option<Why>)) -> Result<Option<Tree>, Why> {
        let changed = done.0.tree.take().filter(|_| done.1.is_none());
        if let Some(tree) = &changed {
            self.still_permitted()?;
            self.front().await?;
            tree.told.set();
        }
        Ok(changed)
    }

    /// The control module reads the screen and swipes or types in one go.
    async fn by_reading(
        &mut self,
        request: &Request,
        show: bool,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        self.recheck_switcher(timer).await;
        timer.time("front", self.front()).await?;
        let how = Read {
            keep_out: self.still_permitted()?.protected(),
            quick: true,
            reader: READER.into(),
            ..Read::default()
        };
        let seen = self.seen.take();
        let control = self.asking();
        let mut done = match request {
            Request::SwipeRead { way, screen, .. } => {
                let swipe = SwipeRead {
                    how,
                    seen: screen.clone(),
                    direction: direction(*way),
                    // The next reading does not wait for this by itself. Of a screen that
                    // still moves it has only a part, or what was there before.
                    wait: match show {
                        true => control::Wait::Settled,
                        false => control::Wait::Drawn,
                    },
                };
                let swiping = self.watched(control.swipe_read(swipe));
                timer.time("input", swiping).await
            }
            Request::TypeRead {
                text,
                screen,
                keep_words,
                ..
            } => {
                let typed = TypeRead {
                    how,
                    seen: screen.clone(),
                    text: text.clone(),
                    keep_words: *keep_words,
                    wait: match show {
                        true => control::Wait::Settled,
                        false => control::Wait::Checked,
                    },
                };
                let typing = self.watched(control.type_read(typed));
                timer.time("input", typing).await
            }
            _ => return Err(Why::new(Code::Invalid, "this needs a picture")),
        };
        let changed = self.changed(&mut done).await?;
        done.1 = done.1.or_else(|| after_reading(&done.0, changed.is_some()));
        let was_sent = done.0.outcome != Outcome::NotSent;
        let mut answer = self.conclude(done, show, timer).await;
        if !was_sent {
            self.seen = seen;
        }
        answer.screen = changed.map(|tree| elements::text(&tree));
        if was_sent && matches!(request, Request::SwipeRead { read: true, .. }) {
            self.read_after(&mut answer, timer).await;
        }
        Ok(answer)
    }

    /// It only informs, so the outcome stays the same.
    async fn read_after(&mut self, answer: &mut Answer, timer: &mut Timer) {
        let after = self.tree(false, Query::Screen, timer).await;
        tell_after(answer, after);
    }

    /// Works from any app and without a picture, but not on a locked iPhone.
    async fn go(&mut self, to: Go, show: bool, timer: &mut Timer) -> Result<Answer, Why> {
        if to == Go::Back {
            // It is known which app is next, but not whether it is protected.
            return self
                .batch(&[Move::Go { to }], None, show, false, false, timer)
                .await;
        }
        self.switcher.watch.home_rested().await;
        let control = self.asking();
        let keep_out = self.still_permitted()?.protected();
        self.will_go(&[Move::Go { to }])?;
        self.seen = None;
        let before = self.under_switcher().await;
        let mut report = timer
            .time("input", self.watched(control.go(to.into(), keep_out)))
            .await;
        let done = std::slice::from_ref(&report.0);
        if self.has_left(&[Move::Go { to }], done, before) {
            report.0.capture = None;
            self.leave_switcher(report.0.front.as_ref(), timer).await;
        }
        Ok(self.conclude(report, show, timer).await)
    }

    /// Works whatever the rules say and whatever is in front. A picture of the lock
    /// screen still needs the rules.
    async fn lock(&mut self, show: bool, timer: &mut Timer) -> Result<Answer, Why> {
        let front = timer.time("front", self.control.front()).await;
        if front.map_err(|r| Why::from(&r))? == Front::Locked {
            // The button would turn the screen on.
            return Err(Why::new(Code::Locked, "the iPhone is locked"));
        }
        let press = KeyPress {
            key: Key::Lock.into(),
            expect: None,
            seen: None,
        };
        self.seen = None;
        let report = timer.time("input", self.control.press_key(press)).await;
        Ok(self.conclude((report, None), show, timer).await)
    }

    /// Works without a picture, but like everything else not in a protected app.
    async fn button(&mut self, key: Key, show: bool, timer: &mut Timer) -> Result<Answer, Why> {
        let front = timer.time("front", self.front()).await?;
        let press = KeyPress {
            key: key.into(),
            expect: Some(
                expected(&front).ok_or_else(|| Why::new(Code::Locked, "the iPhone is locked"))?,
            ),
            seen: None,
        };
        let control = self.asking();
        self.seen = None;
        let report = timer
            .time("input", self.watched(control.press_key(press)))
            .await;
        Ok(self.conclude(report, show, timer).await)
    }

    fn last_picture(&self, named: Option<&str>) -> Result<Seen, Why> {
        let seen = self.seen.clone().ok_or_else(|| {
            if self.picture_locked {
                return Why::from(&Unread::Locked);
            }
            Why::new(
                Code::NoCapture,
                "an input needs a picture of the screen from just before it",
            )
        })?;
        if named.is_some_and(|name| name != seen.name) {
            return Err(Why::new(Code::OldCapture, "that is not the last picture"));
        }
        Ok(seen)
    }

    fn is_fresh(&self, seen: &Seen) -> Result<(), Why> {
        match seen.delivered_at.elapsed() > self.fresh {
            true => Err(Why::from(&Reason::MayBeCovered)),
            false => Ok(()),
        }
    }

    /// One picture is good for one input. For the next one, `ohand` takes another
    /// by itself, but only goes on if it looks like the one that the caller knows.
    /// Return the last verified frame only when the tap requires the
    /// canvas exception. Nobody gets to see a private comparison.
    async fn compare(
        &self,
        seen: &mut Seen,
        points: Vec<Point>,
        check: Comparison,
        timer: &mut Timer,
    ) -> Result<Option<Arc<[u8]>>, Why> {
        self.is_fresh(seen)?;
        // A drag can move content from one place to another. Compare even
        // a new picture, without extending the original decision interval.
        let exact = check != Comparison::Other;
        if !seen.is_used {
            if check != Comparison::Drag
                && (!exact
                    || seen.watch.is_none()
                    || seen.delivered_at.elapsed() < Duration::from_secs(10))
            {
                return self.still_permitted().map(|_| None);
            }
            if !self.control.holds_image(seen.shot) {
                return Err(Why::from(&Reason::MayBeCovered));
            }
        }
        let before = seen.png.clone();
        let orientation = seen.orientation;
        let watch = seen.watch;
        let check = |shot: &Shot| {
            self.still_permitted()?;
            let current = self.control.picture_watch(shot.id);
            if watch.is_none() || current == watch {
                return Ok(());
            }
            Err(Why::from(&Reason::MayBeCovered))
        };
        let target = points.first().copied();
        let original =
            watch.filter(|_| exact && !seen.is_used && matches!(seen.front, Front::App(_)));
        let sample = |stage| {
            self.control
                .compare_capture(original.map(|watch| (watch, stage)))
        };
        let compared = async {
            let mut shot = sample(control::StopStage::Compare2)
                .await
                .map_err(|r| Why::from(&r))?;
            check(&shot)?;
            tokio::task::spawn_blocking(move || {
                let mut pair = None;
                let alike = (orientation == shot.orientation).then(|| {
                    if exact {
                        // One changed digit can disappear in a tile average.
                        let first = picture::Image::new(before);
                        let middle = picture::Image::new(std::mem::take(&mut shot.png));
                        let same = first.same(&middle);
                        if !same && watch.is_some() {
                            pair = Some(Box::new((first, middle)));
                        }
                        same
                    } else {
                        picture::is_alike(&before, &shot.png, &points)
                    }
                });
                (alike, shot, pair)
            })
            .await
            .map_err(|e| {
                Why::new(
                    Code::Refused,
                    format!("the pictures were not compared: {e}"),
                )
            })
        };
        let (alike, mut shot, pair) = timer.time("compare screen", compared).await?;
        let Some(alike) = alike else {
            let reason = control::tree::Orientation::for_input(shot.orientation)
                .err()
                .unwrap_or(Reason::Landscape);
            return Err(Why::from(&reason));
        };
        let mut canvas_only = false;
        if let (Some(pair), Some(point)) = (pair, target) {
            // A page replacement can leave a button in exactly the same
            // place. Require the changed background to keep moving.
            let next = sample(control::StopStage::Compare3)
                .await
                .map_err(|r| Why::from(&r))?;
            check(&next)?;
            let (latest, animated) = tokio::task::spawn_blocking(move || {
                let animated = next.orientation == orientation
                    && pair
                        .0
                        .animated(&pair.1, &picture::Image::new(&next.png), point);
                (next, animated)
            })
            .await
            .map_err(|_| Why::from(&Reason::Moved))?;
            shot = latest;
            canvas_only = animated;
        }
        if !alike && !canvas_only {
            return Err(Why::new(
                Code::ScreenChanged,
                "the screen does not look like your last picture any more, so nothing was sent",
            ));
        }
        self.is_fresh(seen)?;
        seen.shot = shot.id;
        self.still_permitted()?;
        Ok(canvas_only.then(|| shot.png.into()))
    }

    /// The control module compares this with the app in front right before every
    /// input, so asking the iPhone here as well would only take time.
    fn app_in(&self, seen: &Seen) -> Result<Expect, Why> {
        self.allowed(&seen.front)?;
        expected(&seen.front)
            .ok_or_else(|| Why::new(Code::Locked, "the iPhone was locked in that picture"))
    }

    /// Presses all keys of a row, or none when they are not all there.
    async fn keys(
        &mut self,
        row: &Row,
        show: bool,
        verify: bool,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        if !row.is_allowed() {
            let why = "only the keys of the Calculator can be pressed in a row";
            return Err(Why::new(Code::Invalid, why));
        }
        self.recheck_switcher(timer).await;
        let app = Front::App(row.app.clone());
        self.allowed(&app)?;
        let taps = TapRow {
            retry_after: !verify,
            how: Read {
                keep_out: self.still_permitted()?.protected(),
                quick: !verify,
                is_part: verify,
                reader: READER.into(),
                ..Read::default()
            },
            expect: expected(&app),
            count: row.presses.len(),
            halt: self.halt.clone(),
        };
        let row = row.clone();
        let pick = move |tree: &Tree, when| {
            if verify {
                super::preset::check_display(tree, when)?;
            }
            row.find(tree, when)
        };
        let control = self.asking();
        let seen = self.seen.take();
        let (report, stopped) = self.watched(control.tap_row(taps, pick)).await;
        timer.add(&report.times);
        // The row worker calls the picker on the next reading. Missing or
        // mismatched evidence sets unsure even when the tap went out.
        let verified = verify
            && stopped.is_none()
            && report.taps.stopped.is_none()
            && report.unsure.is_none()
            && matches!(
                report.taps.done.as_slice(),
                [Report {
                    outcome: Outcome::Sent,
                    reason: None,
                    ..
                }]
            );
        let (taps, unsure) = (report.taps, report.unsure);
        let done = taps.done.len();
        let mut last = match (taps.stopped, unsure) {
            (Some(stopped), _) => {
                let mut last = stopped.report;
                if stopped.more_sent > 0 {
                    last.outcome = Outcome::Unknown;
                }
                last
            }
            (None, Some(reason)) => Report::new(Outcome::Unknown, Some(reason)),
            (None, None) => Report::new(Outcome::Sent, None),
        };
        if done == 0 && last.outcome == Outcome::NotSent {
            self.seen = seen;
            if let (Some(Reason::NotPicked(_) | Reason::Incomplete), None) =
                (&last.reason, &stopped)
            {
                let why = "not every key was found by its name";
                return Err(Why::new(Code::ScreenDiffers, why));
            }
        }
        let is_partial = done > 0 && last.outcome == Outcome::NotSent;
        if is_partial {
            // Only for the picture, which shows what the first keys did.
            last.outcome = Outcome::Sent;
        }
        let show = show && last.reason != Some(Reason::Halted);
        last.front = taps.front;
        last.change = taps.change;
        last.input = taps.input;
        let mut answer = self.conclude((last, stopped), show, timer).await;
        if is_partial {
            answer.outcome = Ending::Partial;
        }
        answer.calculator_changed = verify.then_some(verified);
        answer.done = Some(done);
        Ok(answer)
    }

    /// Everything about these steps that is checked before the first one goes out, for a run
    /// and for a check. What is about the rules or the screen as a whole ends both.
    async fn prepare(
        &mut self,
        moves: &[Move],
        capture: Option<&str>,
        sequence: bool,
        problems: &mut Problems,
        timer: &mut Timer,
    ) -> Result<Prepared, Why> {
        let opened = moves.iter().enumerate().filter_map(|(i, step)| match step {
            Move::Open { app, link } => Some((i, app, link.as_ref())),
            _ => None,
        });
        let opened: Vec<_> = opened.collect();
        // What goes out is what was checked, not what came.
        let mut links = Vec::with_capacity(opened.len());
        for (i, app, link) in &opened {
            let link = link.map(|link| self.rules.check_link(app, link));
            let link = link.transpose().map(|link| link.map(Checked::into_link));
            links.push(problems.of(*i, link)?.flatten());
        }
        let named: Vec<_> = opened.iter().map(|(_, app, _)| app.as_str()).collect();
        let found = match problems {
            _ if named.is_empty() => Vec::new(),
            // The next step would already press something in the wrong app.
            Problems::First => {
                let found = timer.time("find app", self.locate(&named, false)).await?;
                found.into_iter().map(|app| app.bundle_id).collect()
            }
            Problems::All(_) => {
                let mut found = Vec::with_capacity(named.len());
                for ((i, ..), name) in opened.iter().zip(&named) {
                    let app = timer.time("find app", self.locate(&[name], false)).await;
                    let app = problems.of(*i, app)?.and_then(|mut app| app.pop());
                    found.push(app.map_or_else(|| NO_APP.into(), |app| app.bundle_id));
                }
                found
            }
        };
        let (mut found, mut links) = (found.into_iter(), links.into_iter());
        let moves: Vec<Move> = moves
            .iter()
            .map(|step| match step {
                Move::Open { .. } => Move::Open {
                    app: found.next().unwrap_or_default(),
                    link: links.next().flatten(),
                },
                step => step.clone(),
            })
            .collect();
        for step in &moves {
            if let Move::Open { app, .. } = step {
                self.uses.add(app);
            }
        }
        let (mut steps, mut whys) = (Vec::new(), Vec::new());
        for (i, step) in moves.iter().enumerate() {
            let (mut step, why) = match problems.of(i, step_of(step))? {
                Some(made) => made,
                None => (stand_in(step), None),
            };
            if let control::Step::Open(app) = &mut step
                && matches!(moves.get(i + 1), Some(Move::TapNamed { .. }))
            {
                // Open the input channel while confirming the launch.
                app.ready = true;
            }
            steps.push(step);
            whys.push(why);
        }
        let recents = |step: &Move| matches!(step, Move::Go { to: Go::Recents });
        let touches = |step: &Move| {
            matches!(
                step,
                Move::Tap { .. }
                    | Move::TapNamed { .. }
                    | Move::TapSpot { .. }
                    | Move::TapInside { .. }
                    | Move::Swipe { .. }
                    | Move::Type { .. }
                    | Move::Key { .. }
            )
        };
        match problems {
            Problems::First => self.recheck_switcher(timer).await,
            // Waiting for that takes a picture.
            Problems::All(_) => {}
        }
        let switcher_from =
            match self.switcher.is_open() && !self.rules.permit()?.protected().is_empty() {
                true => Some(0),
                false => moves.iter().position(recents),
            };
        // Its cards stay on the screen for a moment after an app was opened.
        for (i, _) in moves
            .iter()
            .enumerate()
            .skip(switcher_from.unwrap_or(moves.len()))
            .filter(|(_, step)| touches(step))
        {
            let mut why = Why::from(&Reason::AppSwitcher);
            why.message = SWITCHER.into();
            problems.of::<()>(i, Err(why))?;
        }
        // Opening an app needs no picture, and later steps then expect that app.
        let opens = matches!(moves.first(), Some(Move::Open { .. } | Move::Go { .. }));
        let by_name = capture.is_none() && is_by_name(&moves);
        let needs = || moves.iter().position(needs_picture).unwrap_or_default();
        let mut seen = match self.last_picture(capture) {
            _ if opens && capture.is_none() && !moves.iter().any(needs_picture) => None,
            _ if by_name => None,
            Err(_) if opens && capture.is_none() => None,
            seen => problems.of(needs(), seen)?,
        };
        let mut is_compared = true;
        let mut decision = None;
        if let Some(seen) = &mut seen {
            let points = moves.iter().map_while(|step| match step {
                Move::Tap { x, y, .. }
                | Move::Swipe {
                    path: Path::Points { from: (x, y), .. } | Path::Two { around: (x, y), .. },
                } => Some(point(*x, *y)),
                _ => None,
            });
            match problems {
                Problems::First => {
                    let points = points.collect::<Result<Vec<_>, _>>()?;
                    let check = match moves.iter().find(|m| needs_picture(m)) {
                        Some(Move::Tap { .. }) => Comparison::Tap,
                        Some(Move::Swipe {
                            path: Path::Points { .. },
                        }) => Comparison::Drag,
                        _ => Comparison::Other,
                    };
                    let canvas = self.compare(seen, points, check, timer).await?;
                    if check != Comparison::Other {
                        decision = Some(Box::new(control::PictureDecision {
                            unused_watch: None,
                            delivered_at: seen.delivered_at,
                            original: seen.png.clone(),
                            canvas,
                        }));
                    }
                }
                // Comparing takes another picture, and that one would count then.
                Problems::All(_) => {
                    is_compared = !seen.is_used;
                    problems.of(needs(), self.is_fresh(seen))?;
                }
            }
        }
        let expect = match &seen {
            Some(seen) if !opens => Some(self.app_in(seen)?),
            None if by_name => {
                let front = timer
                    .time("front", self.initial_front(sequence))
                    .await
                    .inspect_err(|_| {
                        if sequence {
                            self.calls.skips().taps_stop = Some(control::TapsStop::InitialFront);
                        }
                    })?;
                Some(expected(&front).ok_or_else(|| Why::from(&Unread::Locked))?)
            }
            _ => None,
        };
        // Before the first step goes out.
        for i in misplaced(&moves, expect.as_ref()) {
            problems.of::<()>(i, Err(Why::from(&Unclear::OtherApp)))?;
        }
        let batch = Batch {
            expect,
            seen: seen.map(|seen| seen.shot),
            keep_out: self.still_permitted()?.protected(),
            show: false,
            time: Some(batch_time()),
            steps,
            halt: self.halt.clone(),
            gate: Some(Arc::new(Links {
                apart: Apart(self.switcher.watch.clone()),
                rules: self.rules.clone(),
            })),
        };
        Ok(Prepared {
            decision,
            moves,
            batch,
            whys,
            may_show: switcher_from.is_none(),
            is_compared,
        })
    }

    /// What `prepare` and the control module say about these steps, and nothing is sent. The
    /// run itself uses none of it.
    async fn check_run(
        &mut self,
        moves: &[Move],
        capture: Option<&str>,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let mut problems = Problems::All(BTreeMap::new());
        let ready = self
            .prepare(moves, capture, false, &mut problems, timer)
            .await?;
        let Problems::All(mut problems) = problems else {
            return Err(Why::new(Code::Refused, "nothing was checked"));
        };
        // A run would end before it looks.
        let looks = problems.is_empty() && ready.is_compared;
        let control = self.asking();
        let checking = self.watched(control.check_batch(ready.batch, looks));
        let (report, stopped) = timer.time("check", checking).await;
        if let Some(why) = stopped {
            return Err(why);
        }
        let report = report.map_err(|reason| Why::from(&reason))?;
        for (i, reason) in &report.problems {
            if problems.contains_key(i) {
                continue;
            }
            let unclear = ready
                .whys
                .get(*i)
                .and_then(Option::as_ref)
                .and_then(WhyNot::take);
            let why = match self.unclear(unclear, Some(reason)).await {
                Some(unclear) => unclear?.0,
                None => Why::from(reason),
            };
            problems.insert(*i, why);
        }
        let not_checked = report
            .unsure
            .iter()
            .filter(|(i, _)| !problems.contains_key(i));
        let not_checked = not_checked.map(|(i, why)| Unchecked {
            step: Some(i + 1),
            line: None,
            message: match why {
                Unsure::NotLooked if problems.is_empty() => NOT_COMPARED.into(),
                why => why.as_str().into(),
            },
        });
        let not_checked = not_checked.collect();
        // The rules may have changed, and this says what is on the screen.
        self.still_permitted()?;
        let problems = problems.into_iter().map(|(i, why)| Problem {
            step: i + 1,
            line: None,
            why,
        });
        Ok(Answer::checked(answer::Checked {
            problems: problems.collect(),
            not_checked,
        }))
    }

    /// Why a tap by name found nothing, if that is why it ended. It says what is on the
    /// screen, so it only comes back while the rules hold.
    async fn unclear(
        &self,
        why: Option<Unclear>,
        reason: Option<&Reason>,
    ) -> Option<Result<(Why, Vec<Choice>), Why>> {
        let is_unclear = matches!(reason, Some(Reason::NotPicked(_)));
        let unclear = why.filter(|_| is_unclear)?;
        let may_say = match self.still_permitted() {
            Ok(_) => self.front().await.map(|_| ()),
            Err(why) => Err(why),
        };
        Some(may_say.map(|()| {
            let why = Why {
                message: unclear.in_batch(),
                ..Why::from(&unclear)
            };
            match unclear {
                Unclear::Ambiguous(several) => (why, several),
                _ => (why, Vec::new()),
            }
        }))
    }

    /// Stops at the first step that fails or whose result is not certain.
    async fn batch(
        &mut self,
        moves: &[Move],
        capture: Option<&str>,
        show: bool,
        sequence: bool,
        read: bool,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        // Before the first step goes out.
        let mut problems = Problems::First;
        let ready = self.prepare(moves, capture, sequence, &mut problems, timer);
        let Prepared {
            decision,
            moves,
            batch,
            whys,
            may_show,
            ..
        } = ready.await?;
        let batch = Batch {
            show: show && may_show,
            ..batch
        };
        self.will_go(&moves)?;
        let before = self.under_switcher().await;
        let control = self.asking();
        self.seen = None;
        let send = async {
            if sequence && read {
                control.taps_with_result(batch).await
            } else if sequence {
                control.tap_sequence(batch).await
            } else {
                control.batch_checked(batch, decision).await
            }
        };
        let (mut report, mut stopped) = timer.time("input", self.watched(send)).await;
        let mut choices = Vec::new();
        if let (Some(at), None) = (&report.stopped, &stopped) {
            // The first unsent step can be earlier than the missing name
            // when all the names were checked before the first contact.
            let why = if sequence {
                whys.iter().flatten().find_map(WhyNot::take)
            } else {
                whys.get(at.step)
                    .and_then(Option::as_ref)
                    .and_then(WhyNot::take)
            };
            match self.unclear(why, at.report.reason.as_ref()).await {
                None => {}
                Some(Err(why)) => stopped = Some(why),
                Some(Ok((why, several))) => (stopped, choices) = (Some(why), several),
            }
        }
        if report.stopped.is_none() && self.has_left(&moves, &report.done, before) {
            // Without a picture of its own, a batch does not say what is in front.
            let named = report.done.iter().rev().find_map(|r| r.front.clone());
            report.front = report.front.or(named);
            self.leave_switcher(report.front.as_ref(), timer).await;
        }
        let done = report.done.len();
        // Whoever ended it wants something else now.
        let was_halted = report
            .stopped
            .as_ref()
            .is_some_and(|stopped| stopped.report.reason == Some(Reason::Halted));
        let stops = report.stopped.is_some();
        let uncertain = report
            .stopped
            .as_ref()
            .filter(|stop| stop.report.outcome == Outcome::Unknown)
            .map(|stop| (stop.step, stop.more_sent));
        let added = report.added_to().map(|_| Reason::TextAdded);
        let mut last = match report.stopped {
            None => {
                let mut last = report
                    .done
                    .last()
                    .cloned()
                    .ok_or_else(|| Why::new(Code::Refused, "there was nothing to do"))?;
                // Waiting sends nothing, but the steps before it did.
                last.outcome = Outcome::Sent;
                if matches!(last.reason, None | Some(Reason::TextAdded)) {
                    last.reason = added;
                }
                last
            }
            Some(stopped) => {
                let mut last = stopped.report;
                if stopped.more_sent > 0 {
                    last.outcome = Outcome::Unknown;
                }
                last
            }
        };
        let sent = done > 0 || last.outcome != Outcome::NotSent;
        let partial = done > 0 && last.outcome == Outcome::NotSent;
        // The keys of a text went out, but nobody knows that it is there.
        let is_cut = stops
            && last.outcome == Outcome::Sent
            && matches!(moves.get(done), Some(Move::Type { .. }))
            && done + 1 < moves.len();
        last.front = report.front;
        last.capture = report.capture;
        last.change = report.change;
        last.input = report.input;
        if partial {
            // Only for the picture, which shows what the first steps did.
            last.outcome = Outcome::Sent;
        }
        let show = show && sent && !was_halted;
        let mut answer = self.conclude((last, stopped), show, timer).await;
        if partial || is_cut {
            answer.outcome = Ending::Partial;
        }
        answer.done = Some(done);
        if let Some((step, more)) = uncertain {
            if let Some(tap) = &mut report.stopped_tap
                && let Some((front, _)) = &tap.screen
                && (self.still_permitted().is_err()
                    || self.allowed(front).is_err()
                    || (show
                        && (answer.capture.is_none()
                            || answer.png.as_ref().is_none_or(Vec::is_empty)
                            || answer.app != name_of(front))))
            {
                tap.screen = None;
            }
            answer.recovery = Some(answer::Recovery::new(
                step,
                more,
                report.stopped_tap.as_ref(),
            ));
        }
        answer.choices = choices;
        Ok(answer)
    }

    /// Whether something else than Settings is in front, for sure.
    async fn is_elsewhere(&self) -> bool {
        let front = self.control.front().await;
        matches!(front, Ok(front @ (Front::App(_) | Front::Home)) if !guiding::is_settings(&front))
    }

    /// Whether the owner protects this app, which may then only be opened.
    fn may_open(&self, bundle_id: &str, has_link: bool) -> Result<bool, Why> {
        let policy = self.rules.permit()?;
        if !policy.may_open(bundle_id) {
            return Err(Why::new(Code::Protected, "the owner protects this app"));
        }
        if has_link && !policy.may_follow_links(bundle_id) {
            return Err(Why::new(Code::Protected, NO_LINK));
        }
        self.uses.add(bundle_id);
        Ok(policy.protects(bundle_id))
    }

    async fn open(
        &mut self,
        app: &str,
        link: Option<&str>,
        show: bool,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let mut found = timer.time("find app", self.locate(&[app], true)).await?;
        let Located {
            bundle_id,
            by_sound,
        } = found.remove(0);
        let mut is_guided = self.may_open(&bundle_id, link.is_some())?;
        let mut launch = Launch {
            app: bundle_id,
            link: link.map(Into::into),
            // From then on the iPhone tells when the owner leaves Settings.
            ready: is_guided,
            ..Launch::default()
        };
        let mut control = self.asking();
        if show && !is_guided {
            control = control.keeping_out(self.still_permitted()?.protected());
        }
        self.seen = None;
        self.under_switcher().await;
        let mut was_elsewhere = is_guided && self.is_elsewhere().await;
        let leaving = self.guiding.leaving();
        let image_start = (show && link.is_none()).then_some(timer.started);
        let open = |app| control.open_since(app, image_start);
        let mut report = timer
            .time("input", self.watched(open(launch.clone())))
            .await;
        let meant = match report.1 {
            None => control.app_meant(app, &report.0).await,
            Some(_) => None,
        };
        if let Some(bundle_id) = meant {
            is_guided = self.may_open(&bundle_id, link.is_some())?;
            was_elsewhere = is_guided && self.is_elsewhere().await;
            launch.app = bundle_id;
            launch.ready = is_guided;
            report = timer
                .time("input again", self.watched(open(launch.clone())))
                .await;
        }
        let mut tries = "the app was opened";
        if is_behind(&report) {
            // Opening twice does no harm, and from the Home Screen nothing is in
            // the way.
            self.switcher.watch.home_rested().await;
            let keep_out = self.rules.permit().map(|rules| rules.protected());
            let going = control.go(control::Go::Home, keep_out.unwrap_or_default());
            let home = timer.time("home", self.watched(going)).await;
            if home.0.outcome == Outcome::Sent && home.1.is_none() {
                // It has the address already.
                launch.link = None;
                tries = "the app was opened twice, the second time from the Home Screen,";
                let first = report.0.outcome;
                report = timer.time("input again", self.watched(open(launch))).await;
                // The first one went out, whatever became of the second.
                if report.0.outcome == Outcome::NotSent {
                    report.0.outcome = first;
                }
            }
        }
        if self.switcher.is_open() {
            report.0.capture = None;
            if report.0.outcome == Outcome::Sent && report.0.reason.is_none() {
                self.leave_switcher(report.0.front.as_ref(), timer).await;
            }
        }
        match report.0.outcome {
            Outcome::NotSent => leaving.stayed(),
            Outcome::Sent if was_elsewhere => {
                leaving.stayed();
                self.guiding.opened(READER, self.takes());
            }
            // It was there already.
            Outcome::Sent if is_guided => leaving.stayed(),
            _ => drop(leaving),
        }
        let is_behind = is_behind(&report);
        let mut answer = self.conclude(report, show, timer).await;
        if is_guided
            && answer
                .reason
                .as_ref()
                .is_some_and(|w| w.code == Code::NoPicture.as_str())
        {
            answer.reason = Some(Why::new(
                Code::NoPicture,
                format!("there is no picture: {GUIDED}"),
            ));
        }
        if is_behind {
            answer.reason = Some(Why::new(
                Code::NotInFront,
                format!(
                    "{tries} and is not in front. Something on the iPhone may be waiting for an \
                     answer; look at it with `ohand screen --image`"
                ),
            ));
        }
        answer.found_by_sound = by_sound;
        Ok(answer)
    }

    /// Opens an app with a link that was checked. It is sent once, whatever comes of it:
    /// the second time could do something twice.
    async fn follow(
        &mut self,
        app: &str,
        link: String,
        show: bool,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let launch = Launch {
            app: app.into(),
            link: Some(link),
            ..Launch::default()
        };
        self.uses.add(app);
        self.seen = None;
        self.under_switcher().await;
        let (rules, before) = (self.rules.clone(), self.policy.clone());
        let uses = self.uses.clone();
        let (to, link) = (launch.app.clone(), launch.link.clone());
        let control = self.control.asking_first(move || {
            let still = still_permitted(&rules, before.as_ref(), &uses);
            let still = still.and_then(|_| rules.check_link(&to, link.as_deref().unwrap_or("")));
            still.map(|_| ()).map_err(|why| why.message)
        });
        let mut report = timer
            .time("input", self.watched(control.open(launch)))
            .await;
        if self.switcher.is_open() {
            report.0.capture = None;
            if report.0.outcome == Outcome::Sent && report.0.reason.is_none() {
                self.leave_switcher(report.0.front.as_ref(), timer).await;
            }
        }
        let is_behind = is_behind(&report);
        let mut answer = self.conclude(report, show, timer).await;
        if is_behind {
            answer.reason = Some(Why::new(Code::NotInFront, LINK_BEHIND));
        }
        Ok(answer)
    }

    /// Whether a login could begin now, up to where the vault would be asked. Nothing is
    /// noted, so the login itself does all of this again.
    async fn check_login(&mut self, entry: &str, timer: &mut Timer) -> Result<Answer, Why> {
        let (allowed, unsure) = self.before_the_vault(entry, false, timer).await?;
        logins::may_ask(self.rules.folder(), &allowed)?;
        self.still_permitted()?;
        let field = unsure.map(Unsure::as_str);
        let not_checked = field.into_iter().chain([VAULT_NOT_ASKED]);
        let not_checked = not_checked.map(|message| Unchecked {
            step: None,
            line: None,
            message: message.into(),
        });
        Ok(Answer::checked(answer::Checked {
            problems: Vec::new(),
            not_checked: not_checked.collect(),
        }))
    }

    /// Everything about a login that is checked before the vault is asked. Only one that is
    /// `real` gets the iPhone ready for it.
    async fn before_the_vault(
        &mut self,
        entry: &str,
        real: bool,
        timer: &mut Timer,
    ) -> Result<(Allowed, Option<Unsure>), Why> {
        let dir = self.rules.folder().to_owned();
        let allowed = logins::find(&dir, entry, self.login_for.as_ref().map(|by| &by.agent))?;
        let by = self.login_for.as_ref().map(|by| by.agent.clone());
        // An agent that may not use the app does not log in to it either.
        let closed = match &by {
            Some(_) => screens::closed_to(&dir, by.as_ref()),
            None => Ok(Vec::new()),
        };
        let closed = closed.map_err(|e| Why::new(Code::RulesUnreadable, e.to_string()))?;
        if closed
            .iter()
            .any(|app| app.eq_ignore_ascii_case(&allowed.app))
        {
            return Err(Why::new(Code::Protected, screens::CLOSED));
        }
        if real {
            self.recheck_switcher(timer).await;
        }
        let front = self.front().await?;
        if front != Front::App(allowed.app.clone()) {
            return Err(match front {
                Front::Locked => Why::new(Code::Locked, "the iPhone is locked"),
                _ => Why::new(
                    Code::WrongApp,
                    "the app that the owner allowed this entry for is not in front",
                ),
            });
        }
        let expect = Expect::App(allowed.app.clone());
        let unsure = match real {
            true => self.control.password_field(expect).await.map(|()| None),
            false => self.control.check_password_field(expect).await,
        };
        let unsure = unsure.map_err(|reason| Why::from(&reason))?;
        Ok((allowed, unsure))
    }

    /// Types the password of an entry into the app that the owner allowed it for. It is only
    /// asked for once there is a field for it, and nothing here is tried twice.
    async fn log_in(
        &mut self,
        entry: &str,
        submit: bool,
        timer: &mut Timer,
    ) -> Result<Answer, Why> {
        let program = self.vault.clone();
        let dir = self.rules.folder().to_owned();
        let (allowed, _) = self.before_the_vault(entry, true, timer).await?;
        let expect = Expect::App(allowed.app.clone());
        // Check before each key, even inside a group.
        let (rules, before) = (self.rules.clone(), self.policy.clone());
        let uses = self.uses.clone();
        let (ending, folder, entry) = (self.ending.clone(), dir.clone(), allowed.clone());
        let may_go_on = self.login_for.as_ref().map(|by| by.may_go_on.clone());
        let goes_on = may_go_on.clone();
        let control = self.control.asking_first(move || {
            if ending.is_cancelled() {
                return Err(ENDED.into());
            }
            may_go_on.as_ref().map_or(Ok(()), |ask| ask())?;
            let still = still_permitted(&rules, before.as_ref(), &uses);
            still.map_err(|why| why.message)?;
            logins::still_allowed(&folder, &entry).map_err(|e| e.to_string())
        });
        let still_allowed = || {
            let not_allowed = |why| Why::new(Code::NotAllowed, why);
            let goes_on = goes_on.as_ref().map_or(Ok(()), |ask| ask());
            goes_on.map_err(not_allowed)?;
            logins::check_grant(&dir, &allowed)
        };
        let place = allowed.place();
        let ended = || Why::new(Code::Stopped, ENDED);
        if self.ending.is_cancelled() {
            return Err(ended());
        }
        let secret = async {
            // Only count a request once the first permission check has passed.
            logins::asking(&dir, &allowed)?;
            vault::leave_no_dump();
            let secret = program.password(&allowed.program, &place);
            let secret = timeout(self.agreeing, secret).await;
            Ok::<_, Why>(secret.unwrap_or(Err(Failure::Late)))
        };
        let secret = tokio::select! {
            biased;
            () = self.ending.cancelled() => return Err(ended()),
            secret = self.while_permitted(secret, still_allowed) => secret??,
        };
        if matches!(secret, Ok(_) | Err(Failure::NotInstalled)) {
            logins::came(&dir, &allowed)?;
        }
        let secret = secret.map_err(|e| Why::new(Code::VaultFailed, e.to_string()))?;
        if self.ending.is_cancelled() {
            return Err(ended());
        }
        let unreadable = |e: crate::phone::Error| Why::new(Code::RulesUnreadable, e.to_string());
        // Before the first key, so that it also holds when this process ends halfway.
        let by = self.login_for.as_ref().map(|by| by.agent.clone());
        let before = screens::close(&dir, &allowed.app, by.as_ref()).map_err(unreadable)?;
        // The owner may have taken it back meanwhile.
        if let Err(why) = logins::begin(&dir, &allowed) {
            screens::undo(&dir, before).map_err(unreadable)?;
            return Err(why);
        }
        if let Some(by) = &self.login_for {
            by.typing.cancel();
        }
        self.seen = None;
        let typing = control.type_password(expect, secret, submit);
        let (report, stopped) = self.watched_with(typing, still_allowed).await;
        // Right before a key it only says that it was refused.
        let is_refused = matches!(report.reason, Some(Reason::Refused(_)));
        let refused = || self.still_permitted().and_then(|_| still_allowed()).err();
        let stopped = stopped.or_else(|| is_refused.then(refused).flatten());
        let went = match report.outcome {
            Outcome::Sent => Some(Went::Out),
            Outcome::NotSent => Some(Went::Nowhere),
            // It counts as cut off.
            Outcome::Unknown => None,
        };
        let mut noted = went.map_or(Ok(()), |went| logins::ended(&dir, &allowed, went));
        if went == Some(Went::Nowhere) {
            noted = noted.and(screens::undo(&dir, before));
        }
        if report.outcome != Outcome::NotSent && stopped.is_none() {
            // The login is not over yet. How it went is known, whatever ends this.
            tokio::select! {
                () = self.ending.cancelled() => {}
                _ = self.while_permitted(sleep(self.last_letter), || Ok(())) => {}
            }
        }
        let mut answer = self.conclude((report, stopped), false, timer).await;
        // Whether something changed on the screen says nothing about the login.
        answer.state = None;
        if let Err(e) = noted
            && answer.reason.is_none()
        {
            answer.reason = Some(Why::new(Code::RulesUnreadable, e.to_string()));
        }
        Ok(answer)
    }

    /// Gives up on what sends nothing once the owner changes the rules.
    async fn while_permitted<T>(
        &self,
        work: impl Future<Output = T>,
        still: impl Fn() -> Result<(), Why>,
    ) -> Result<T, Why> {
        let check = || self.still_permitted().and_then(|_| still());
        tokio::pin!(work);
        loop {
            check()?;
            tokio::select! {
                biased;
                // A new grant can arrive between checks, even for the same entry.
                done = &mut work => return check().map(|()| done),
                () = sleep(WATCH) => {}
            }
        }
    }

    /// Runs an input, and stops it when the owner changes the rules meanwhile.
    async fn watched<T: Interrupted>(&self, input: impl Future<Output = T>) -> (T, Option<Why>) {
        self.watched_with(input, || Ok(())).await
    }

    /// The same, and `still` can stop it too.
    async fn watched_with<T: Interrupted>(
        &self,
        input: impl Future<Output = T>,
        still: impl Fn() -> Result<(), Why>,
    ) -> (T, Option<Why>) {
        tokio::pin!(input);
        loop {
            tokio::select! {
                biased;
                report = &mut input => return (report, None),
                () = sleep(WATCH) => {
                    let Err(why) = self.still_permitted().and_then(|_| still()) else {
                        continue;
                    };
                    // The report still says whether anything was sent.
                    let (_, report) = tokio::join!(self.control.stop(), input);
                    let why = report.was_interrupted().then_some(why);
                    return (report, why);
                }
            }
        }
    }

    async fn conclude(
        &mut self,
        (report, stopped): (Report, Option<Why>),
        show: bool,
        timer: &mut Timer,
    ) -> Answer {
        // The control module knows only the words.
        let refused = matches!(report.reason, Some(Reason::Refused(_)));
        let refused = refused.then(|| self.still_permitted().err()).flatten();
        let why = stopped.or(refused);
        let why = why.or_else(|| report.reason.as_ref().map(Why::from));
        let why = why.map(|mut why| {
            for left in report.left_behind() {
                why.message += ". ";
                why.message += left;
            }
            why
        });
        let ending = match report.is_partial() {
            true => Ending::Partial,
            false => report.outcome.into(),
        };
        let mut answer = Answer::new(ending, why);
        answer.input = report.input;
        answer.state = match (report.outcome, report.change) {
            (Outcome::Sent, Change::Changed) => Some(Noticed::Seen),
            (Outcome::Sent, Change::Same) => Some(Noticed::NoChange),
            _ => None,
        };
        let was_named = report.front.is_some();
        let fronts = [
            report.reason.as_ref().and_then(Reason::front),
            report.front.as_ref(),
        ];
        let fronts = fronts.into_iter().flatten();
        fronts.for_each(|front| self.guiding.saw(front));
        let front = report.front.filter(|front| self.allowed(front).is_ok());
        answer.app = front.as_ref().and_then(name_of);
        if report.outcome == Outcome::NotSent || !show {
            return answer;
        }
        let picture = async {
            let front = front.ok_or_else(|| {
                let why = match was_named {
                    true => "the owner protects the app in front, or it cannot be told",
                    false => "it is not known which app is in front now",
                };
                Why::new(Code::NoPicture, why)
            })?;
            let shot = match report.capture {
                Some(shot) => shot,
                None => {
                    sleep(OPENING).await;
                    self.control
                        .keeping_out(self.still_permitted()?.protected())
                        .capture()
                        .await
                        .map_err(|r| Why::from(&r))?
                }
            };
            self.hand_out(front, shot, &mut answer).await
        };
        if let Err(why) = timer.time("picture", picture).await {
            // It only informs, so the outcome of the input stays the same.
            let first = answer.reason.take();
            let before = first
                .as_ref()
                .map_or(String::new(), |w| format!("{}. ", w.message));
            let message = format!("{before}There is no picture: {}", why.message);
            answer.reason = Some(match first {
                Some(first) => Why { message, ..first },
                None => Why::new(Code::NoPicture, message),
            });
        }
        answer
    }
}

/// What is known about the iPhone. It never says which app is in front.
pub(crate) async fn describe(control: &Control) -> Found {
    describe_with_front(control).await.0
}

/// Also what is in front, only for the one who may know it. `None` when that was not asked.
pub(crate) async fn describe_with_front(
    control: &Control,
) -> (Found, Option<Result<Front, Reason>>) {
    let mut said = None;
    let mut found = Found::new("saved", "tailscale");
    match control.link() {
        Link::Up | Link::Quiet => {
            // From its turn on, the control module limits the answer.
            let asked = control.front_and_power(TURN).await;
            if matches!(asked, Err(Reason::Waited | Reason::Busy)) {
                return (Found::busy(), asked.err().map(Err));
            }
            said = Some(match &asked {
                Ok((front, _)) => Ok(front.clone()),
                Err(reason) => Err(reason.clone()),
            });
            let asked = status::answered(asked);
            found.connected = asked.is_ok();
            // There is no connection before the image is mounted.
            found.developer_image = Some(true);
            found.error = asked.as_ref().err().cloned();
            if let Ok(Some((front, power))) = asked {
                found.error = front.asks().map(|asks| asks.as_str().into());
                let health = Health::from(Some(front), power).await;
                found.developer_mode = health.developer_mode;
                found.locked = health.locked;
                found.battery = health.power.percent;
                found.charging = health.power.charging;
                let is_usable = found.locked != Some(true) && found.developer_mode != Some(false);
                if found.error.is_none() && is_usable && control.are_apps_silent() {
                    found.error = Some(APPS_SILENT.into());
                }
            }
        }
        Link::Connecting => found.error = Some("connecting".into()),
        Link::Preparing(what) => {
            found.connected = true;
            found.error = Some(what);
        }
        Link::Down { error, .. } => found.error = Some(error),
    }
    (found, said)
}

/// Waits for the connection. `was_up`: it worked before. `rules` can end the wait.
pub(crate) async fn until_connected(
    control: &Control,
    was_up: bool,
    rules: Option<&Rules>,
    say: Say<'_>,
) -> Result<(), Why> {
    let began = tokio::time::Instant::now();
    let mut said = String::new();
    let mut failures_before = None;
    loop {
        let limit = match control.link() {
            Link::Up | Link::Quiet => return Ok(()),
            Link::Down {
                error,
                failures,
                retry_in,
            } => {
                // A connection that worked is tried again in a moment, so
                // wait for that one try.
                let before = *failures_before.get_or_insert(failures);
                if !was_up || failures > before || retry_in > SOON {
                    return Err(Why::new(Code::NotConnected, error));
                }
                CONNECTING
            }
            Link::Connecting => CONNECTING,
            Link::Preparing(what) => {
                if what != said {
                    say(&what);
                    said = what;
                }
                PREPARING
            }
        };
        if began.elapsed() > limit {
            return Err(Why::new(
                Code::NotConnected,
                "the iPhone did not answer in time",
            ));
        }
        if let Some(rules) = rules {
            rules.permit()?;
        }
        sleep(POLL).await;
    }
}

/// Line breaks, characters that change how a terminal shows the rest, and those that
/// only a program sees.
pub(super) fn is_harmful(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

/// Without these, because apps and other people choose such texts.
pub(super) fn shown(name: &str) -> String {
    name.replace(is_harmful, " ").trim().into()
}

const LINK_BEHIND: &str = "the link was sent once, and the app is not in front. The link may have led \
                           to another app; look at it with `ohand screen --image` before anything else";

/// Whether an app was opened and something else is in front.
fn is_behind((report, stopped): &(Report, Option<Why>)) -> bool {
    let elsewhere = |front: &Front| matches!(front, Front::App(_) | Front::Home);
    stopped.is_none() && matches!(&report.reason, Some(Reason::NotInFront(f)) if elsewhere(f))
}

fn wait_of(wait: Wait, show: bool) -> control::Wait {
    match wait {
        _ if show => control::Wait::Settled,
        Wait::Sent => control::Wait::Sent,
        Wait::Seen => control::Wait::Seen,
    }
}

/// The slider was moved, and then nothing could be read.
fn lost(why: Why) -> Answer {
    let message = format!(
        "the slider was moved, but its value is not known now: {}",
        why.message
    );
    Answer::new(Ending::Unknown, Some(Why { message, ..why }))
}

/// `None` when it is locked.
fn expected(front: &Front) -> Option<Expect> {
    Some(match front {
        Front::App(id) => Expect::App(id.clone()),
        Front::Home => Expect::Home,
        Front::Locked => return None,
        // No app has this ID, so it stops when the iPhone does name one.
        Front::Hidden | Front::Unclear(_) => Expect::App("hidden".into()),
    })
}

fn name_of(front: &Front) -> Option<String> {
    match front {
        Front::App(id) => Some(id.clone()),
        Front::Home => Some("home".into()),
        Front::Locked => Some("locked".into()),
        Front::Hidden | Front::Unclear(_) => None,
    }
}

/// Where to swipe in the zone of the app that is in front.
fn way_in(zones: &[Zone], way: Way, front: &Front) -> Result<Path, Why> {
    let here = zones
        .iter()
        .find(|zone| *front == Front::App(zone.app.clone()));
    let here = here.ok_or_else(|| {
        Why::new(
            Code::WrongApp,
            "the app in front has no zone with this name",
        )
    })?;
    if here.area.is_off_limits {
        return Err(Why::from(&Reason::OffLimits));
    }
    let (from, to) = here.area.swipe(way).ok_or_else(|| {
        Why::new(
            Code::Invalid,
            "this zone is too small for a swipe that stays away from the edges of the screen",
        )
    })?;
    Ok(Path::Points {
        from,
        to,
        seconds: SWIPE_SECONDS,
        hold: 0.0,
    })
}

/// Whether nothing in it is at a point, and the text of the screen says whether the
/// first step fits. Then nobody needs a picture.
fn is_by_name(moves: &[Move]) -> bool {
    let is_wait = |step: &&Move| matches!(step, Move::Wait { .. });
    let first = moves.iter().find(|step| !is_wait(step));
    let is_named = |step: &Move| {
        matches!(
            step,
            Move::TapNamed { .. } | Move::TapSpot { .. } | Move::TapInside { .. }
        )
    };
    first.is_some_and(is_named) && !moves.iter().any(needs_picture)
}

fn needs_picture(step: &Move) -> bool {
    matches!(
        step,
        Move::Tap { .. }
            | Move::Swipe { .. }
            | Move::Type {
                keyboard: Some(_),
                ..
            }
    )
}

/// Where the problem of a step goes.
enum Problems {
    /// It ends a run.
    First,
    /// A check goes on to the next step. Only the first one of each step counts.
    All(BTreeMap<usize, Why>),
}

impl Problems {
    fn of<T>(&mut self, step: usize, result: Result<T, Why>) -> Result<Option<T>, Why> {
        match (self, result) {
            (_, Ok(value)) => Ok(Some(value)),
            (Self::First, Err(why)) => Err(why),
            (Self::All(all), Err(why)) => {
                all.entry(step).or_insert(why);
                Ok(None)
            }
        }
    }
}

/// Steps that can go to the control module.
struct Prepared {
    decision: Option<Box<control::PictureDecision>>,
    /// With the bundle IDs of the apps.
    moves: Vec<Move>,
    batch: Batch,
    whys: Vec<Option<WhyNot>>,
    /// Nothing in it opens the app switcher.
    may_show: bool,
    /// The last picture still counts as it is.
    is_compared: bool,
}

/// For a check, in place of an app that was not found. It is never opened.
pub(crate) const NO_APP: &str = "ohand.no.such.app";
const NOT_COMPARED: &str =
    "your last picture was used already, and only the run compares it with the screen";
const VAULT_NOT_ASKED: &str =
    "the vault was not asked, so nobody knows yet whether it gives the password";

/// For a check, in place of a step that has a problem already. The steps after it are about
/// the same then.
fn stand_in(step: &Move) -> control::Step {
    match step {
        Move::Swipe { .. } => control::Step::Scroll {
            direction: Direction::Down,
            until: None,
            max_steps: 1,
        },
        Move::Wait { .. } => control::Step::Pause(Duration::ZERO),
        _ => control::Step::Tap {
            target: Target::Element(Selector::name("-")),
            press: control::Press::Once,
        },
    }
}

const RETURN_ALONE: &str = "Return can send a text, so it does not work as a step. Press it after the run, with \
                            `ohand key return`";

/// The second says why a tap by name chose nothing.
fn step_of(step: &Move) -> Result<(control::Step, Option<WhyNot>), Why> {
    let step = match step {
        Move::TapNamed { name, kind, press } => {
            let wanted = Wanted::Named(Named::only(name.clone(), *kind));
            return tap_of(wanted, *press);
        }
        Move::TapInside { wanted, press } => return tap_of(wanted.clone(), *press),
        Move::TapSpot { spot, press } => return tap_of(Wanted::Spot(spot.clone()), *press),
        Move::Tap { x, y, press } => control::Step::Tap {
            target: Target::Point(point(*x, *y)?),
            press: press_of(*press)?,
        },
        Move::Swipe { path } => fingers(path, None, None)?,
        Move::Type {
            text,
            keyboard,
            into,
        } => control::Step::Type {
            text: text.clone(),
            field: field(*keyboard),
            into: into.clone().map(elements::field_for_batch),
            clear: false,
            submit: false,
        },
        Move::Key { key: Key::Return } => return Err(Why::new(Code::Risky, RETURN_ALONE)),
        Move::Key { key } => control::Step::Key((*key).into()),
        Move::Open { app, link } => control::Step::Open(Launch {
            app: app.clone(),
            link: link.clone(),
            ..Launch::default()
        }),
        Move::Go { to } => control::Step::Go((*to).into()),
        Move::Wait { seconds } => control::Step::Pause(seconds_of(*seconds)?),
    };
    Ok((step, None))
}

/// The input for a swipe, a pinch or a rotation that is not in a zone.
fn fingers(
    path: &Path,
    expect: Option<Expect>,
    seen: Option<ShotId>,
) -> Result<control::Step, Why> {
    Ok(match path {
        Path::Way(way) => control::Step::Scroll {
            direction: direction(*way),
            until: None,
            max_steps: 1,
        },
        Path::In { .. } => {
            let why = "a swipe in a zone does not work in run yet";
            return Err(Why::new(Code::Invalid, why));
        }
        Path::Points {
            from,
            to,
            seconds,
            hold,
        } => control::Step::Swipe(Swipe {
            expect,
            seen,
            from: point(from.0, from.1)?,
            to: point(to.0, to.1)?,
            hold: seconds_of(*hold)?,
            time: seconds_of(*seconds)?,
        }),
        Path::Two {
            around,
            from,
            to,
            turn,
            seconds,
        } => control::Step::Gesture(Gesture {
            expect,
            seen,
            fingers: Moves::Two {
                around: point(around.0, around.1)?,
                from: *from,
                to: *to,
                turn: *turn,
            },
            hold: Duration::ZERO,
            time: seconds_of(*seconds)?,
        }),
    })
}

fn tap_of(wanted: Wanted, press: Press) -> Result<(control::Step, Option<WhyNot>), Why> {
    let (pick, why) = elements::picker_for_cli(wanted);
    let press = press_of(press)?;
    Ok((
        control::Step::TapRead {
            pick: pick.for_reader(READER),
            press,
        },
        Some(why),
    ))
}

/// A place that cannot be there, because the steps before it open another app.
fn misplaced(moves: &[Move], front: Option<&Expect>) -> Vec<usize> {
    let mut app = match front {
        Some(Expect::App(app)) => Some(app),
        _ => None,
    };
    let mut found = Vec::new();
    for (i, step) in moves.iter().enumerate() {
        let spot = match step {
            Move::Open { app: opened, .. } => {
                app = Some(opened).filter(|opened| *opened != NO_APP);
                continue;
            }
            Move::Go { .. } => {
                app = None;
                continue;
            }
            Move::TapSpot { spot, .. } => spot,
            Move::TapInside { wanted, .. } => match wanted.what() {
                Wanted::Spot(spot) => spot,
                _ => continue,
            },
            _ => continue,
        };
        if app.is_some_and(|app| *app != spot.app) {
            found.push(i);
        }
    }
    found
}

/// Naming the keyboard also says that the field is not a password. Without it, the text
/// of the screen has to say so.
fn field(keyboard: Option<Keyboard>) -> Field {
    match keyboard {
        Some(Keyboard::Korean) => Field::Vouched(Layout::Korean),
        Some(Keyboard::English) => Field::Vouched(Layout::English),
        None => Field::Focused,
    }
}

/// The usual words are about pictures and keyboards.
fn after_reading(report: &Report, has_new_screen: bool) -> Option<Why> {
    match &report.reason {
        // Without the new screen, it was another app.
        Some(Reason::ScreenMoved | Reason::Moved) if !has_new_screen => {
            Some(Why::new(Code::AppChanged, CHANGED_WHILE_READING))
        }
        Some(reason @ Reason::NoScreen(_)) => Some(Why::new(Code::NoData, reason.to_string())),
        _ => None,
    }
}

fn direction(way: Way) -> Direction {
    match way {
        Way::Up => Direction::Down,
        Way::Down => Direction::Up,
    }
}

fn seconds_of(seconds: f64) -> Result<Duration, Why> {
    Duration::try_from_secs_f64(seconds)
        .map_err(|_| Why::new(Code::Invalid, "give the seconds as a number from 0"))
}

fn point(x: f64, y: f64) -> Result<Point, Why> {
    Point::new(x, y).map_err(|e| Why::new(Code::Invalid, e.to_string()))
}

fn press_of(press: Press) -> Result<control::Press, Why> {
    Ok(match press {
        Press::Once => control::Press::Once,
        Press::Twice => control::Press::Twice,
        Press::Seconds(s) => {
            control::Press::Long(Duration::try_from_secs_f64(s).map_err(|_| {
                Why::new(
                    Code::Invalid,
                    "give the seconds to hold as a number above 0",
                )
            })?)
        }
    })
}

/// What the one element with this name says, unless that is withheld.
fn glance_at(front: &Front, tree: &Tree, named: &Named) -> Result<Answer, Why> {
    let says = elements::says(tree, named).map_err(|why| Why::from(&why))?;
    let says = says.ok_or_else(|| Why::new(Code::Withheld, "its value is not shown"))?;
    let mut answer = Answer::new(Ending::Ok, None);
    answer.app = name_of(front);
    answer.glance = Some(Glance {
        app: answer.app.clone(),
        kind: says.kind,
        value: says.value,
        on: says.on,
        enabled: says.enabled,
    });
    Ok(answer)
}

/// Adds what the screen says after an input.
fn tell_after(answer: &mut Answer, after: Result<(Front, Tree), Why>) {
    match after {
        Ok((front, tree)) => {
            answer.app = name_of(&front);
            answer.screen = Some(elements::text(&tree));
            tree.told.set();
        }
        Err(why) => {
            let first = answer.reason.take();
            let before = first
                .as_ref()
                .map_or(String::new(), |w| format!("{}. ", w.message));
            let message = format!("{before}The screen was not read: {}", why.message);
            answer.reason = Some(match first {
                Some(first) => Why { message, ..first },
                None => Why { message, ..why },
            });
        }
    }
}

/// Takes out what could show more of a protected app than is told.
fn hide(report: &mut Report) {
    (report.tree, report.screen, report.capture) = (None, None, None);
}

/// A protected app that agents may open.
fn is_guided(policy: &Policy, front: &Front) -> bool {
    matches!(front, Front::App(id) if policy.protects(id) && policy.may_open(id))
}

const GUIDED: &str = "the owner protects the app in front, and lets you only show them the way in it. `ohand screen` \
                      reads the rows that ohand knows, `ohand tap --name` opens some of them, and `ohand swipe up \
                      --screen` shows more, within 30 seconds after you opened or last read it. All of this ends 5 \
                      minutes after you opened it. You can also go home or open another app";
const ONLY_ROWS: &str = "only a row that opens another screen, or the way back, can be tapped here, when all of it is \
                         on the screen, and nothing while the owner types. Ask the owner to do the rest";

const FOCUS_IS_OFF: &str =
    "this is not finished yet. The owner can turn it on with `ohand labs on focus`";
const NOT_SHOWN: &str =
    "here only a row that is all on the screen can be shown, and nothing while the owner types";
const NO_SWIPE: &str = "in this app, a swipe only begins on a row that is all on the screen, that ohand knows and that is no \
                        switch, and never where there is a slider or while the owner types. That is not so here. Ask \
                        the owner to scroll";

fn text_of(tree: &Tree, part: &Part) -> Result<String, Why> {
    elements::part(tree, part, false).map_err(|none| match none {
        NoSection::Unknown => Why::new(
            Code::Invalid,
            "no section has this name now; see them with `ohand screen --outline`",
        ),
        NoSection::Incomplete => Why::new(
            Code::NoData,
            "a part of the screen did not arrive, and what did has no section with this name; \
             repeat the command",
        ),
    })
}

/// Asks about a link again right before its step. The owner may have taken it back since the
/// batch began.
#[derive(Debug)]
struct Links {
    apart: Apart,
    rules: Rules,
}

impl Gate for Links {
    fn before<'a>(
        &'a self,
        next: Next<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            if let control::Step::Open(launch) = next.action {
                self.last(launch)?;
            }
            self.apart.before(next).await
        })
    }

    fn last(&self, launch: &Launch) -> Result<(), String> {
        let Some(link) = &launch.link else {
            return Ok(());
        };
        let checked = self.rules.check_link(&launch.app, link);
        checked.map(|_| ()).map_err(|why| why.message)
    }

    fn after(&self, step: usize, report: &Report) {
        self.apart.after(step, report);
    }
}

/// The rules, unless the owner made them stricter since the request began.
fn still_permitted(rules: &Rules, before: Option<&Policy>, uses: &Uses) -> Result<Policy, Why> {
    let now = rules.permit()?;
    match before {
        Some(before) if now.protects_more_than(before) => Err(Why::new(
            Code::Protected,
            match uses.any_closed(before, &now) {
                true => "the owner protected an app that this uses. Look again before you go on",
                false => "the owner protected another app meanwhile. Look again before you go on",
            },
        )),
        _ => Ok(now),
    }
}

/// The bundle IDs of the apps that one request uses.
#[derive(Clone, Default)]
struct Uses(Arc<Mutex<BTreeSet<String>>>);

impl Uses {
    fn apps(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, bundle_id: &str) {
        self.apps().insert(bundle_id.into());
    }

    /// Whether the owner made the rules for one of them stricter.
    fn any_closed(&self, before: &Policy, now: &Policy) -> bool {
        let is_closed = |id: &String| {
            now.protects(id) && !before.protects(id) || !now.may_open(id) && before.may_open(id)
        };
        self.apps().iter().any(is_closed)
    }
}
