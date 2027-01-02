//! Runs the steps of a [`Batch`] with the same rules as single requests.

use std::{ops::Range, sync::PoisonError};

use super::*;
use crate::control::{
    Batch, BatchReport, Break, Broken, CheckReport, Condition, FrontRevision, Next, Picker, Step,
    Stopped, Unpicked, Unsure, batch_begun, event::Evidence, tree::Tapped,
};

// Animation starts at the actual reply. The deadline also accounts for
// any time already spent waiting for the launch origin.
#[derive(Clone, Copy)]
pub(super) struct LaunchTiming {
    pub(super) replied: Instant,
    pub(super) settle_by: Instant,
}

/// The listener may not even have a channel when the first finger goes down.
#[derive(Clone)]
pub(super) struct TapEvents {
    source: Option<u64>,
    app_changes: u64,
    foreground_events: u64,
    // After confirmation only a delayed departure of the origin can join
    // the launch. Once the row is selected, update permits neither.
    origin: Option<Front>,
    confirmed: bool,
    // Only a transition from a reconciled origin can start an AX scan
    // while the new process list is still pending.
    watched_origin: bool,
    // The direct answer to a launch is still out while a reading has begun.
    // Until then a lagging list can name Home, just as before the reading.
    pub(super) asking: bool,
    // Only the launch preflight may account for a lagging direct Home
    // list, and only through the sample it explicitly replaces.
    retry_home_through: u64,
    pub(super) timing: Option<LaunchTiming>,
    arrived: bool,
    // A normal run selects the next target anew. A row keeps its points.
    layout: Option<u64>,
}

impl TapEvents {
    pub(super) fn new(revision: Option<&FrontRevision>, fixed: bool) -> Self {
        Self {
            source: revision.map(|r| r.source),
            app_changes: revision.map_or(0, |r| r.app_changes),
            foreground_events: revision.map_or(0, |r| r.foreground_events),
            origin: None,
            confirmed: false,
            timing: None,
            watched_origin: false,
            asking: false,
            retry_home_through: 0,
            arrived: false,
            layout: fixed.then(|| revision.map_or(0, |r| r.changes - r.app_changes)),
        }
    }

    pub(super) fn before_launch(revision: Option<&FrontRevision>, origin: Option<Front>) -> Self {
        let mut events = Self::new(revision, true);
        events.origin = origin.filter(|front| {
            revision
                .and_then(|r| r.last.as_deref())
                .is_none_or(|last| last == front)
        });
        events.watched_origin = events.origin.is_some()
            && revision.is_some_and(|r| {
                r.screen.is_some()
                    && !r.unclear
                    && !r.provisional
                    && r.last.as_deref() == events.origin.as_ref()
            });
        events
    }

    pub(super) fn at(mut self, replied: Instant, settle_by: Instant) -> Self {
        self.timing = Some(LaunchTiming { replied, settle_by });
        self
    }

    pub(super) fn watched_origin(&self) -> bool {
        self.watched_origin
    }

    // A direct launch confirmation can precede the listener's first
    // publication. The original Home is evidence for waiting only.
    pub(super) fn waiting_at_home(&self, rev: &FrontRevision, expect: &Expect) -> bool {
        !self.confirmed
            && self.watched_origin
            && self.origin == Some(Front::Home)
            && self.source == Some(rev.source)
            && !rev.unclear
            && !rev.provisional
            && rev.listener_at_home()
            && self.covers_launch(rev, expect)
    }

    pub(super) fn retry_home(&mut self, rev: &FrontRevision, expect: &Expect) -> bool {
        // A direct list can lag an arrival from either Home or a watched
        // app. No actual Home notification after arrival is covered here.
        if self.confirmed {
            return false;
        }
        // The first notification can overtake the service reply on its
        // way to the worker. Only a direct Home or an unconfirmed first
        // list can be retried. covers_launch still checks every event,
        // including Home notifications and returns after reconciliation.
        let pending = rev.transitions.iter().rev().find_map(|(at, state)| {
            (*at >= self.foreground_events
                && matches!(
                    state,
                    crate::control::AppState::PendingHome { .. }
                        | crate::control::AppState::ListedHome
                        | crate::control::AppState::CachedHome
                ))
            .then_some(*at)
        });
        if let Some(at) = pending {
            self.retry_home_through = at + 1;
        }
        self.waiting_at_home(rev, expect)
            || (pending.is_some() || rev.screen.is_none() && self.origin == Some(Front::Home))
                && (self.saw_arrival(rev, expect) || self.asking && self.named(rev, expect))
    }

    /// Positive evidence only. A cached publication, a partial list or
    /// an old occurrence of the same app cannot establish this transition.
    pub(super) fn saw_arrival(&self, rev: &FrontRevision, expect: &Expect) -> bool {
        self.watched_origin
            && self.source == Some(rev.source)
            && !rev.unclear
            && !rev.provisional
            && rev.last.as_deref().is_some_and(|f| is_expected(f, expect))
            && rev.arrival() == rev.last.as_deref()
            && (self.arrived || self.foreground_events != rev.foreground_events)
            && self.covers_launch(rev, expect)
    }

    /// The iPhone named the app after the launch, on a listener that had not
    /// settled before. Only enough to begin a reading that is checked at its
    /// end and again before the first finger down.
    pub(super) fn named(&self, rev: &FrontRevision, expect: &Expect) -> bool {
        self.origin.is_some()
            && self.source == Some(rev.source)
            && !rev.unclear
            && rev.last.as_deref().is_some_and(|f| is_expected(f, expect))
            && rev.arrival() == rev.last.as_deref()
            && self.covers_launch(rev, expect)
    }

    /// What the questions during a reading found out about the same launch.
    pub(super) fn heard_while_reading(&mut self, scan: &Self) {
        self.asking = scan.asking;
        self.retry_home_through = self.retry_home_through.max(scan.retry_home_through);
    }

    /// The app was named by a question from after everything in this log. That
    /// settles each list before it that still had Home. A notification that
    /// Home came back stays a veto.
    pub(super) fn answered(&mut self, rev: Option<&FrontRevision>) {
        self.asking = false;
        if let Some(rev) = rev {
            self.retry_home_through = rev.foreground_events;
        }
    }

    /// A list can still have Home although it was already right once. Nothing
    /// in this log says that the launched app was left again.
    pub(super) fn may_lag(&self, rev: &FrontRevision, expect: &Expect) -> bool {
        self.asking && self.source == Some(rev.source) && self.covers_launch(rev, expect)
    }

    fn excuses(&self, at: u64) -> bool {
        self.asking || at < self.retry_home_through
    }

    /// The launch itself can start the listener. Bind it before the gate for
    /// the first tap, keeping the counters from before the launch.
    pub(super) fn launched(mut self, revision: Option<&FrontRevision>) -> Self {
        self.source = self.source.or_else(|| revision.map(|r| r.source));
        self
    }

    /// A listener that appears mid-contact can join only with a clean log.
    /// Pin its identity as soon as it appears, even before reconciliation.
    pub(super) fn update(&mut self, revision: Option<&FrontRevision>) -> Result<(), Reason> {
        self.update_point(revision).map_err(|_| Reason::Interrupted)
    }

    pub(super) fn update_point(
        &mut self,
        revision: Option<&FrontRevision>,
    ) -> Result<(), StopKind> {
        let now = Self::new(revision, self.layout.is_some());
        if self.source.is_some() && self.source != now.source {
            return Err(StopKind::PointSource);
        }
        if self.app_changes != now.app_changes {
            return Err(StopKind::PointApp);
        }
        if self.layout != now.layout {
            return Err(StopKind::PointLayout);
        }
        *self = now;
        Ok(())
    }

    /// The last point has been spent. The result can bring its own
    /// layout, but cannot cross an app change or a listener interruption.
    pub(super) fn before_result(&mut self, revision: Option<&FrontRevision>) -> Result<(), Reason> {
        self.layout = Self::new(revision, true).layout;
        self.update(revision)
    }

    // A non-foreground state of the app being started is not an arrival.
    // A real Home arrival or leaving a reconciled app is a veto even
    // if a later notification or direct answer names the target again.
    fn covers_launch(&self, rev: &FrontRevision, expect: &Expect) -> bool {
        use crate::control::AppState;
        if self.foreground_events == rev.foreground_events {
            return true;
        }
        let runs = &rev.transitions;
        let Some(start) = runs
            .iter()
            .rposition(|(at, _)| *at <= self.foreground_events)
        else {
            // A touch, gap, unknown process or discarded prefix.
            return false;
        };
        let mut arrived = self.confirmed;
        let mut cached_home = false;
        let mut events = runs.range(start..).peekable();
        while let Some((at, state)) = events.next() {
            match state {
                AppState::Foreground(front) | AppState::DirectFromHome(front)
                    if is_expected(front, expect) =>
                {
                    arrived = true;
                    cached_home = false;
                }
                // Only a Home launch can retry a direct list contradicting
                // an already settled listener. A real return still vetoes it.
                AppState::ListedHome
                    if arrived && self.excuses(*at) && self.origin == Some(Front::Home) => {}
                AppState::PendingHome { settled }
                    if arrived
                        && self.excuses(*at)
                        && (!settled || self.origin == Some(Front::Home)) => {}
                // The listener applies a background notification to its
                // cached list before publishing Home. Consume just this pair
                // after a direct Home answer, then require a new arrival.
                AppState::Background(front)
                    if arrived
                        && !self.confirmed
                        && (self.watched_origin || self.asking)
                        && self.origin == Some(Front::Home)
                        && matches!(expect, Expect::App(id) if id == crate::elements::CALCULATOR)
                        && is_expected(front, expect)
                        && matches!(events.peek(), Some((next, AppState::CachedHome))
                            if self.excuses(*next)) =>
                {
                    events.next();
                    cached_home = true;
                }
                AppState::Foreground(front) if !arrived && self.origin.as_ref() == Some(front) => {}
                AppState::Background(front)
                    if !is_expected(front, expect) && self.origin.as_ref() == Some(front) => {}
                AppState::Background(front)
                    if (!arrived || cached_home)
                        && self.origin.is_some()
                        && is_expected(front, expect) => {}
                _ => return false,
            }
        }
        true
    }

    /// What this launch cannot account for, and whether any of it clearly
    /// speaks against a tap. `None` when the events do not explain it.
    pub(super) fn broken_by(&self, rev: &FrontRevision, expect: &Expect) -> Option<(Broken, bool)> {
        use crate::control::{AppState, Past};
        let mut found = vec![];
        let is_cut = rev.past.len() == crate::control::PAST
            && (rev.past.front()).is_some_and(|(at, ..)| *at > self.foreground_events);
        if self.source.is_some_and(|source| source != rev.source) || is_cut {
            found.push(Broken::from(Break::Lost));
        }
        let mut arrived = self.confirmed || self.arrived;
        for (at, past, came) in rev
            .past
            .iter()
            .filter(|(at, ..)| *at >= self.foreground_events)
        {
            let broken = |why| Broken {
                why,
                how: came.how,
                at: Some(came.at),
                settled: Some(came.settled),
            };
            let state = match past {
                Past::State(state) => state,
                Past::Broken(why) => {
                    found.push(broken(*why));
                    continue;
                }
            };
            let was_there = |front: &Front| !arrived && self.origin.as_ref() == Some(front);
            match state {
                AppState::Foreground(front) | AppState::DirectFromHome(front)
                    if is_expected(front, expect) =>
                {
                    arrived = true;
                }
                AppState::Foreground(front) | AppState::DirectFromHome(front)
                    if was_there(front) => {}
                AppState::Foreground(front) | AppState::DirectFromHome(front) => {
                    found.push(broken(Break::by(front)));
                }
                AppState::Background(front) if is_expected(front, expect) => {
                    if arrived {
                        found.push(broken(Break::Left));
                    }
                }
                AppState::Background(front) if self.origin.as_ref() == Some(front) => {}
                AppState::Background(front) => found.push(broken(Break::by(front))),
                AppState::PendingHome { settled: true } | AppState::CachedHome => {
                    found.push(broken(Break::Home));
                }
                AppState::PendingHome { settled: false } | AppState::ListedHome => {
                    if !self.excuses(*at) {
                        found.push(broken(Break::ListedHome));
                    }
                }
            }
        }
        if rev.unclear && found.is_empty() {
            found.push(Break::Unclear.into());
        }
        let first = *found.first()?;
        Some((first, found.into_iter().any(|broken| broken.why.is_clear())))
    }

    /// The same launch, read once more after nobody knew what had happened
    /// meanwhile. From here on, only Calculator may come again.
    pub(super) fn renewed(&self, rev: Option<&FrontRevision>) -> Self {
        Self {
            timing: self.timing,
            confirmed: true,
            ..Self::new(rev, true)
        }
    }

    /// Only before selecting the first row after an explicit launch. A matching
    /// arrival can finish late, but cannot erase another event in the same log.
    /// Return whether a separate layout invalidation requires a fresh reading.
    pub(super) fn opening(
        &mut self,
        revision: Option<&FrontRevision>,
        expect: &Expect,
    ) -> Result<bool, Reason> {
        self.poll_opening(revision, expect)?
            .ok_or(Reason::Interrupted)
    }

    /// Before the first scan, the last publication may still be the app we
    /// just left. Keep the original history and pin the channel while waiting.
    pub(super) fn poll_opening(
        &mut self,
        revision: Option<&FrontRevision>,
        expect: &Expect,
    ) -> Result<Option<bool>, Reason> {
        let now = Self::new(revision, true);
        if self.source.is_some() && self.source != now.source {
            return Err(Reason::Interrupted);
        }
        if let Some(rev) = revision {
            if rev.unclear || !self.covers_launch(rev, expect) {
                return Err(Reason::Interrupted);
            }
            if let Some(last) = rev.last.as_deref()
                && *last != Front::Home
                && !is_expected(last, expect)
            {
                if self.confirmed || self.origin.as_ref() != Some(last) {
                    return Err(Reason::Interrupted);
                }
                self.source = Some(rev.source);
                return Ok(None);
            }
        }
        let moved = self.layout != now.layout;
        let arrived = revision.is_some_and(|r| self.saw_arrival(r, expect));
        if self.asking {
            (self.source, self.layout) = (now.source, now.layout);
            self.arrived |= arrived;
            return Ok(Some(moved));
        }
        *self = Self {
            watched_origin: self.watched_origin,
            arrived,
            origin: self.origin.take(),
            confirmed: true,
            ..now
        };
        Ok(Some(moved))
    }
}

impl<C: Connect> Worker<C> {
    pub(super) fn track_tap_events(
        &mut self,
        revision: Option<&FrontRevision>,
    ) -> Result<(), Reason> {
        if let Some(old) = &mut self.pending_tap {
            return old.update(revision);
        }
        self.pending_tap = Some(TapEvents::new(revision, false));
        Ok(())
    }
}

/// What a [`Picker`] found right before a text.
enum Chosen {
    Nothing,
    Never,
    Field(Tapped),
    /// Something that the text cannot go into.
    NoText(Reason),
}

/// Whether the screen has what a [`Picker`] looks for.
enum Seen {
    There(Front),
    /// Surely not.
    Missing,
    /// Another reading may tell.
    Unclear(Reason),
}

/// What is known about the steps before one, whichever of them were done.
#[derive(Clone, Copy, Default)]
struct Path {
    sent: bool,
    in_switcher: bool,
    has_moved: bool,
    last: LastInput,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum LastInput {
    #[default]
    None,
    /// The step before it in the same row.
    Tap,
    /// A text in a field that was read, or a key that stays in this field.
    Text,
    Other,
}

impl Path {
    fn after(self, step: &Step) -> Self {
        let leaves = matches!(step, Step::Open(_) | Step::Go(_));
        Self {
            sent: self.sent || step.is_input(),
            in_switcher: matches!(step, Step::Go(Go::Recents)),
            has_moved: match is_for_focused(step) {
                true => self.last == LastInput::Tap,
                false => self.has_moved && !leaves,
            },
            last: match step {
                Step::Tap { .. } | Step::TapRead { .. } => LastInput::Tap,
                step if is_for_focused(step) => LastInput::Text,
                Step::Key(key) if *key != Key::Tab => self.last,
                step if step.is_input() => LastInput::Other,
                _ => self.last,
            },
        }
    }

    /// At the start or end of a row of steps that may be left out.
    fn apart(self) -> Self {
        let last = match self.last {
            LastInput::None => LastInput::None,
            _ => LastInput::Other,
        };
        Self { last, ..self }
    }

    fn or(self, other: Self) -> Self {
        let last = match (self.last, other.last) {
            (LastInput::None, LastInput::None) => LastInput::None,
            _ => LastInput::Other,
        };
        Self {
            sent: self.sent || other.sent,
            in_switcher: self.in_switcher || other.in_switcher,
            has_moved: self.has_moved || other.has_moved,
            last,
        }
    }
}

/// The two rows of steps of a [`Step::If`], or the one of a [`Step::Until`] with an empty
/// one after it.
struct Rows {
    /// Where the second one starts.
    other: usize,
    end: usize,
    before: Path,
    after_first: Path,
}

/// The [`Step::Until`] that is not over yet.
struct Turns {
    /// Where it is, and where its steps end.
    at: usize,
    end: usize,
    since: Instant,
    rounds: u32,
    /// How its steps ended in the last round.
    last: Vec<Report>,
}

/// What earlier steps leave for later ones.
pub(super) struct Run {
    pub(super) reading: Option<Box<display::Pending>>,
    pub expect: Option<Expect>,
    /// The number of the step, from 0.
    pub at: usize,
    pub last: bool,
    /// The last step shows the screen to the caller.
    pub show: bool,
    /// Something was sent, so the screen may still be changing.
    pub sent: bool,
    /// The next input is a text for the field that this step is on. Not when the text
    /// names its field, because then this may also be a button that opens it.
    pub before_text: bool,
    /// A pause before typing must not discard the tap's listener generation.
    tapped: Option<(Tapped, Option<snapshot::View>)>,
    /// The field of the last text, once a key went there.
    typed: Option<checking::Written>,
    /// What the last [`Step::If`] or [`Step::Until`] saw.
    holds: Option<bool>,
    turns: Option<Turns>,
    /// Set when all steps are taps on points of one reading.
    pub ground: Option<Ground>,
    /// Indexed from `at`, so the gate still sees the original named tap.
    pub points: Vec<Point>,
    /// Never resume a chain of monitored taps after loss of continuity.
    consecutive: Option<snapshot::View>,
    gate: Option<Arc<dyn Gate>>,
}

/// The reading that the points of a row of taps come from.
#[derive(Clone, Copy)]
pub(super) struct Ground {
    /// AX root of the reading used to choose the points.
    pub app_mark: u64,
    /// When it began.
    pub read: Instant,
    /// When the right app was surely in front.
    pub known: Instant,
}

impl Run {
    fn new(expect: Option<Expect>, batch: &Batch) -> Self {
        Self {
            expect,
            at: 0,
            last: false,
            show: batch.show,
            sent: false,
            before_text: false,
            tapped: None,
            typed: None,
            holds: None,
            turns: None,
            reading: None,
            ground: None,
            points: Vec::new(),
            consecutive: None,
            gate: batch.gate.clone(),
        }
    }

    pub fn on(ground: Ground, expect: Expect) -> Self {
        Self {
            expect: Some(expect),
            at: 0,
            last: true,
            show: false,
            sent: false,
            before_text: false,
            tapped: None,
            typed: None,
            holds: None,
            turns: None,
            reading: None,
            ground: Some(ground),
            points: Vec::new(),
            consecutive: None,
            gate: None,
        }
    }

    pub fn expect(&self) -> Result<Expect, Reason> {
        self.expect.clone().ok_or(Reason::NoExpectedApp)
    }

    fn after(&self) -> After {
        if self.last && self.show {
            After::Settled
        } else {
            After::Front
        }
    }
}

/// Whether the step itself says which app the gate has to know about.
fn names_app(step: &Step) -> bool {
    matches!(
        step,
        Step::Open(_)
            | Step::Wait(Condition::Front(_), _)
            | Step::Check(Condition::Front(_))
            | Step::Go(Go::Home)
    )
}

impl<C: Connect> Worker<C> {
    fn run_of(&self, batch: &Batch) -> Run {
        let last = || self.last_app.clone().map(Expect::App);
        Run::new(batch.expect.clone().or_else(last), batch)
    }

    /// The checks of [`Self::batch`], up to where the first step would send something.
    pub(super) async fn check_batch(
        &mut self,
        mut batch: Batch,
        looks: bool,
    ) -> Result<CheckReport, Reason> {
        // The caller may still name a mark of what it saw last.
        let latest = self.reader.state.latest.clone();
        let time = batch.time.unwrap_or(self.limits.batch);
        self.deadline = Instant::now() + time;
        self.name(batch.seen);
        self.keep_out = std::mem::take(&mut batch.keep_out);
        self.halt = batch.halt.clone();
        let mut report = CheckReport {
            problems: self.check_steps(&batch.steps, time),
            unsure: Vec::new(),
        };
        let mut run = self.run_of(&batch);
        for (i, step) in batch.steps.iter().enumerate() {
            let has_problem = report.problems.iter().any(|(at, _)| *at == i);
            if let Some(gate) = batch
                .gate
                .clone()
                .filter(|_| names_app(step) && !has_problem)
                && let Err(reason) = self.pass(&*gate, i, &mut step.clone(), &run).await
            {
                report.problems.push((i, reason));
            }
        }
        // A run ends there and does not look at the screen.
        let first = match looks && report.problems.is_empty() {
            true => self.check_screen(&batch, &mut run, &mut report).await,
            false => (0, Unsure::NotLooked),
        };
        self.reader.state.latest = latest;
        self.start_input();
        if let Some(reason) = self.unwanted() {
            return Err(reason);
        }
        if self.halt.is_set() {
            return Err(Reason::Halted);
        }
        let (from, why) = first;
        let rest = batch.steps.iter().enumerate().skip(from);
        let rest = rest.filter(|(_, step)| !matches!(step, Step::Pause(_)));
        for (i, _) in rest {
            if report.problems.iter().all(|(at, _)| *at != i) {
                report.unsure.push((i, why));
            }
        }
        report.problems.sort_by_key(|(at, _)| *at);
        Ok(report)
    }

    /// Steps until one would send something or stops the batch. Gives the first step that
    /// nobody can check now, and why.
    async fn check_screen(
        &mut self,
        batch: &Batch,
        run: &mut Run,
        report: &mut CheckReport,
    ) -> (usize, Unsure) {
        for (i, step) in batch.steps.iter().enumerate() {
            let sends = step.is_input();
            if self.has_keyboard && !matches!(step, Step::Open(_) | Step::Go(_)) {
                return (i, Unsure::Keyboard);
            }
            let (mut step, waits) = match step.clone() {
                Step::If { .. } | Step::Until { .. } => return (i, Unsure::Condition),
                Step::Wait(condition, _) => (Step::Wait(condition, Duration::ZERO), true),
                Step::Pause(_) => (Step::Pause(Duration::ZERO), false),
                step => (step, false),
            };
            run.last = i + 1 == batch.steps.len();
            run.before_text = needs_field(&batch.steps[i + 1..]);
            run.at = i;
            self.start_input();
            let is_picture = matches!(step, Step::Capture);
            if is_picture {
                // Taking one gets the iPhone ready for a touch.
                step = Step::Pause(Duration::ZERO);
            }
            // What a run still finds out about the step after this point.
            let rest = match &step {
                Step::Open(_) | Step::Go(Go::Back) => Some(Unsure::Opens),
                Step::Type { .. } => Some(Unsure::Field),
                Step::Scroll { until: Some(_), .. } => Some(Unsure::Search),
                _ => None,
            };
            self.reached = Some(false);
            let result = Box::pin(async {
                if let Some(gate) = &batch.gate {
                    self.pass(gate.as_ref(), i, &mut step, run).await?;
                }
                self.step(step, run).await
            })
            .await;
            let result = self.explain(result).await;
            // Another reason after that point is one that a run would have too.
            if self.reached == Some(true) && matches!(result, Err(Reason::Halted)) {
                if let Some(rest) = rest {
                    report.unsure.push((i, rest));
                }
                return (i + 1, Unsure::Later);
            }
            let problem = match result {
                Ok(done) if goes_on(&done) => {
                    if is_picture {
                        report.unsure.push((i, Unsure::Picture));
                    }
                    continue;
                }
                // One without a reason says that the text is another one, for example.
                Ok(done) => done.reason.unwrap_or(Reason::NotConfirmed),
                Err(reason) => reason,
            };
            if waits && may_come(&problem) {
                return (i, Unsure::Waits);
            }
            report.problems.push((i, problem));
            return match sends {
                true => (i + 1, Unsure::Later),
                false => (i + 1, Unsure::NotLooked),
            };
        }
        (batch.steps.len(), Unsure::Later)
    }

    pub(super) async fn batch(
        &mut self,
        mut batch: Batch,
        sequence: bool,
        tx: oneshot::Sender<BatchReport>,
    ) {
        let time = batch.time.unwrap_or(self.limits.batch);
        let began = Instant::now();
        self.deadline = began + time;
        self.name(batch.seen);
        self.keep_out = std::mem::take(&mut batch.keep_out);
        self.halt = batch.halt.clone();
        let mut run = self.run_of(&batch);
        let input = self.tracks.batch.as_ref().map(|track| track.input);
        let mut report = batch_begun(input);
        let mut display = None;
        let first = usize::from(matches!(batch.steps.first(), Some(Step::Open(_))));
        let mut problems = self.check_steps(&batch.steps, time);
        if sequence
            && (first == batch.steps.len()
                || !batch.steps[first..].iter().all(|s| {
                    matches!(
                        s,
                        Step::TapRead {
                            press: Press::Once,
                            ..
                        }
                    )
                }))
        {
            problems.push((0, Reason::Invalid("give button names on one screen".into())));
        }
        let mut problems = problems.into_iter();
        if let Some((step, reason)) = problems.next() {
            report.stopped = Some(Stopped {
                step,
                report: Report::new(Outcome::NotSent, Some(reason)),
                more_sent: 0,
            });
            let _ = tx.send(report);
            return;
        }
        self.submission_batch = batch
            .steps
            .iter()
            .any(|step| matches!(step, Step::Type { submit: true, .. }));
        let count = batch.steps.len();
        let mut i = 0;
        let mut left_out: Range<usize> = 0..0;
        while report.stopped.is_none() {
            if let Some(turns) = run.turns.as_mut().filter(|turns| turns.end == i) {
                // Look again. Each step only has one track.
                turns.rounds += 1;
                if let Some(gate) = &batch.gate {
                    gate.round_completed(turns.at, turns.rounds);
                }
                turns.last = report.done.split_off(turns.at + 1);
                report.done.pop();
                let tracks = self.tracks.steps.iter_mut();
                let again = tracks.take(turns.end).skip(turns.at);
                again.for_each(|track| *track = None);
                self.tracks.last_sent_tap = None;
                if let Some(watch) = &mut self.batch_watch {
                    watch.last_clear = None;
                }
                i = turns.at;
            }
            if i >= count {
                break;
            }
            if left_out.contains(&i) {
                let step = Report::new(Outcome::NotSent, Some(Reason::LeftOut));
                if let Some(gate) = &batch.gate {
                    gate.after(i, &step);
                }
                report.done.push(step);
                i += 1;
                continue;
            }
            // What comes after steps that are left out does not follow on this one.
            let row_ends = [Some(left_out.start), run.turns.as_ref().map(|t| t.end)];
            let row_ends = row_ends.into_iter().flatten().filter(|at| *at > i);
            let end = row_ends.min().unwrap_or(count);
            if sequence && i == first {
                self.start_input();
                self.tracks.current = i;
                self.track = self.tracks.steps[i].clone();
                self.prepared_view = run.consecutive.take();
                run.last = true;
                run.at = i;
                let ready = async {
                    if let Some(gate) = &batch.gate {
                        self.pass(gate.as_ref(), i, &mut batch.steps[i], &run)
                            .await?;
                    }
                    let expect = run.expect()?;
                    Box::pin(self.ready_sequence(&batch.steps[i..], expect, first == 1)).await
                }
                .await;
                match ready {
                    Ok((ground, points, candidate)) => {
                        display = candidate;
                        run.ground = Some(ground);
                        run.points = points;
                        Box::pin(self.quick(&mut batch, (i, count), &mut run, &mut report)).await;
                        self.launch_ends();
                    }
                    Err(reason) => {
                        self.launch_ends();
                        self.skip(CalculatorSkip::Taps(TapsStop::Prepare));
                        let refused = self.explain(Err(reason)).await;
                        let step = self.conclude(refused);
                        if let Some(gate) = &batch.gate {
                            gate.after(i, &step);
                        }
                        report.stopped = Some(Stopped {
                            step: i,
                            more_sent: 0,
                            report: step,
                        });
                    }
                }
                break;
            }
            let quick = self.quick_steps(&batch.steps[i..end]);
            if !matches!(
                batch.steps[i],
                Step::TapRead {
                    press: Press::Once,
                    ..
                }
            ) {
                run.consecutive = None;
                self.pending_tap = None;
                self.button = None;
                self.reader.state.ax = None;
            }
            if quick > 1 {
                run.last = i + quick == count && run.turns.is_none();
                // Boxed, because the futures of all steps together are large.
                Box::pin(self.quick(&mut batch, (i, i + quick), &mut run, &mut report)).await;
                i = report.done.len();
                continue;
            }
            run.last = i + 1 == count && run.turns.is_none();
            run.before_text = needs_field(&batch.steps[i + 1..end]);
            run.at = i;
            let mut step = batch.steps[i].clone();
            self.start_input();
            self.tracks.current = i;
            self.track = self.tracks.steps.get(i).cloned().flatten();
            let result = Box::pin(async {
                if let Some(gate) = &batch.gate {
                    self.pass(gate.as_ref(), i, &mut step, &run).await?;
                }
                self.step(step, &mut run).await
            })
            .await;
            let mut result = self.explain(result).await;
            if let Ok(sent) = &mut result
                && sent.reason == Some(Reason::OtherApp)
                && let (Some(front), Some(next)) = (&sent.front, batch.steps[..end].get(i + 1))
                && self.may_follow_switch(front, next)
            {
                sent.reason = None;
            }
            // A refusal at the gate never enters the typing code.
            if matches!(batch.steps[i], Step::Type { submit: true, .. })
                && matches!(result, Err(Reason::Refused(_)))
            {
                result = Err(Reason::Refused("permission ended".into()));
            }
            let step = self.conclude(result);
            if let Some(gate) = &batch.gate {
                gate.after(i, &step);
            }
            run.sent |= self.touched;
            let mut again = Vec::new();
            match (&batch.steps[i], run.holds.take()) {
                (Step::If { then, other, .. }, Some(holds)) => {
                    let middle = i + 1 + then;
                    left_out = match holds {
                        true => middle..middle + other,
                        false => i + 1..middle,
                    };
                }
                (Step::Until { body, .. }, Some(true)) => {
                    let turns = run.turns.take().filter(|turns| turns.rounds > 0);
                    match turns {
                        Some(turns) => {
                            report.rounds.push((i, turns.rounds));
                            again = turns.last;
                        }
                        None => left_out = i + 1..i + 1 + body,
                    }
                }
                _ => {}
            }
            if goes_on(&step) {
                report.done.push(step);
            } else {
                report.stopped = Some(Stopped {
                    step: i,
                    report: step,
                    more_sent: 0,
                });
            }
            i += 1;
            for mut step in again {
                self.protect_record(&mut step);
                if let Some(gate) = &batch.gate {
                    gate.after(i, &step);
                }
                report.done.push(step);
                i += 1;
            }
        }
        if let Some(turns) = run.turns.take().filter(|turns| turns.rounds > 0) {
            report.rounds.push((turns.at, turns.rounds));
        }
        if let Some(stop) = &report.stopped
            && stop.report.outcome == Outcome::Unknown
            && matches!(
                batch.steps.get(stop.step),
                Some(Step::Tap { .. } | Step::TapRead { .. })
            )
        {
            // A later completed quick tap also proves that the first open tap
            // went out. Neither proves what happened in the app.
            report.stopped_tap = Some(crate::control::StoppedTap {
                sent: self.tracks.last_sent_tap.is_some_and(|i| i >= stop.step),
                screen: None,
            });
        }
        self.end_tracks(&mut report, began, run.sent).await;
        let submission_stopped = report.stopped.as_ref().is_some_and(|stop| {
            matches!(
                batch.steps.get(stop.step),
                Some(Step::Type { submit: true, .. })
            )
        });
        if submission_stopped {
            // A new read could restore fields withheld by submission_result.
            report.front = report
                .stopped
                .as_ref()
                .and_then(|stop| stop.report.front.clone());
            report.not_shown = batch.show.then_some(Reason::Interrupted);
        } else if batch.show {
            // Keep every direct answer while preparing this view. A later
            // reading of the expected app cannot undo an earlier departure.
            let answers = report.stopped_tap.as_ref().map(|_| {
                let log = Arc::new(crate::control::FrontLog::default());
                self.direct_answers = Arc::downgrade(&log);
                log
            });
            if let Err(reason) = self.show_now(&mut report, run.sent).await {
                report.screen = None;
                report.capture = None;
                report.not_shown = Some(self.why(reason));
            }
            if let Some(answers) = answers {
                let seen = answers.revision();
                if seen.different != 0
                    || seen.doubts != 0
                    || seen.last.as_deref() != report.front.as_ref()
                {
                    self.batch_watch = None;
                }
            }
        } else {
            let last = match &report.stopped {
                Some(stopped) => Some(&stopped.report),
                None => report.done.last(),
            };
            let reason = |last: &Report| last.reason.as_ref().and_then(Reason::front).cloned();
            report.front = last.and_then(|last| last.front.clone().or_else(|| reason(last)));
        }
        if self.submission_batch
            && (self.protected_seen
                || self.unwanted().is_some()
                || (submission_stopped
                    && (!self.keep_out.is_empty()
                        || report.stopped.as_ref().is_some_and(|stop| {
                            matches!(stop.report.reason, Some(Reason::Refused(_)))
                        })))
                || report
                    .front
                    .as_ref()
                    .is_some_and(|f| self.allowed(f).is_err())
                || report
                    .not_shown
                    .as_ref()
                    .is_some_and(|why| why.front().is_some_and(|f| self.allowed(f).is_err())))
        {
            report.front = None;
            report.screen = None;
            report.capture = None;
            report.not_shown = batch.show.then_some(Reason::Interrupted);
            for step in report
                .done
                .iter_mut()
                .chain(report.stopped.iter_mut().map(|stop| &mut stop.report))
            {
                Self::hide_step(step);
            }
        }
        if let Some(tap) = &mut report.stopped_tap
            && let Some(stop) = &report.stopped
            && stop.more_sent == 0
            && self.batch_watch.as_ref().and_then(|watch| watch.last_clear) == Some(stop.step)
            && matches!(
                stop.report.reason,
                Some(Reason::Phone(Fault::Slow | Fault::Failed(_)))
            )
            && !self.protected_seen
            && self.held.is_empty()
            && !self.submission_batch
            && self.switcher.is_none()
            && self.unwanted().is_none()
            && !batch.halt.is_set()
            && report.not_shown.is_none()
        {
            tap.screen = self.tap_screen(run.expect.as_ref(), report.front.as_ref());
        }
        self.batch_watch = None;
        self.touched = run.sent;
        if sequence {
            if let Some(stop) = &report.stopped {
                let stage = if stop.step < first {
                    TapsStop::Launch
                } else {
                    TapsStop::Dispatch
                };
                self.skip(CalculatorSkip::Taps(stage));
            }
            let ok = report.stopped.is_none()
                && report
                    .done
                    .iter()
                    .all(|r| r.outcome == Outcome::Sent && r.reason.is_none())
                && report.front == Some(Front::App(crate::elements::CALCULATOR.into()));
            let launched = matches!(batch.steps.first(), Some(Step::Open(_)));
            let stopped_at_home = launched
                && run.ground.is_none()
                && report
                    .stopped
                    .as_ref()
                    .and_then(|stop| stop.report.reason.as_ref()?.front())
                    == Some(&Front::Home);
            if let Err(reason) = self
                .reader
                .state
                .layouts
                .finish(ok, launched, stopped_at_home)
            {
                self.skip(CalculatorSkip::Layout(reason));
            }
            self.tell_pad();
            self.tell_launch();
            if let Some(stop) = &report.stopped
                && launched
                && (stop.step < first
                    || stop.step == first && stop.report.outcome == Outcome::NotSent)
                && let Some(reason) = &stop.report.reason
            {
                self.tell_stopped_launch(reason);
            }
        }
        if sequence
            && report.stopped.is_none()
            && !batch.show
            && let (Some(expect), Some(ground)) = (run.expect, run.ground)
        {
            let mut end = SequenceEnd {
                display: Ok(display),
                expect,
                app_mark: ground.app_mark,
                way: self.direction,
                view: self.prepared_view.take(),
                pending: self.pending_tap.take(),
                since: self.at_last_down.clone(),
                early: None,
            };
            // Finish the overlapping quick scan in the row that started
            // it. Never carry a raw dump into another request.
            if let Some(reading) = run.reading {
                end.display = Box::pin(self.finish_display_scan(&mut end, reading))
                    .await
                    .map_err(Box::new);
            }
            self.sequence_end = Some(end);
        }
        let _ = tx.send(report);
    }

    // Redact before the first observer. Keep the outcome, sent keys and cleanup flags.
    pub(super) fn protect_record(&mut self, step: &mut Report) {
        if !self.submission_batch {
            return;
        }
        self.protected_seen |= step
            .front
            .iter()
            .chain(step.reason.as_ref().and_then(Reason::front))
            .chain(step.screen.as_ref().map(|s| &s.front))
            .any(|front| self.allowed(front).is_err());
        if self.protected_seen || self.unwanted().is_some() {
            Self::hide_step(step);
        }
    }

    fn hide_step(step: &mut Report) {
        let continuing = goes_on(step);
        let mut safe = Report::new(
            step.outcome,
            step.reason.as_ref().map(|why| match why {
                Reason::Restyled | Reason::TextAdded | Reason::AppNotChecked if continuing => {
                    why.clone()
                }
                Reason::TooSlow => Reason::TooSlow,
                Reason::OutOfTime => Reason::OutOfTime,
                Reason::Refused(_) => Reason::Refused("permission ended".into()),
                _ if step.typed.as_ref().is_some_and(|t| t.returned) => Reason::AppNotChecked,
                _ => Reason::Interrupted,
            }),
        );
        safe.input = step.input;
        safe.letters_follow = step.letters_follow;
        safe.keyboard_left = step.keyboard_left;
        safe.cursor_left = step.cursor_left;
        safe.text_deleted = step.text_deleted;
        safe.typed = step.typed.take().map(|mut t| {
            t.before = None;
            t.after = None;
            t.layout = None;
            t
        });
        *step = safe;
    }

    /// The next step still goes through its own checks and the gate.
    fn may_follow_switch(&self, front: &Front, next: &Step) -> bool {
        match next {
            Step::Wait(Condition::Front(wanted), _) | Step::Check(Condition::Front(wanted)) => {
                is_expected(front, wanted)
            }
            // Keep an explicit way out of an app that must be left alone.
            Step::Go(Go::Home) | Step::Open(_) => self.allowed(front).is_err(),
            _ => false,
        }
    }

    /// Tell how the batch ended, and the taps that it did not finish.
    pub(super) async fn end_tracks(
        &mut self,
        report: &mut BatchReport,
        began: Instant,
        sent: bool,
    ) {
        self.track = None;
        let tracks = std::mem::take(&mut self.tracks);
        if let Some(stopped) = &report.stopped {
            let open = tracks.steps.iter().skip(stopped.step);
            for track in open.take(1 + stopped.more_sent).flatten() {
                track.ended(&stopped.report);
            }
        }
        let up = Instant::now();
        // The rest never had its turn, which dropping says.
        drop(tracks.steps);
        let Some(track) = tracks.batch else {
            return;
        };
        let stopped = report.stopped.as_ref().map(|s| &s.report);
        if !sent {
            return stopped.into_iter().for_each(|report| track.ended(report));
        }
        track.begin(None, None);
        if let Some(stopped) = stopped.filter(|s| s.outcome == Outcome::Unknown) {
            track.ended(stopped);
        } else {
            // Only of a finger in this batch.
            let last_up = self.last_up.filter(|at| (began..=up).contains(at));
            let last_up = last_up.unwrap_or(up);
            let reason = stopped.and_then(|s| s.reason.as_ref());
            track.sent(last_up, reason.map(ToString::to_string));
        }
        report.change = self.batch_change().await;
        match report.change {
            Change::Changed => track.seen(Evidence::Stream),
            Change::Same => track.no_change(),
            Change::NotCompared => {}
        }
    }

    // Only use live local streams. The batch-wide change may belong to an earlier
    // step. Allow for late foreground news without waiting or asking the phone.
    fn tap_screen(
        &mut self,
        expect: Option<&Expect>,
        after: Option<&Front>,
    ) -> Option<(Front, Change)> {
        let down = (*self.last_down.borrow())?;
        let watch = self.batch_watch.as_ref()?;
        let changes = self.device.as_mut()?.changes()?;
        if !changes.same_channel(&watch.changes) || changes.has_changed().is_err() {
            return None;
        }
        let scene = *changes.borrow();
        if !scene.is_still || self.is_flickering() {
            return None;
        }
        let (change, through) = match scene.changed {
            Some(at) if at >= down + self.soonest() => (Change::Changed, at),
            Some(at) if at >= down => return None,
            _ => (Change::Same, down + self.limits.change),
        };
        // The channel may stay open after the receiver stops. Require frames
        // on both sides of this gesture, including after release.
        let (since, last) = self.device.as_ref()?.video_span()?;
        let up = self.last_up?;
        if since >= down || up < down || last <= up || last < through {
            return None;
        }
        // A final picture can identify the app at one instant. It cannot
        // rule out a switch before release whose notice is still in flight.
        let through = through.max(up);
        let (known, began) = self.told_from.as_ref()?;
        let fronts = self.device.as_mut()?.fronts()?;
        if *began > down || !fronts.same_channel(known) || fronts.has_changed().is_err() {
            return None;
        }
        let news = fronts.borrow().clone()?;
        if news.asked.elapsed() > self.limits.unseen
            || !matches!(news.front, Front::App(_))
            || !is_expected(&news.front, expect?)
            || news.since > down
            || news.moving_since.is_some()
            || news.asked < through + self.limits.news
            || after.is_some_and(|front| front != &news.front)
        {
            return None;
        }
        self.allowed(&news.front).ok()?;
        Some((news.front, change))
    }

    /// Whether the screen changed since the first tap, waiting for it if needed.
    async fn batch_change(&mut self) -> Change {
        let soonest = self.soonest();
        let Some(watch) = self.batch_watch.as_mut() else {
            return Change::NotCompared;
        };
        let first = watch.first + soonest;
        let was_still = watch.was_still;
        let changes = &mut watch.changes;
        let last = self.last_down.borrow().unwrap_or(first);
        let left = (last + self.limits.change).saturating_duration_since(Instant::now());
        let over = over(self.turn.clone(), self.closing.clone());
        let change = changes.wait_for(|scene| scene.changed.is_some_and(|at| at >= first));
        tokio::select! {
            biased;
            () = over => Change::NotCompared,
            change = timeout(left, change) => match change {
                // Otherwise it may be from something before the first tap.
                Ok(Ok(_)) if was_still => Change::Changed,
                Err(_) if was_still => Change::Same,
                _ => Change::NotCompared,
            },
        }
    }

    /// Find what can never work before anything is sent: the first problem of each step.
    fn check_steps(&self, steps: &[Step], most_time: Duration) -> Vec<(usize, Reason)> {
        if steps.is_empty() || steps.len() > self.limits.batch_steps {
            let most = self.limits.batch_steps;
            let why = format!("a batch has between 1 and {most} steps");
            return vec![(0, Reason::Invalid(why))];
        }
        let mut problems = Vec::new();
        let mut path = Path::default();
        let mut rows: Option<Rows> = None;
        for (i, step) in steps.iter().enumerate() {
            if let Some(rows) = rows.as_mut().filter(|rows| rows.other == i) {
                rows.after_first = std::mem::replace(&mut path, rows.before);
            }
            if let Some(rows) = rows.take_if(|rows| rows.end == i) {
                path = path.or(rows.after_first);
            }
            let row_end = match &rows {
                Some(rows) if i < rows.other => rows.other,
                Some(rows) => rows.end,
                None => steps.len(),
            };
            if let Step::If { then, other, .. } = step {
                let end = i + 1 + then + other;
                if rows.is_some() || then + other == 0 || end > steps.len() {
                    let why = "the steps of a condition come right after it, and none of them can be another condition";
                    // Nobody knows which steps belong together from here on.
                    problems.push((i, Reason::Invalid(why.into())));
                    return problems;
                }
                path = path.apart();
                rows = Some(Rows {
                    other: i + 1 + then,
                    end,
                    before: path,
                    after_first: path,
                });
            }
            if let Step::Until { times, body, .. } = step {
                let end = i + 1 + body;
                let inside = steps.get(i + 1..end).unwrap_or_default();
                let has_switcher = |s: &Step| matches!(s, Step::Go(Go::Recents));
                if rows.is_some()
                    || inside.is_empty()
                    || *times == 0
                    || inside.iter().any(has_switcher)
                {
                    let why = "the steps to repeat come right after their condition. None of them can be another condition or open the app switcher";
                    problems.push((i, Reason::Invalid(why.into())));
                    return problems;
                }
                // Each step can also come after all of them.
                let before = Path {
                    sent: true,
                    has_moved: path.has_moved || inside.iter().any(is_for_focused),
                    last: LastInput::Other,
                    ..path
                };
                path = before;
                rows = Some(Rows {
                    other: end,
                    end,
                    before,
                    after_first: before,
                });
            }
            let to_come = &steps[i + 1..row_end.max(i + 1)];
            if let Err(reason) = self.check_after(path, (i, step), to_come, most_time) {
                problems.push((i, reason));
            }
            path = path.after(step);
        }
        problems
    }

    /// One step after everything on `path`, and before those in `to_come`.
    fn check_after(
        &self,
        path: Path,
        (i, step): (usize, &Step),
        to_come: &[Step],
        most_time: Duration,
    ) -> Result<(), Reason> {
        // A look during the batch does not count, because the caller has not
        // seen it. Leaving an app needs none.
        let is_harmless = match step {
            Step::Open(app) => !app.restarts(),
            step => matches!(step, Step::Go(_)) || !step.is_input(),
        };
        if self.look_after.is_some() && !is_harmless {
            return Err(Reason::LookFirst);
        }
        let leaves = matches!(step, Step::Open(_) | Step::Go(_));
        if path.in_switcher && !leaves {
            return Err(Reason::AppSwitcher);
        }
        self.check_step(step, path.sent, most_time)?;
        // Any step may have moved the fields. An app can also open with its keyboard up.
        if i > 0 && is_point(step) && needs_field(to_come) {
            let why = "a tap at a point can lead to a text only as the first step, because a step before it may have moved the field; tap the field by its name, or end the batch before this tap, look at the screen, and send the rest then";
            return Err(Reason::Invalid(why.into()));
        }
        let is_blind = is_point(step)
            || matches!(
                step,
                Step::Scroll { .. } | Step::Swipe(_) | Step::Gesture(_)
            );
        if path.has_moved && is_blind {
            let why = "the keyboard has moved the screen since a text was typed; look again before the next tap or swipe";
            return Err(Reason::Invalid(why.into()));
        }
        if let Step::Key(key) = step {
            check_key(*key)?;
            if path.last != LastInput::Text {
                let why = "a key can only come after a text in the same row of steps, and none after `tab`, because then nobody knows where it goes; press it on its own";
                return Err(Reason::Invalid(why.into()));
            }
        }
        if is_for_focused(step) && matches!(path.last, LastInput::Text | LastInput::Other) {
            let why = "tap the field right before a text, unless the text is the first input";
            return Err(Reason::Invalid(why.into()));
        }
        Ok(())
    }

    fn check_step(&self, step: &Step, sent: bool, most_time: Duration) -> Result<(), Reason> {
        let check_time = |time: Duration| {
            if time > most_time {
                return Err(Reason::Invalid(format!(
                    "a batch can take at most {} seconds",
                    most_time.as_secs()
                )));
            }
            Ok(())
        };
        match step {
            Step::Tap { target, press } => {
                if let Target::Element(selector) = target {
                    if selector.is_blank() && selector.within.is_none() {
                        return Err(Reason::BlankSelector);
                    }
                    if sent && selector.mark.is_some() {
                        return Err(Reason::Invalid(
                            "a mark is only for the first input; look for a name instead".into(),
                        ));
                    }
                }
                check_press(*press)
            }
            Step::TapRead { press, .. } => check_press(*press),
            Step::Type { field, into, .. } => {
                if into.is_some() && *field != Field::Focused {
                    return Err(Reason::Invalid(
                        "name either the field or the keyboard for a text, not both".into(),
                    ));
                }
                if sent && matches!(field, Field::Vouched(_)) {
                    return Err(Reason::Invalid(
                        "nobody has seen the keyboard after another input; leave it out, and the field is read".into(),
                    ));
                }
                let Some(request) = typing(step, None) else {
                    return Ok(());
                };
                check_text(&request)?;
                if sent && *field == Field::Focused {
                    let planned =
                        Planned::new(&request.text, Some(Layout::English), request.method)?;
                    typing::check_length(&planned.strokes, &self.limits, self.deadline)?;
                }
                Ok(())
            }
            Step::Key(key) => check_key(*key),
            Step::Scroll {
                until, max_steps, ..
            } => check_scroll(until.as_ref(), *max_steps),
            Step::Swipe(swipe) => {
                path_of(swipe)?;
                self.not_from_an_edge(swipe.begins_at_an_edge())
            }
            Step::Gesture(gesture) => {
                paths_of(gesture, TALL)?;
                self.not_from_an_edge(gesture.begins_at_an_edge())
            }
            Step::Open(app) => self.allowed(&Front::App(app.app.clone())),
            Step::Go(_) => Ok(()),
            Step::Wait(condition, time) => {
                check_time(*time)?;
                self.check_condition(condition)
            }
            Step::Check(condition) => self.check_condition(condition),
            Step::Pause(time) => check_time(*time),
            Step::Capture => Ok(()),
            Step::If { time, .. } | Step::Until { time, .. } => check_time(*time),
        }
    }

    fn check_condition(&self, condition: &Condition) -> Result<(), Reason> {
        match condition {
            Condition::Front(Expect::App(app)) => self.allowed(&Front::App(app.clone())),
            Condition::Front(Expect::Home) | Condition::Read(_) => Ok(()),
            Condition::Shown(selector) | Condition::Gone(selector) => {
                if selector.is_blank() {
                    Err(Reason::BlankSelector)
                } else if selector.mark.is_some() {
                    Err(Reason::Invalid(
                        "a mark belongs to one reading; look for a name instead".into(),
                    ))
                } else {
                    Ok(())
                }
            }
        }
    }

    /// Ask the gate about one step.
    pub(super) async fn pass(
        &mut self,
        gate: &dyn Gate,
        i: usize,
        step: &mut Step,
        run: &Run,
    ) -> Result<(), Reason> {
        self.go_on()?;
        let target = match step {
            Step::Open(app) => {
                app.app = self.resolve(std::mem::take(&mut app.app)).await?;
                Some(Expect::App(app.app.clone()))
            }
            Step::Wait(Condition::Front(wanted), _) | Step::Check(Condition::Front(wanted)) => {
                Some(wanted.clone())
            }
            Step::Go(Go::Home) => Some(Expect::Home),
            _ => run.expect.clone(),
        };
        let opens = match step {
            Step::Open(_) | Step::Go(Go::Home) => target.clone(),
            Step::Go(Go::Back) => {
                self.agreed = self.before_this().await?;
                self.agreed.clone().map(Expect::App)
            }
            _ => None,
        };
        let mut answer = gate.before(Next {
            step: i,
            action: step,
            app: target.as_ref(),
            opens: opens.as_ref(),
        });
        loop {
            tokio::select! {
                biased;
                answer = &mut answer => return answer.map_err(Reason::Refused),
                () = sleep(NOTICE) => self.go_on()?,
            }
        }
    }

    async fn step(&mut self, step: Step, run: &mut Run) -> Result<Report, Reason> {
        self.go_on()?;
        match step {
            Step::Tap { target, press } => {
                let expect = run.expect()?;
                let found = match &target {
                    Target::Element(selector) if run.sent => {
                        Some(self.wait_until_ready(selector, &expect).await?)
                    }
                    Target::Element(selector) if run.before_text => {
                        Some(self.locate(selector).await?)
                    }
                    _ => None,
                };
                run.tapped = None;
                if run.before_text {
                    let point = match (&target, &found) {
                        (Target::Point(point), _) => *point,
                        (_, Some((screen, mark))) => target_point(screen, *mark)?,
                        _ => return Err(Reason::FieldUnclear),
                    };
                    run.tapped = Some((self.field_to_tap(point, run.sent).await?, None));
                }
                let tap = Tap {
                    expect: Some(expect),
                    seen: None,
                    target,
                    press,
                    wait: Wait::Checked,
                };
                self.tap(tap, run.after(), found, None).await
            }
            Step::TapRead { pick, press } => {
                let expect = run.expect()?;
                let wait = match run.after() {
                    After::Settled => Wait::Settled,
                    _ => Wait::Checked,
                };
                run.tapped = None;
                // Keep the named tap and its retry loop out of the batch
                // step's future on small stacks, including after a launch.
                Box::pin(self.tap_when_there(&expect, &pick, (press, wait), run)).await
            }
            Step::Type {
                field, ref into, ..
            } => {
                let expect = run.expect()?;
                let tapped = run.tapped.take();
                (run.typed, self.written) = (None, None);
                let request = typing(&step, Some(expect.clone())).ok_or(Reason::NoField)?;
                let submit = request.submit;
                let mut initial = self.text_start();
                let result = async {
                    if let Some((_, Some(view))) = &tapped {
                        initial
                            .after_tap(view)
                            .map_err(|why| self.typing_interrupted(why))?;
                    }
                    if run.sent && field == Field::Read {
                        self.wait_for_keyboard(&expect, request.method).await?;
                    }
                    let found = match field {
                        Field::Focused => Some(Found {
                            ready: self
                                .find_field(
                                    &expect,
                                    &request.text,
                                    request.method,
                                    tapped.as_ref().map(|(field, _)| field),
                                    into.as_ref(),
                                )
                                .await?,
                            first: None,
                        }),
                        _ => None,
                    };
                    self.type_text(request, run.after(), found, Some(initial))
                        .await
                }
                .await;
                let result = self.explain(result).await;
                self.after_text(&result, true).await;
                self.submission_result(submit, result)
            }
            Step::Key(key) => {
                let expect = run.expect()?;
                let latest = self.written.take();
                let is_first = latest.is_some();
                run.typed = latest.or(run.typed.take());
                let written = run.typed.as_ref().ok_or(Reason::FieldUnclear)?;
                let stroke = stroke_of(key).ok_or(Reason::FieldUnclear)?;
                let result = async {
                    let known = self.arm_in_field(&expect, written, is_first).await?;
                    self.press_all(&expect, &[stroke], Some(known)).await?;
                    self.aftermath(&expect, None, run.after()).await
                }
                .await;
                self.after_text(&result, true).await;
                result
            }
            Step::Scroll {
                direction,
                until,
                max_steps,
            } => {
                // A search reads the screen after every swipe anyway.
                let after = if until.is_some() {
                    After::Settled
                } else {
                    run.after()
                };
                let scroll = Scroll {
                    expect: Some(run.expect()?),
                    seen: None,
                    direction,
                    until,
                    max_steps,
                };
                self.scroll(scroll, after).await
            }
            Step::Swipe(swipe) => {
                let swipe = Swipe {
                    expect: Some(run.expect()?),
                    seen: None,
                    ..swipe
                };
                self.drag(swipe, run.after()).await
            }
            Step::Gesture(gesture) => {
                let gesture = Gesture {
                    expect: Some(run.expect()?),
                    seen: None,
                    ..gesture
                };
                self.move_fingers(gesture, run.after()).await
            }
            Step::Open(app) => {
                // Any app may be in front, but not the lock screen.
                let fallback = Expect::App(app.app.clone());
                let report = Box::pin(self.open(app, run.gate.as_deref(), None)).await?;
                // Only a successful arm and matching launch confirmation
                // can supply the first named tap's live touch service.
                run.consecutive = self
                    .prepared_view
                    .take()
                    .filter(|view| Some(&view.front) == report.front.as_ref());
                run.expect = Some(match &report.front {
                    Some(Front::App(opened)) => Expect::App(opened.clone()),
                    _ => fallback,
                });
                Ok(report)
            }
            Step::Go(go) => {
                if go == Go::Recents {
                    // Nobody has looked at what it shows.
                    self.named = None;
                }
                let report = self.go(go).await?;
                run.expect = match (go, &report.front) {
                    (Go::Home, _) => Some(Expect::Home),
                    (Go::Back, Some(Front::App(app))) => Some(Expect::App(app.clone())),
                    (Go::Back, Some(Front::Home)) => Some(Expect::Home),
                    _ => None,
                };
                Ok(report)
            }
            Step::Wait(condition, time) => self.wait_for(&condition, time, run).await,
            Step::Check(condition) => self.wait_for(&condition, Duration::ZERO, run).await,
            Step::Pause(time) => {
                let expect = run.expect()?;
                self.still_in(Some(&expect), &expect).await?;
                self.rest(time).await?;
                Ok(Report::new(Outcome::NotSent, None))
            }
            Step::Capture => {
                let expect = run.expect()?;
                let front = self.still_in(Some(&expect), &expect).await?;
                let mut report = Report::new(Outcome::NotSent, None);
                let shot = self.picture_of(&front).await?;
                report.capture = Some(shot);
                report.checked = Some(Basis::Capture);
                report.front = Some(front);
                Ok(report)
            }
            Step::If { pick, time, .. } => {
                let (holds, report) = self.look_for(&pick, time, run).await?;
                run.holds = Some(holds);
                Ok(report)
            }
            Step::Until {
                pick,
                time,
                times,
                body,
            } => {
                let (holds, report) = self.look_for(&pick, Duration::ZERO, run).await?;
                run.holds = Some(holds);
                if holds {
                    return Ok(report);
                }
                let at = run.at;
                let turns = run.turns.get_or_insert_with(|| Turns {
                    at,
                    end: at + 1 + body,
                    since: Instant::now(),
                    rounds: 0,
                    last: Vec::new(),
                });
                if turns.rounds >= times || turns.since.elapsed() >= time {
                    return Err(not_there());
                }
                Ok(report)
            }
        }
    }

    /// Whether `pick` finds something within `time`. An error when nobody can tell.
    async fn look_for(
        &mut self,
        pick: &Picker,
        time: Duration,
        run: &Run,
    ) -> Result<(bool, Report), Reason> {
        let expect = run.expect()?;
        let until = Instant::now() + time;
        let latest = until.max(Instant::now() + self.limits.settle);
        self.release().await;
        if run.sent {
            // The page from before says nothing about the next one.
            self.until_drawn(Instant::now() + BEFORE_CAPTURE).await?;
        }
        let mut report = Report::new(Outcome::NotSent, None);
        report.checked = Some(Basis::Tree);
        loop {
            self.go_on()?;
            let seen = self.is_there(pick, expect.clone()).await?;
            let now = Instant::now();
            match seen {
                Seen::There(front) => {
                    report.front = Some(front);
                    return Ok((true, report));
                }
                Seen::Missing if now >= until => return Ok((false, report)),
                Seen::Unclear(reason) if now >= latest => return Err(reason),
                Seen::Missing | Seen::Unclear(_) => {}
            }
            self.rest(POLL).await?;
        }
    }

    /// Wait, but hear a pause at once.
    async fn rest(&mut self, time: Duration) -> Result<(), Reason> {
        let until = Instant::now() + time;
        loop {
            self.go_on()?;
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            sleep(left.min(Duration::from_millis(50))).await;
        }
    }

    /// For steps that send no input themselves. `fallback` only names an app in
    /// the refusal.
    async fn still_in(
        &mut self,
        expect: Option<&Expect>,
        fallback: &Expect,
    ) -> Result<Front, Reason> {
        let (front, _) = self.front_now().await.map_err(Reason::Phone)?;
        self.belongs(&front, expect, fallback)?;
        Ok(front)
    }

    fn belongs(
        &self,
        front: &Front,
        expect: Option<&Expect>,
        fallback: &Expect,
    ) -> Result<(), Reason> {
        self.allowed(front)?;
        let right = match front {
            Front::Locked => false,
            Front::Hidden => true,
            front => expect.is_none_or(|expect| is_expected(front, expect)),
        };
        if right {
            return Ok(());
        }
        Err(Reason::WrongApp {
            expected: expect.unwrap_or(fallback).clone(),
            actual: front.clone(),
        })
    }

    /// A screen read in passing: stop for another app or for Control Center. An
    /// app that changed during the reading only makes this reading useless.
    fn usable(&self, screen: &Screen, expect: &Expect) -> Result<bool, Reason> {
        if matches!(screen.front, Front::Unclear(_)) {
            return Ok(false);
        }
        self.belongs(&screen.front, Some(expect), expect)?;
        if screen.covered == Some(true) {
            return Err(Reason::CoveredBySystem);
        }
        Ok(!screen.is_empty())
    }

    /// After an input, wait until the element is there, can be tapped, and is in
    /// the same place in two readings in a row.
    async fn wait_until_ready(
        &mut self,
        selector: &Selector,
        expect: &Expect,
    ) -> Result<(Screen, Mark), Reason> {
        let until = Instant::now() + self.limits.settle;
        // On a keypad nothing moves, so the screen from before the last input
        // already counts as the first of the two.
        let mut before = self.reader.state.latest.clone();
        loop {
            let screen = self.read_screen().await?;
            let mut missing = Reason::Moved;
            if self.usable(&screen, expect)? {
                let ready = pick(&screen, selector)
                    .and_then(|mark| target_point(&screen, mark).map(|_| mark));
                match ready {
                    Ok(mark) => {
                        let still = screen.element(mark).is_some_and(|e| {
                            before
                                .as_ref()
                                .is_some_and(|b| b.visible().any(|(_, old)| is_same(old, e)))
                        });
                        if still {
                            return Ok((screen, mark));
                        }
                    }
                    Err(reason) => missing = reason,
                }
            }
            if Instant::now() >= until {
                return Err(missing);
            }
            before = Some(screen);
            self.rest(POLL).await?;
        }
    }

    /// [`Self::tap_read`], once the screen has what `pick` looks for. After an input,
    /// the page from before may still be there, so it waits for what that changes. Then
    /// one reading is mostly enough.
    async fn tap_when_there(
        &mut self,
        expect: &Expect,
        pick: &Picker,
        (press, wait): (Press, Wait),
        run: &mut Run,
    ) -> Result<Report, Reason> {
        // The keyboard on the screen moves everything when it comes back.
        self.show_keyboard().await;
        let quick = !run.before_text;
        // A field still needs a full dump with identifiers. A live listener
        // can cover its layout through preparation and down just as for a button.
        let eligible = press == Press::Once && self.reached.is_none();
        let mut previous = run.consecutive.take();
        if self.pending_tap.is_some() {
            let revision = self.device.as_ref().and_then(Device::front_revision);
            self.track_tap_events(revision.as_ref())?;
        }
        let monitored = eligible && self.monitored().is_some();
        let trust = eligible && (quick || monitored);
        if run.sent && !monitored {
            self.until_drawn(Instant::now() + BEFORE_CAPTURE).await?;
        }
        let until = Instant::now() + self.limits.settle;
        // One reading then also says whether the field is for a password.
        let reader = pick.reader;
        let mut without_ids = 0;
        loop {
            self.go_on()?;
            let chosen = Arc::new(std::sync::Mutex::new(Chosen::Nothing));
            let (pick, kept, before_text) = (pick.clone(), chosen.clone(), run.before_text);
            let choose = Box::new(move |tree: &Tree| {
                let picked = (pick.select)(tree);
                let field = || {
                    let id = picked.as_ref().ok()?;
                    let element = tree.elements.iter().find(|e| e.id == *id)?;
                    Some(Tapped::on(tree, element, pick.tap_name.as_deref()))
                };
                let now = match (&picked, before_text) {
                    (Err(Unpicked::Never), _) => Chosen::Never,
                    (Ok(_), true) => field().map_or(Chosen::Nothing, |field| match field {
                        Ok(field) => Chosen::Field(field),
                        Err(reason) => Chosen::NoText(reason),
                    }),
                    _ => Chosen::Nothing,
                };
                let is_wrong = matches!(now, Chosen::NoText(_));
                *kept.lock().unwrap_or_else(PoisonError::into_inner) = now;
                match picked {
                    Ok(id) if !is_wrong => Ok(id),
                    _ => Err("it is not clear what to tap".into()),
                }
            });
            let tap = TapRead {
                how: Read {
                    // Reading takes over the list.
                    keep_out: self.keep_out.clone(),
                    quick,
                    reader: reader.into(),
                    ..Read::default()
                },
                seen: None,
                expect: Some(expect.clone()),
                press,
                wait,
            };
            self.trust_events = trust;
            if let Some(old) = &previous {
                let now = self.monitored().ok_or(Reason::Interrupted)?;
                if old.source != now.source
                    || old.app_changes != now.app_changes
                    || old.front != now.front
                {
                    return Err(Reason::Interrupted);
                }
                // The preceding tap already armed the same live touch service.
                self.prepared_view = (trust && old == &now).then_some(now);
            }
            let act = if run.before_text {
                Act::BeforeText
            } else {
                Act::Press
            };
            let result = Box::pin(self.tap_read(tap, super::Pick::new(choose), act)).await;
            let view = self.prepared_view.take();
            self.trust_events = false;
            // Only the view checked before down can take over from the
            // event counter. An answer after lift could hide a round trip.
            if matches!(&result, Ok(r) if r.outcome == Outcome::Sent) {
                if view.is_some() {
                    self.pending_tap = None;
                }
                run.consecutive = view;
            } else if run.before_text && view.is_some() {
                // A retry while the field appears must not cross a touch
                // or an app switch during the preceding scan.
                previous = view;
            }
            if !matches!(&result, Ok(r) if r.outcome == Outcome::Sent && r.reason.is_none() && r.front_changed == Some(false))
            {
                self.button = None;
            }
            let chosen = {
                let mut chosen = chosen.lock().unwrap_or_else(PoisonError::into_inner);
                std::mem::replace(&mut *chosen, Chosen::Nothing)
            };
            let is_final = match chosen {
                Chosen::Field(field) => {
                    run.tapped = Some((field, run.consecutive.take()));
                    false
                }
                Chosen::NoText(reason) if !self.touched => return Err(reason),
                chosen => matches!(chosen, Chosen::Never),
            };
            let reason = match &result {
                Ok(report) if report.outcome == Outcome::NotSent => report.reason.as_ref(),
                Ok(_) => return result,
                Err(reason) => Some(reason),
            };
            let may_pass = matches!(
                reason,
                Some(
                    Reason::NotPicked(_)
                        | Reason::Moved
                        | Reason::ScreenMoved
                        | Reason::Incomplete
                        | Reason::CoveredBySystem
                        // By a keyboard that is about to go, for example.
                        | Reason::Overlapped(_)
                )
            );
            if matches!(reason, Some(Reason::Incomplete)) && self.lacks_ids {
                without_ids += 1;
                // Some apps never send them. Nobody knows then whether it is for a password.
                if without_ids == 2 {
                    return Err(Reason::FieldUnclear);
                }
            }
            if self.touched || !may_pass || is_final || Instant::now() >= until {
                // The new screen is only for those who may see it.
                let no_tree = |report| Report {
                    tree: None,
                    ..report
                };
                return match result {
                    // Its words are about a picture.
                    Err(Reason::ScreenMoved) => Err(Reason::Moved),
                    result => result.map(no_tree),
                };
            }
            self.rest(POLL).await?;
        }
    }

    /// A field that was just tapped needs a moment to get its keyboard.
    async fn wait_for_keyboard(&mut self, expect: &Expect, method: Method) -> Result<(), Reason> {
        self.show_keyboard().await;
        let until = Instant::now() + self.limits.settle;
        loop {
            let screen = self.read_screen().await?;
            if self.usable(&screen, expect)? && screen.focused().is_some() {
                input_field(&screen, method)?;
                if screen.keyboard().is_some() {
                    // Focus can change as the keyboard appears. Typing checks it again.
                    return Ok(());
                }
            }
            if Instant::now() >= until {
                return Ok(());
            }
            self.rest(POLL).await?;
        }
    }

    async fn wait_for(
        &mut self,
        condition: &Condition,
        time: Duration,
        run: &mut Run,
    ) -> Result<Report, Reason> {
        let until = Instant::now() + time;
        if matches!(condition, Condition::Read(_)) {
            // The page from before may have it too.
            self.release().await;
            if run.sent {
                self.until_drawn(until.min(Instant::now() + BEFORE_CAPTURE))
                    .await?;
            }
        }
        loop {
            self.go_on()?;
            let missing = match condition {
                Condition::Read(pick) => match self.is_there(pick, run.expect()?).await? {
                    Seen::There(front) => {
                        let mut report = Report::new(Outcome::NotSent, None);
                        report.checked = Some(Basis::Tree);
                        report.front = Some(front);
                        return Ok(report);
                    }
                    Seen::Missing => not_there(),
                    Seen::Unclear(reason) => reason,
                },
                Condition::Front(wanted) => {
                    let (front, _) = self.front_now().await.map_err(Reason::Phone)?;
                    self.allowed(&front)?;
                    if front == Front::Hidden {
                        return Err(Reason::AppHidden);
                    }
                    if is_expected(&front, wanted) {
                        run.expect = Some(wanted.clone());
                        let mut report = Report::new(Outcome::NotSent, None);
                        report.front = Some(front);
                        return Ok(report);
                    }
                    // On the way from one app to the next.
                    let passing = matches!(front, Front::Home | Front::Unclear(_))
                        || run.expect.as_ref().is_some_and(|e| is_expected(&front, e));
                    let wrong = Reason::WrongApp {
                        expected: wanted.clone(),
                        actual: front,
                    };
                    if !passing {
                        return Err(wrong);
                    }
                    wrong
                }
                Condition::Shown(selector) | Condition::Gone(selector) => {
                    let expect = run.expect()?;
                    let screen = self.read_screen().await?;
                    let usable = self.usable(&screen, &expect)?;
                    let shown = first_in_view(&screen, selector).is_some();
                    let wanted = matches!(condition, Condition::Shown(_));
                    if usable && shown == wanted {
                        let mut report = Report::new(Outcome::NotSent, None);
                        report.checked = Some(Basis::Tree);
                        report.front = Some(screen.front.clone());
                        report.screen = Some(screen);
                        return Ok(report);
                    }
                    if wanted {
                        Reason::NotFound {
                            on_screen: candidates(&screen),
                        }
                    } else {
                        Reason::StillThere
                    }
                }
            };
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(missing);
            }
            self.rest(left.min(POLL)).await?;
        }
    }

    async fn is_there(&mut self, pick: &Picker, expect: Expect) -> Result<Seen, Reason> {
        let how = Read {
            // Reading takes over the list.
            keep_out: self.keep_out.clone(),
            quick: true,
            ..Read::default()
        };
        let shown = match self.read_to_tap(&how, &mut Some(expect)).await {
            Ok(shown) => shown,
            Err(Reason::Moved | Reason::ScreenMoved) => {
                let why = "the screen changed while it was read";
                return Ok(Seen::Unclear(Reason::NotPicked(why.into())));
            }
            Err(reason @ (Reason::Incomplete | Reason::CoveredBySystem)) => {
                return Ok(Seen::Unclear(reason));
            }
            Err(reason) => return Err(reason),
        };
        // Even without a capture, later steps depend on what this condition saw.
        self.pin_direction(shown.tree.screen.orientation)?;
        // An error in the code of the caller only ends this batch.
        let found = catch_unwind(AssertUnwindSafe(|| (pick.select)(&shown.tree)));
        match found.unwrap_or(Err(Unpicked::Never)) {
            Ok(_) => Ok(Seen::There(shown.front)),
            Err(Unpicked::NotYet) => Ok(Seen::Missing),
            Err(Unpicked::Never) => Err(not_there()),
        }
    }

    /// With apps to keep out of, a reading is only for the caller when it is clear what
    /// was in front.
    fn is_certain(&self, screen: &Screen) -> bool {
        self.keep_out.is_empty() || !matches!(screen.front, Front::Unclear(_))
    }

    /// Show the caller where the batch ended. The last step has often done that.
    /// An error says why nothing may be shown.
    async fn show_now(&mut self, report: &mut BatchReport, sent: bool) -> Result<(), Reason> {
        if let Some(reason) = self.unwanted() {
            return Err(reason);
        }
        let unseen = self.look_after;
        let last = match &mut report.stopped {
            Some(stopped) => Some(&mut stopped.report),
            None => report.done.last_mut(),
        };
        let shown = last.and_then(|last| {
            report.screen = last.screen.take();
            report.capture = last.capture.take();
            last.front.clone()
        });
        report.screen = report.screen.take().filter(|s| self.is_certain(s));
        if let Err(reason) = self.may_show() {
            report.front = shown;
            return Err(reason);
        }
        if report.screen.is_none() && report.capture.is_none() {
            let (front, _) = self.front_now().await.map_err(Reason::Phone)?;
            if report.stopped_tap.is_some()
                && let Some(log) = self.direct_answers.upgrade()
            {
                log.record(&front);
            }
            report.front = Some(front.clone());
            if front == Front::Locked {
                return Err(Reason::OutdatedPicture(front));
            }
            self.allowed(&front)?;
            // Whatever ended the batch, there is time for one look.
            self.halt = Halt::default();
            self.deadline = Instant::now() + self.limits.settle;
            let comparing = report.stopped_tap.is_some();
            match self.read_settled(true, comparing).await {
                Some((screen, settled)) if self.is_certain(&screen) => {
                    if comparing && settled != Some(true) {
                        self.batch_watch = None;
                    }
                    report.front = Some(screen.front.clone());
                    report.screen = Some(screen);
                }
                _ => {
                    // A phone that answers slowly has to answer several times.
                    self.deadline = Instant::now() + self.limits.settle * 3;
                    let picture = if sent {
                        self.picture_of_result(Instant::now() + BEFORE_CAPTURE, front)
                            .await
                    } else {
                        self.picture(self.limits.read, Some(front)).await
                    };
                    match picture {
                        Ok((shot, front)) => {
                            report.capture = Some(shot);
                            report.front = front.or(report.front.take());
                        }
                        // What came to the front instead.
                        Err(reason) => {
                            if let Some(front) = reason.front() {
                                report.front = Some(front.clone());
                            }
                            return Err(reason);
                        }
                    }
                }
            }
        } else {
            report.front = shown;
        }
        if report.capture.is_some() && self.keep_out.is_empty() {
            let before = report.front.clone();
            let shows = match &before {
                Some(before) => self.still_shows(before).await,
                None => Err(Reason::OutdatedPicture(Front::Unclear(
                    "nobody asked".into(),
                ))),
            };
            if let Err(reason) = shows {
                report.front = reason.front().cloned();
                self.unsee(unseen);
                return Err(reason);
            }
        }
        if let Some(front) = &report.front {
            self.allowed(front)?;
        }
        if let Some(screen) = &report.screen {
            // As good as a look by the caller.
            self.look_after = None;
            self.last_app = match &screen.front {
                Front::App(id) => Some(id.clone()),
                _ => None,
            };
        }
        Ok(())
    }
}

/// Only what nobody can check on this phone at all may stay open.
pub(super) fn goes_on(step: &Report) -> bool {
    step.outcome != Outcome::Unknown
        && matches!(
            step.reason,
            None | Some(Reason::AppNotChecked | Reason::Restyled | Reason::TextAdded)
        )
        && step
            .typed
            .as_ref()
            .is_none_or(|typed| matches!(typed.verdict, Verdict::Exact | Verdict::Restyled))
}

fn not_there() -> Reason {
    Reason::NotPicked("it is not on the screen".into())
}

/// Whether waiting could still help.
fn may_come(reason: &Reason) -> bool {
    matches!(
        reason,
        Reason::NotPicked(_)
            | Reason::NotFound { .. }
            | Reason::StillThere
            | Reason::WrongApp { .. }
            | Reason::Incomplete
            | Reason::CoveredBySystem
    )
}

fn is_point(step: &Step) -> bool {
    let Step::Tap { target, .. } = step else {
        return false;
    };
    matches!(target, Target::Point(_))
}

/// Whether the next input is a text that does not say which field it is for.
fn needs_field(rest: &[Step]) -> bool {
    let next = rest.iter().find(|step| step.is_input());
    next.is_some_and(|step| is_for_focused(step) && matches!(step, Step::Type { into: None, .. }))
}

/// Whether the next input is a text for the field that has the keyboard then.
pub(super) fn leads_to_text(rest: &[Step]) -> bool {
    let next = rest.iter().find(|step| step.is_input());
    next.is_some_and(is_for_focused)
}

/// Only those that edit a text or move in it. Return can send it, and the buttons do
/// something else.
fn check_key(key: Key) -> Result<(), Reason> {
    match key {
        Key::Backspace | Key::Tab | Key::Up | Key::Down | Key::Left | Key::Right => Ok(()),
        Key::Return | Key::Button(_) => Err(Reason::Invalid(
            "this key does not work among other steps; press it on its own".into(),
        )),
    }
}

fn is_for_focused(step: &Step) -> bool {
    let Step::Type { field, .. } = step else {
        return false;
    };
    *field == Field::Focused
}

fn typing(step: &Step, expect: Option<Expect>) -> Option<Type> {
    let Step::Type {
        text,
        field,
        clear,
        submit,
        ..
    } = step
    else {
        return None;
    };
    Some(Type {
        expect,
        seen: None,
        text: text.clone(),
        field: *field,
        // A paste makes iOS ask the owner, so it never fits in a batch.
        method: Method::Keys,
        clear: *clear,
        submit: *submit,
    })
}

// Drive the actual DTX listener. A fake that just publishes Home and then
// Calculator cannot represent the other states of those same processes.
#[tokio::test(start_paused = true)]
async fn launch_from_home_covers_only_the_expected_process_notifications() {
    use crate::control::iphone::synthetic::{CALC, Phone, SECRET};
    const HOME: &str = "com.apple.springboard";
    let ms = Duration::from_millis;
    let expect = Expect::App(CALC.into());
    let mut failures = Vec::new();
    for warm in [false, true] {
        for case in [
            "home leaves",
            "pid only",
            "starting",
            "widget",
            "system",
            "combined",
            "unknown",
            "other",
            "left",
            "return",
            "protected",
            "gap",
        ] {
            let mut phone = Phone::new(None);
            let mut device = phone.connect(&|_| {}).await.unwrap();
            if warm {
                device.resume_screen_events();
                let mut heard = device.fronts().unwrap();
                heard.wait_for(Option::is_some).await.unwrap();
                assert_eq!(heard.borrow().as_ref().unwrap().front, Front::Home);
            } else {
                sleep(ms(1003)).await;
                assert_eq!(device.ask_front().await, Ok(Front::Home));
            }
            let start = device.front_revision();
            let events = TapEvents::before_launch(start.as_ref(), Some(Front::Home));
            sleep(ms(if warm { 250 } else { 411 })).await;
            if !warm {
                device.resume_screen_events();
                sleep(ms(10)).await;
                assert!(device.fronts().unwrap().borrow().is_none());
            }
            assert_eq!(phone.counts().on, 1);
            match case {
                "home leaves" => {
                    phone.change(1, HOME, 4);
                    if !warm {
                        sleep(ms(2)).await;
                        let rev = device.front_revision().unwrap();
                        assert!(rev.needs_first_list());
                        assert!(rev.last.is_none());
                    }
                }
                "pid only" => phone.change(1, "", 4),
                "starting" => phone.change(3, CALC, 4),
                "widget" => phone.change(5, "com.apple.chrono.WidgetRenderer-Default", 4),
                "system" => phone.change(6, "com.apple.InputUI", 8),
                "combined" => {
                    phone.change(1, HOME, 4);
                    phone.change(3, CALC, 4);
                    phone.change(6, "com.apple.InputUI", 8);
                }
                "unknown" => phone.change(7, "", 4),
                "other" => phone.change(7, "example.other", 4),
                "protected" => {
                    phone.change(7, SECRET, 8);
                    phone.change(7, SECRET, 4);
                }
                _ => {}
            }
            phone.change(3, CALC, 8);
            match case {
                "left" => phone.change(3, CALC, 4),
                "return" => phone.change(1, HOME, 8),
                "gap" => phone.change(9, "", 8),
                _ => {}
            }
            phone.change(3, CALC, 8);
            let confirmation = if warm { 1117 } else { 1241 };
            let elapsed = if !warm && case == "home leaves" { 2 } else { 0 };
            sleep(ms(confirmation - elapsed)).await;
            phone.answer_calculator();
            assert_eq!(device.ask_front().await, Ok(Front::App(CALC.into())));
            assert_eq!(phone.counts().asks, if warm { 1 } else { 2 });
            let rev = device.front_revision().unwrap();
            let mut events = events.launched(Some(&rev));
            let ready = events.opening(Some(&rev), &expect);
            let covered = (case == "pid only" && warm)
                || matches!(
                    case,
                    "home leaves" | "starting" | "widget" | "system" | "combined"
                );
            if ready.is_ok() != covered {
                failures.push((case, warm, ready));
            }
            device.release().await;
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

// A direct question can see Home between two process notifications even
// when the listener has yet to publish its first foreground.
#[tokio::test(start_paused = true)]
async fn a_direct_home_answer_before_the_first_list_cannot_hide_a_detour() {
    use crate::control::iphone::synthetic::{CALC, OTHER, Phone};

    let ms = Duration::from_millis;
    let expect = Expect::App(CALC.into());
    for (from_home, departure, via_home) in [
        (false, true, false),
        (true, true, true),
        (false, true, true),
        (false, false, true),
    ] {
        let mut phone = Phone::new((!from_home).then_some(OTHER));
        let mut device = phone.connect(&|_| {}).await.unwrap();
        let origin = device.ask_front().await.unwrap();
        let events = TapEvents::before_launch(device.front_revision().as_ref(), Some(origin));
        sleep(ms(1)).await;
        device.resume_screen_events();
        sleep(ms(10)).await;
        if departure {
            if from_home {
                phone.change(1, "com.apple.springboard", 4);
            } else {
                phone.change(3, OTHER, 4);
            }
            sleep(ms(2)).await;
            assert!(device.front_revision().unwrap().needs_first_list());
        }
        if via_home {
            phone.answer_home();
            for _ in 0..2 {
                assert_eq!(device.ask_front().await, Ok(Front::Home));
            }
        }
        let before = device.front_revision().unwrap();
        assert!(before.last.is_none() && before.screen.is_none());
        assert!(device.fronts().unwrap().borrow().is_none());
        phone.change(4, CALC, 8);
        sleep(ms(2)).await;
        phone.answer_calculator();
        assert_eq!(device.ask_front().await, Ok(Front::App(CALC.into())));
        let rev = device.front_revision().unwrap();
        let mut events = events.launched(Some(&rev));
        let allowed = from_home || !via_home;
        assert_eq!(
            events.opening(Some(&rev), &expect),
            if allowed {
                Ok(false)
            } else {
                Err(Reason::Interrupted)
            },
            "home={from_home}, departure={departure}, via_home={via_home}"
        );
        device.release().await;
    }
}

#[test]
fn device558_a_pending_home_cannot_hide_a_detour_before_publication() {
    use crate::control::FrontLog;
    let expect = Expect::App("example.target".into());
    let target = expected_front(&expect);
    for case in ["arrival", "returned", "other", "touch", "lock", "gap"] {
        let log = FrontLog::default();
        log.record(&Front::Home);
        log.reconciled();
        let mut events = TapEvents::before_launch(Some(&log.revision()), Some(Front::Home));
        log.answered(Some(&target));
        log.answered(Some(&Front::Home));
        match case {
            "returned" => {
                log.record(&target);
                log.record(&Front::Home);
            }
            "other" => log.record(&Front::App("example.other".into())),
            "touch" => log.interrupted(crate::control::Interruption::Touch),
            "lock" => log.record(&Front::Locked),
            "gap" => log.gap(),
            _ => (),
        }
        log.record(&target);
        log.reconciled();
        let rev = log.revision();
        assert_eq!(
            events.retry_home(&rev, &expect),
            case == "arrival",
            "{case}"
        );
        assert_eq!(
            events.opening(Some(&rev), &expect).is_ok(),
            case == "arrival",
            "{case}"
        );
    }
}

#[test]
fn device554_home_retry_needs_an_unbroken_launch_history() {
    use crate::control::FrontLog;
    let expect = Expect::App("example.target".into());
    for case in [
        "starting",
        "returned",
        "detour",
        "gap",
        "notification",
        "list",
    ] {
        let log = FrontLog::default();
        log.record(&Front::Home);
        log.reconciled();
        let mut events = TapEvents::before_launch(Some(&log.revision()), Some(Front::Home));
        log.app_state(Front::Home, false, false);
        match case {
            "returned" => log.record(&expected_front(&expect)),
            "detour" => log.record(&Front::App("example.other".into())),
            "gap" => log.changed(true),
            "notification" => {
                log.answered(Some(&expected_front(&expect)));
                log.arrived(&expected_front(&expect));
            }
            "list" => log.answered(Some(&expected_front(&expect))),
            _ => log.app_state(expected_front(&expect), false, false),
        }
        if case != "notification" {
            log.record(&Front::Home);
        }
        log.answered(Some(&Front::Home));
        assert_eq!(
            events.retry_home(&log.revision(), &expect),
            case == "starting",
            "{case}"
        );
    }
}

/// Only how the news came and whether the listener had settled before, for a
/// reader who wants to know why a launch or a Clear stopped.
#[test]
fn a_break_tells_how_it_came_and_never_which_app_it_was() {
    use crate::control::{BreakHow, FrontLog};
    const OTHER: &str = "example.private";
    let expect = Expect::App("example.target".into());
    let other = || Front::App(OTHER.into());
    for (case, why, how, settled) in [
        ("arrives", Break::OtherApp, Some(BreakHow::Foreground), true),
        ("leaves", Break::OtherApp, Some(BreakHow::Background), true),
        (
            "leaves early",
            Break::OtherApp,
            Some(BreakHow::Background),
            false,
        ),
        (
            "suspended early",
            Break::OtherApp,
            Some(BreakHow::Suspended),
            false,
        ),
        (
            "ended early",
            Break::OtherApp,
            Some(BreakHow::Terminated),
            false,
        ),
        ("listed", Break::OtherApp, Some(BreakHow::List), true),
        ("asked", Break::OtherApp, Some(BreakHow::Asked), true),
        (
            "protected",
            Break::OtherApp,
            Some(BreakHow::Protected),
            true,
        ),
        ("home", Break::Home, Some(BreakHow::List), true),
        ("touch", Break::Touch, None, true),
        ("gap", Break::Gap, None, true),
    ] {
        let log = FrontLog::default();
        log.record(&expected_front(&expect));
        if settled {
            log.reconciled();
        }
        let old = log.revision();
        let events = TapEvents::new(Some(&old), true).renewed(Some(&old));
        let before = Instant::now();
        match case {
            "arrives" => _ = log.process_state(other(), 8, false),
            "leaves" | "leaves early" => _ = log.process_state(other(), 4, false),
            "suspended early" => _ = log.process_state(other(), 2, false),
            "ended early" => _ = log.process_state(other(), 1, false),
            "listed" => log.record(&other()),
            "asked" => log.answered(Some(&other())),
            "home" => log.record(&Front::Home),
            "touch" => log.is_touched(),
            "gap" => log.misses_a_beat(),
            _ => {
                log.protect_apps(std::sync::Arc::new([OTHER.into()]));
                log.process_state(other(), 2, false);
            }
        }
        // What came later does not change what was told of the first.
        log.record(&expected_front(&expect));
        let (broken, _) = events.broken_by(&log.revision(), &expect).expect(case);
        assert_eq!((broken.why, broken.how), (why, how), "{case}");
        assert_eq!(broken.settled, Some(settled), "{case}");
        assert!(broken.at.is_some_and(|at| at >= before), "{case}");
        assert!(!format!("{broken:?}").contains("private"), "{case}");
    }
}

#[test]
fn a_late_departure_of_the_origin_is_only_covered_until_selection() {
    use crate::control::FrontLog;
    let target = Front::App("example.target".into());
    let expect = Expect::App("example.target".into());
    for origin in [
        Front::Home,
        Front::App("example.previous".into()),
        target.clone(),
    ] {
        let log = FrontLog::default();
        log.record(&origin);
        let mut events = TapEvents::before_launch(Some(&log.revision()), Some(origin.clone()));
        log.arrived(&target);
        log.record(&target);
        log.reconciled();
        assert_eq!(events.opening(Some(&log.revision()), &expect), Ok(false));
        log.background(origin.clone(), 4, false);
        assert_eq!(
            events.clone().update(Some(&log.revision())),
            Err(Reason::Interrupted)
        );
        assert_eq!(
            events.opening(Some(&log.revision()), &expect).is_ok(),
            origin != target
        );
        if origin != target {
            log.arrived(&origin);
            log.arrived(&target);
            assert_eq!(
                events.opening(Some(&log.revision()), &expect),
                Err(Reason::Interrupted)
            );
        }
    }
}

#[test]
fn a_fresh_list_can_reveal_a_return_to_the_provisional_launch_origin() {
    use crate::control::FrontLog;
    let target = Front::App("example.target".into());
    let expect = Expect::App("example.target".into());
    for origin in [Front::Home, Front::App("example.previous".into())] {
        let log = FrontLog::default();
        let mut events = TapEvents::before_launch(None, Some(origin.clone()));
        log.arrived(&origin);
        log.observe(&origin, crate::control::Publication::Provisional);
        log.answered(Some(&target));
        // The direct answer did not publish anything. A new list that
        // repeats the provisional screen still contradicts that answer.
        log.record(&origin);
        log.reconciled();
        log.arrived(&target);
        log.record(&target);
        log.reconciled();
        assert_eq!(
            events.opening(Some(&log.revision()), &expect),
            Err(Reason::Interrupted),
            "{origin:?}"
        );
    }
}

#[test]
fn only_the_screen_seen_before_launch_can_precede_the_target() {
    use crate::control::FrontLog;
    let target = Front::App("example.target".into());
    let expect = Expect::App("example.target".into());
    for origin in [Front::Home, Front::App("example.previous".into())] {
        for case in [
            "initial",
            "other first",
            "after target",
            "touch",
            "gap",
            "unknown",
        ] {
            let log = FrontLog::default();
            let mut events = TapEvents::before_launch(None, Some(origin.clone()));
            match case {
                "other first" => log.record(&Front::App("example.other".into())),
                "after target" => log.answered(Some(&target)),
                "touch" => log.changed(true),
                "gap" => log.gap(),
                "unknown" => log.answered(None),
                _ => {}
            }
            // A notification, the first publication and the direct launch
            // answer can all arrive before the worker inspects the log.
            log.arrived(&origin);
            log.record(&origin);
            log.answered(Some(&target));
            log.arrived(&target);
            log.record(&target);
            log.reconciled();
            assert_eq!(
                events.opening(Some(&log.revision()), &expect).is_ok(),
                case == "initial",
                "{origin:?} {case}"
            );
        }
    }
}

#[test]
fn an_app_transition_needs_a_known_start_and_no_intervening_return() {
    use crate::control::FrontLog;
    let previous = Front::App("example.previous".into());
    let target = Front::App("example.target".into());
    let expect = Expect::App("example.target".into());
    for case in ["known", "unseen", "returned", "other"] {
        let log = FrontLog::default();
        if case != "unseen" {
            log.record(&previous);
        }
        let mut events = TapEvents::new(Some(&log.revision()), true);
        if case == "unseen" {
            // A first publication has no change counter of its own.
            log.record(&previous);
        }
        log.answered(Some(&target));
        match case {
            "returned" => log.answered(Some(&previous)),
            "other" => log.answered(Some(&Front::App("example.other".into()))),
            _ => {}
        }
        log.arrived(&target);
        log.record(&target);
        log.reconciled();
        assert_eq!(
            events.opening(Some(&log.revision()), &expect).is_ok(),
            case == "known",
            "{case}"
        );
    }
}

#[test]
fn only_arrivals_of_the_opened_app_can_join_the_initial_scan() {
    use crate::control::FrontLog;
    let app = Front::App("example.calculator".into());
    let expect = Expect::App("example.calculator".into());
    for case in [
        "initial",
        "touch",
        "other",
        "gap",
        "lock",
        "home",
        "unidentified",
    ] {
        let log = FrontLog::default();
        let mut events = TapEvents::new(None, true);
        // The first direct answer precedes the listener's first list.
        log.answered(Some(&app));
        assert_eq!(events.opening(Some(&log.revision()), &expect), Ok(false));
        log.answered(Some(&app));
        assert_eq!(events.update(Some(&log.revision())), Ok(()));
        match case {
            "touch" => log.changed(true),
            "other" => log.answered(Some(&Front::App("other".into()))),
            "gap" => log.gap(),
            "lock" => log.answered(Some(&Front::Locked)),
            "home" => log.answered(Some(&Front::Home)),
            "unidentified" => log.answered(None),
            _ => {}
        }
        log.arrived(&app);
        log.record(&app);
        log.reconciled();
        assert_eq!(
            events.opening(Some(&log.revision()), &expect).is_ok(),
            case == "initial",
            "{case}"
        );
        // Once the row is fixed even another arrival of this app vetoes it.
        log.arrived(&app);
        assert_eq!(
            events.update(Some(&log.revision())),
            Err(Reason::Interrupted)
        );
    }
}

#[test]
fn device560_only_an_unconfirmed_first_home_list_can_join_the_retry() {
    use crate::control::FrontLog;
    let expect = Expect::App(crate::elements::CALCULATOR.into());
    let target = expected_front(&expect);
    for case in [
        "lag",
        "settled",
        "notification",
        "departure",
        "touch",
        "lock",
        "other",
        "gap",
        "replacement",
    ] {
        let mut log = FrontLog::default();
        log.record(&Front::Home);
        log.reconciled();
        let mut events = TapEvents::before_launch(Some(&log.revision()), Some(Front::Home));
        log.app_state(target.clone(), true, false);
        log.record_cached(&target);
        assert!(events.saw_arrival(&log.revision(), &expect));
        match case {
            "settled" => {
                log.reconciled();
                log.app_state(target.clone(), true, false);
            }
            "notification" => log.app_state(Front::Home, true, false),
            "departure" => log.app_state(target.clone(), false, false),
            "touch" => log.interrupted(crate::control::Interruption::Touch),
            "lock" => log.record(&Front::Locked),
            "other" => log.record(&Front::App("other.app".into())),
            "gap" => log.gap(),
            "replacement" => log = FrontLog::default(),
            _ => (),
        }
        log.record(&Front::Home);
        log.reconciled();
        log.app_state(target.clone(), true, false);
        log.record_cached(&target);
        log.answered(Some(&Front::Home));
        let rev = log.revision();
        assert!(!events.saw_arrival(&rev, &expect));
        assert_eq!(events.retry_home(&rev, &expect), case == "lag", "{case}");
        log.answered(Some(&target));
        log.record(&target);
        log.reconciled();
        assert_eq!(
            events.opening(Some(&log.revision()), &expect).is_ok(),
            case == "lag",
            "{case}"
        );
    }
}

#[test]
fn device561_cached_home_requires_an_unconfirmed_calculator_and_a_new_arrival() {
    use crate::control::FrontLog;
    let expect = Expect::App(crate::elements::CALCULATOR.into());
    let target = expected_front(&expect);
    for case in [
        "launch",
        "settled",
        "notification",
        "other",
        "lock",
        "gap",
        "touch",
        "replacement",
    ] {
        let mut log = FrontLog::default();
        log.record(&Front::Home);
        log.reconciled();
        let mut events = TapEvents::before_launch(Some(&log.revision()), Some(Front::Home));
        log.app_state(target.clone(), true, false);
        log.record_cached(&target);
        if case == "settled" {
            log.reconciled();
        }
        log.app_state(target.clone(), false, false);
        log.record_cached(&Front::Home);
        log.app_state(target.clone(), false, false);
        match case {
            "notification" => log.app_state(Front::Home, true, false),
            "other" => log.record(&Front::App("other.app".into())),
            "lock" => log.record(&Front::Locked),
            "gap" => log.gap(),
            "touch" => log.interrupted(crate::control::Interruption::Touch),
            "replacement" => log = FrontLog::default(),
            _ => (),
        }
        log.answered(Some(&Front::Home));
        assert_eq!(
            events.retry_home(&log.revision(), &expect),
            case == "launch",
            "{case}"
        );
        assert!(!events.saw_arrival(&log.revision(), &expect));
        log.app_state(target.clone(), true, false);
        log.record(&target);
        log.reconciled();
        assert_eq!(
            events.saw_arrival(&log.revision(), &expect),
            case == "launch",
            "{case}"
        );
    }
}
