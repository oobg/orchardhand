//! Several steps in one request. The control module runs them, and before each one
//! the owner's rules are checked again.

use std::{collections::VecDeque, pin::Pin};

use super::*;
use crate::{
    cli::{
        checks::{STEPS, WITHIN},
        session::NO_APP,
        switcher::{Apart, Watch},
    },
    control::{Batch, Condition, Gate, Go, Next, Step, Unsure, screen::Selector},
    elements::{Kind as ElementKind, Wanted, WhyNot},
};

/// Each picture is a few megabytes.
const PICTURES: usize = 3;

pub const NOTHING: &str = "nothing in this batch does anything. Use iphone_screenshot to look";
pub const NO_CAPTURE: &str = "without `capture`, the number of your newest screenshot, a batch has to begin with a tap by \
     name or with opening an app, and cannot tap a point or scroll";

pub const TOO_MANY_CHECKS: &str = "steps were checked too often in the last 10 minutes, so nothing was checked. A run checks \
     everything itself";
const NOT_COMPARED: &str =
    "your screenshot is not the newest one any more, and only a run compares it with the screen";

const LOOK_BEFORE_TYPING: &str = "Do not type it again before you have looked at the screen";

/// One step of a batch.
#[derive(Clone, PartialEq)]
pub enum Move {
    Tap {
        at: Point,
        press: Press,
    },
    /// What has this name on the screen right before it.
    TapNamed {
        name: String,
        kind: Option<ElementKind>,
        press: Press,
    },
    Scroll(Direction),
    /// Into the field that the tap before it was on, or into the one with this name.
    Type {
        text: String,
        into: Option<Named>,
    },
    /// A bundle ID or the exact name of an installed app.
    Open(String),
    /// The same with a link, and only with a bundle ID.
    Follow(String, Given),
    Home,
    Back,
    /// Until this app is in front.
    WaitFor {
        app: String,
        at_most: Duration,
    },
    /// Until something like this is on the screen.
    WaitForNamed {
        wanted: Named,
        at_most: Duration,
    },
    Pause(Duration),
    /// For the agent to look at afterwards.
    Picture,
    /// In place of a step that cannot be understood. Only in a check, which knows why.
    Wrong,
    /// The `then` steps after this are only for when something like this is on the screen,
    /// and the `other` ones after those for when it is not.
    If {
        wanted: Named,
        at_most: Duration,
        then: usize,
        other: usize,
    },
    /// Again and again the `body` steps after this, until something like this is on the
    /// screen.
    Until {
        wanted: Named,
        at_most: Duration,
        times: u32,
        body: usize,
    },
}

impl std::fmt::Debug for Move {
    /// The text may be private, so it stays out of logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tap { at, press } => write!(f, "Tap({at:?}, {press:?})"),
            // The name comes from the screen.
            Self::TapNamed { press, .. } => write!(f, "TapNamed({press:?})"),
            Self::Scroll(direction) => write!(f, "Scroll({direction:?})"),
            Self::Type { text, .. } => write!(f, "Type({} characters)", text.chars().count()),
            Self::Open(app) => write!(f, "Open({app:?})"),
            Self::Follow(app, link) => write!(f, "Follow({app:?}, {link:?})"),
            Self::Home => write!(f, "Home"),
            Self::Back => write!(f, "Back"),
            Self::WaitFor { app, at_most } => write!(f, "WaitFor({app:?}, {at_most:?})"),
            // The name comes from the screen.
            Self::WaitForNamed { at_most, .. } => write!(f, "WaitForNamed({at_most:?})"),
            Self::Pause(time) => write!(f, "Pause({time:?})"),
            Self::Picture => write!(f, "Picture"),
            Self::Wrong => write!(f, "Wrong"),
            Self::If { then, other, .. } => write!(f, "If({then}, {other})"),
            Self::Until { times, body, .. } => write!(f, "Until({times}, {body})"),
        }
    }
}

impl Move {
    fn is_input(&self) -> bool {
        !matches!(
            self,
            Self::WaitFor { .. }
                | Self::WaitForNamed { .. }
                | Self::Pause(_)
                | Self::Picture
                | Self::If { .. }
                | Self::Until { .. }
        )
    }

    /// Whether it surely leaves the app switcher when it is done. iOS confirms that
    /// it opened an app, but not that it noticed the Home button. That only shows
    /// when an app was in front before.
    fn leaves(&self, before: &Front) -> bool {
        match self {
            Self::Open(_) | Self::Follow(..) | Self::Back => true,
            Self::Home => matches!(before, Front::App(_)),
            _ => false,
        }
    }

    /// Whether it only waits, so that the next one decides whether the screen fits.
    fn is_wait(&self) -> bool {
        matches!(
            self,
            Self::WaitFor { .. } | Self::WaitForNamed { .. } | Self::Pause(_)
        )
    }

    /// Whether the agent has to have seen where it goes.
    fn needs_look(&self) -> bool {
        let is_tap = matches!(self, Self::Tap { .. } | Self::TapNamed { .. });
        is_tap || matches!(self, Self::Scroll(_) | Self::Type { .. })
    }
}

/// How a batch ended.
#[derive(Debug, PartialEq)]
pub struct Batched {
    pub outcome: Outcome,
    /// How far it got, from the first step on.
    pub done: usize,
    /// The steps among them that a condition left out, counted from 0.
    pub left_out: Vec<usize>,
    /// How long each step took. `None` when it did not begin or did not end.
    pub took: Vec<Option<Duration>>,
    /// How many whole rounds each [`Move::Until`] had, if any, with its number from 0.
    pub rounds: Vec<(usize, u32)>,
    pub of: usize,
    /// `None` when all of them were done.
    pub stopped: Option<Stopped>,
    pub stopped_tap: Option<crate::control::StoppedTap>,
    pub detail: Option<String>,
    /// The steps that asked for a picture, counted from 0.
    pub pictures: Vec<(usize, Vec<u8>)>,
    /// The screen at the end.
    pub view: Option<Box<View>>,
    /// Instead of the picture.
    pub text: Option<Box<Text>>,
    /// The screen at the end is as it was before. Only when all steps were done.
    pub unchanged: Option<Unchanged>,
    /// It was stopped or refused because the owner has taken control.
    pub taken_over: bool,
}

/// The step after the ones that were done.
#[derive(Debug, PartialEq)]
pub struct Stopped {
    /// Counted from 0. A step that is refused before the first one goes out need not be
    /// the one after those that were done.
    pub step: usize,
    pub outcome: Outcome,
    /// Taps after it that may have reached the iPhone too.
    pub more: usize,
    pub why: String,
}

impl Batched {
    /// The final view was optional. If requested, it must still show this app.
    pub(super) fn shows_result(&self, then: &Then, app: &str) -> bool {
        match then {
            Then::Nothing => true,
            Then::Picture => self
                .view
                .as_ref()
                .is_some_and(|view| !view.png.is_empty() && view.app.as_deref() == Some(app)),
            Then::Text => self.text.as_ref().is_some_and(|text| {
                text.is_complete && !text.text.trim().is_empty() && text.app.as_deref() == Some(app)
            }),
            // A choice list is deliberately only part of the screen.
            Then::Choices(_) => false,
        }
    }

    pub fn failed(of: usize, sent: bool, why: String) -> Self {
        let outcome = if sent {
            Outcome::Unknown
        } else {
            Outcome::NotSent
        };
        Self {
            outcome,
            done: 0,
            left_out: Vec::new(),
            took: Vec::new(),
            rounds: Vec::new(),
            of,
            stopped: Some(Stopped {
                step: 0,
                outcome,
                more: 0,
                why,
            }),
            stopped_tap: None,
            detail: None,
            pictures: Vec::new(),
            view: None,
            text: None,
            unchanged: None,
            taken_over: false,
        }
    }

    /// How many steps were really done.
    pub fn acted(&self) -> usize {
        self.done.saturating_sub(self.left_out.len())
    }

    pub fn log(&self) -> String {
        match self.outcome {
            Outcome::NotSent => "not_sent".into(),
            Outcome::Sent => format!("sent {} of {}", self.acted(), self.of),
            Outcome::Unknown => format!("unknown after {} of {}", self.acted(), self.of),
        }
    }
}

/// What a check of a batch found. Nothing was sent. All steps are counted from 0.
#[derive(Debug, PartialEq)]
pub struct Checked {
    /// One for each step that has any, in order.
    pub problems: Vec<(usize, String)>,
    /// What only a run can tell, in order.
    pub not_checked: Vec<(usize, &'static str)>,
    /// The check itself was refused or ended early.
    pub is_cut: bool,
    pub taken_over: bool,
}

impl Checked {
    /// A run would not begin for this reason.
    pub fn failed(of: usize, why: String) -> Self {
        Self::cut(of, Vec::new(), why)
    }

    fn cut(of: usize, mut problems: Vec<(usize, String)>, why: String) -> Self {
        if problems.iter().all(|(step, _)| *step != 0) {
            problems.insert(0, (0, why));
        }
        let rest = (0..of).filter(|i| problems.iter().all(|(step, _)| step != i));
        Self {
            not_checked: rest.map(|i| (i, Unsure::NotLooked.as_str())).collect(),
            problems,
            is_cut: true,
            taken_over: false,
        }
    }

    pub fn log(&self) -> String {
        if self.is_cut { "failed" } else { "checked" }.into()
    }
}

/// When agents had something checked, so that none can try out one name after the other.
#[derive(Default)]
pub struct Checks(VecDeque<Check>);

struct Check {
    at: Instant,
    connection: String,
    /// Whether it counts for the limit of all agents together.
    is_shared: bool,
}

impl Checks {
    /// Counts one more in [`WITHIN`]. `false` when this agent had so many already, or all
    /// together three times as many. One that is not `is_shared` only counts for its agent.
    pub(super) fn count(&mut self, connection: &str, most: usize, is_shared: bool) -> bool {
        self.0.retain(|check| check.at.elapsed() < WITHIN);
        let own = self.0.iter().filter(|c| c.connection == connection).count();
        let all = self.0.iter().filter(|c| c.is_shared).count();
        let fits = own < most && (!is_shared || all < 3 * most);
        if fits {
            self.0.push_back(Check {
                at: Instant::now(),
                connection: connection.to_owned(),
                is_shared,
            });
        }
        fits
    }
}

/// What to do with a problem that is known before anything is sent.
enum Problems {
    /// A run ends with it.
    First,
    /// A check goes on to find the others.
    All(Vec<(usize, String)>),
}

impl Problems {
    fn add(&mut self, step: usize, why: String) -> Result<(), String> {
        let Self::All(all) = self else {
            return Err(why);
        };
        if all.iter().all(|(at, _)| *at != step) {
            all.push((step, why));
        }
        Ok(())
    }
}

/// A batch that could begin now.
struct Ready {
    batch: Batch,
    /// Why a step with a name found nothing.
    whys: Vec<Option<WhyNot>>,
    front: Front,
    /// The agent's picture is still the newest one, or it named none.
    is_compared: bool,
}

/// `again`: something was done in an earlier round.
fn overall(
    steps: &[Move],
    done: usize,
    (left_out, again): (&[usize], bool),
    stopped: Option<&Stopped>,
) -> Outcome {
    let mut done = steps.iter().take(done).enumerate();
    let has_sent = again || done.any(|(i, step)| step.is_input() && !left_out.contains(&i));
    match stopped.map(|s| s.outcome) {
        Some(Outcome::Unknown) => Outcome::Unknown,
        None | Some(Outcome::NotSent) if !has_sent => Outcome::NotSent,
        _ => Outcome::Sent,
    }
}

#[derive(Default)]
struct Counts {
    begun: usize,
    done: usize,
    left_out: Vec<usize>,
    /// Only completed rounds. The interrupted round contributes no count.
    rounds: Vec<(usize, u32)>,
    last_sent_tap: Option<usize>,
    /// How the step ended that was not done.
    failed: Option<Outcome>,
    /// When each step began that has not ended, and how long it took.
    times: Vec<(Option<Instant>, Option<Duration>)>,
}

impl Counts {
    fn completed(&mut self, step: usize, rounds: u32) {
        match self.rounds.last_mut() {
            Some((at, count)) if *at == step => *count = rounds,
            _ => self.rounds.push((step, rounds)),
        }
        self.done = step;
        self.begun = step;
        self.left_out.retain(|&i| i < step);
        self.failed = None;
        self.last_sent_tap = None;
    }

    fn time(&mut self, step: usize) -> &mut (Option<Instant>, Option<Duration>) {
        if self.times.len() <= step {
            self.times.resize(step + 1, (None, None));
        }
        &mut self.times[step]
    }
}

/// How far a batch got, also when nobody waits for its report any more.
#[derive(Clone, Default)]
pub struct Progress(Arc<Mutex<Counts>>);

impl Progress {
    fn counts(&self) -> MutexGuard<'_, Counts> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How long each of so many steps took. `None` when it did not begin or did not end.
    fn took(&self, steps: usize) -> Vec<Option<Duration>> {
        let mut counts = self.counts();
        (0..steps).map(|step| counts.time(step).1).collect()
    }

    /// The answer when the server ended the batch.
    pub fn cut(&self, steps: &[Move], why: String) -> Batched {
        // Take one snapshot even if the original request is still winding down.
        let counts = self.counts();
        let took = (0..steps.len())
            .map(|i| counts.times.get(i).and_then(|time| time.1))
            .collect();
        let (done, begun) = (counts.done, counts.begun);
        let open = steps.get(done..begun).unwrap_or_default();
        let outcome = counts.failed.unwrap_or(if open.iter().any(Move::is_input) {
            Outcome::Unknown
        } else {
            Outcome::NotSent
        });
        let stopped = Stopped {
            step: done,
            outcome,
            more: open.len().saturating_sub(1),
            why: why.clone(),
        };
        let stopped_tap = if outcome == Outcome::Unknown
            && matches!(
                steps.get(done),
                Some(Move::Tap { .. } | Move::TapNamed { .. })
            ) {
            Some(crate::control::StoppedTap {
                // A later complete tap in the same quick row also proves this one.
                sent: counts
                    .last_sent_tap
                    .is_some_and(|step| step >= done && step < begun),
                screen: None,
            })
        } else {
            None
        };
        Batched {
            outcome: overall(
                steps,
                done,
                (&counts.left_out, !counts.rounds.is_empty()),
                Some(&stopped),
            ),
            rounds: counts.rounds.clone(),
            stopped_tap,
            done,
            left_out: counts.left_out.clone(),
            took,
            stopped: Some(stopped),
            ..Batched::failed(steps.len(), false, why)
        }
    }
}

/// Asks for the owner's permission before every step.
struct Guard {
    access: Arc<dyn Access>,
    caller: Caller,
    /// How often the owner had taken control when the batch was asked for.
    takes: u64,
    progress: Progress,
    /// `None` for a check, which presses no button.
    watch: Option<Watch>,
}

impl std::fmt::Debug for Guard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Guard")
    }
}

impl Guard {
    fn check(&self, next: &Next<'_>) -> Result<(), String> {
        check_allowed(&*self.access, &self.caller, Need::Act, self.takes)?;
        let looks = matches!(
            next.action,
            Step::Capture
                | Step::TapRead { .. }
                | Step::Type { into: Some(_), .. }
                | Step::Wait(Condition::Read(_), _)
                | Step::If { .. }
                | Step::Until { .. }
        );
        if looks {
            self.access.permit(&self.caller, Need::Look)?;
        }
        if let Some(Expect::App(app)) = next.app {
            check_protected(&*self.access, std::slice::from_ref(app))?;
        }
        match next.action {
            Step::Open(launch) => self.last(launch),
            _ => Ok(()),
        }
    }
}

impl Gate for Guard {
    fn before<'a>(
        &'a self,
        next: Next<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        self.progress.counts().time(next.step).0 = Some(Instant::now());
        Box::pin(async move {
            if let Some(watch) = &self.watch {
                Apart::before(watch, next.action).await;
            }
            self.check(&next)?;
            let mut counts = self.progress.counts();
            counts.begun = next.step + 1;
            Ok(())
        })
    }

    /// The user may have taken the link back since the batch began.
    fn last(&self, launch: &Launch) -> Result<(), String> {
        let Some(link) = &launch.link else {
            return Ok(());
        };
        check_link(&*self.access, &launch.app, link).map(|_| ())
    }

    fn round_completed(&self, step: usize, rounds: u32) {
        self.progress.counts().completed(step, rounds);
    }

    fn tap_sent(&self, step: usize) {
        self.progress.counts().last_sent_tap = Some(step);
    }

    fn after(&self, step: usize, report: &Report) {
        let mut counts = self.progress.counts();
        let time = counts.time(step);
        if let Some(began) = time.0.take() {
            // All rounds of a step that came again.
            *time.1.get_or_insert_default() += began.elapsed();
        }
        let is_done = report.outcome != Outcome::Unknown
            && matches!(
                report.reason,
                None | Some(
                    Reason::AppNotChecked | Reason::Restyled | Reason::TextAdded | Reason::LeftOut
                )
            );
        if report.reason == Some(Reason::LeftOut) {
            counts.left_out.push(step);
        }
        if is_done {
            counts.done = counts.done.max(step + 1);
        } else {
            // The first one decides, not a later tap.
            counts.failed.get_or_insert(report.outcome);
        }
    }
}

/// Whether nothing in it is at a point, and the text of the screen or the app that it opens
/// says whether the first step fits. Then nobody needs a picture, as for `ohand run`.
fn is_by_name(steps: &[Move]) -> bool {
    let first = steps.iter().find(|step| !step.is_wait());
    let fits = |step: &Move| {
        let leaves = matches!(step, Move::Home | Move::Back);
        leaves
            || matches!(
                step,
                Move::TapNamed { .. } | Move::Open(_) | Move::Follow(..)
            )
    };
    let is_blind = |step: &Move| matches!(step, Move::Tap { .. } | Move::Scroll(_));
    first.is_some_and(fits) && !steps.iter().any(is_blind)
}

/// For a check, in place of a step that has a problem already, so that the steps after it
/// are not blamed for it.
fn stand_in(step: &Move) -> Step {
    match step {
        Move::Open(_) | Move::Follow(..) => Step::Open(Launch {
            app: NO_APP.into(),
            ..Launch::default()
        }),
        _ => Step::Tap {
            target: Target::Element(Selector::name("-")),
            press: Press::Once,
        },
    }
}

impl Hands<'_> {
    /// Everything that can be told before the first step. A run and a check begin with it.
    async fn ready(
        &mut self,
        run: &Run<'_>,
        reply: &Reply,
        (steps, capture, then): (&[Move], Option<u64>, &Then),
        problems: &mut Problems,
    ) -> Result<Ready, String> {
        let is_check = matches!(problems, Problems::All(_));
        let show = *then == Then::Picture;
        let leaves = matches!(steps, [Move::Home | Move::Back]);
        let must_look = self.must_look.contains(&run.caller.connection);
        if must_look && !leaves {
            return Err(LEFT.into());
        }
        // What is missing could be in a step that nobody understands.
        let is_clear = !steps.contains(&Move::Wrong);
        if is_clear && !steps.iter().any(Move::is_input) {
            problems.add(0, NOTHING.into())?;
        }
        let pictures = steps.iter().filter(|s| **s == Move::Picture).count();
        if pictures > PICTURES {
            let why = format!("a batch can take at most {PICTURES} pictures");
            problems.add(0, why)?;
        }
        let is_named = |s: &Move| {
            matches!(
                s,
                Move::TapNamed { .. }
                    | Move::Type { into: Some(_), .. }
                    | Move::WaitForNamed { .. }
                    | Move::If { .. }
                    | Move::Until { .. }
            )
        };
        // Whether there is such a name says what is on the screen.
        if pictures > 0 || steps.iter().any(is_named) {
            self.access.permit(run.caller, Need::Look)?;
        }
        let needs_look = steps.iter().any(Move::needs_look);
        if is_clear && capture.is_none() && needs_look && !is_by_name(steps) {
            problems.add(0, NO_CAPTURE.into())?;
        }
        // From here on, protecting another app ends the batch.
        let keep_out = self.access.protected()?;
        *run.keep_out.borrow_mut() = Some(keep_out.clone());
        let looks = |s: &Move| {
            let reads = matches!(
                s,
                Move::WaitForNamed { .. } | Move::If { .. } | Move::Until { .. }
            );
            s.needs_look() || reads || *s == Move::Picture
        };
        // Only a tap or scroll checks that the right app is in front before anything
        // happens.
        let named = capture.filter(|_| steps.first().is_some_and(Move::needs_look));
        let (front, in_guided) = match leaves {
            true => self.front_to_leave(run).await?,
            false => (self.front_for(run, named).await?, false),
        };
        // Nobody can look at an app that may only be opened.
        if must_look && !in_guided {
            return Err(LEFT.into());
        }
        // The control module does not know that it may be open, and its cards stay on
        // the screen for a moment after an app was opened.
        let in_switcher = self.may_be_in_switcher();
        if in_switcher && steps.iter().any(looks) {
            return Err(SWITCHER.into());
        }
        let expect = match &front {
            Front::Locked => return Err(LOCKED.into()),
            Front::App(id) => {
                self.live.aim(run.input, id);
                Expect::App(id.clone())
            }
            _ => Expect::Home,
        };
        let mut plan = Vec::with_capacity(steps.len());
        let mut whys = Vec::with_capacity(steps.len());
        for (i, step) in steps.iter().enumerate() {
            let (mut step, why) = match self.plan(run, step).await {
                Ok(planned) => planned,
                Err(why) => {
                    problems.add(i, why)?;
                    (stand_in(step), None)
                }
            };
            if let Step::Open(app) = &mut step {
                app.ready = *then != Then::Nothing || i + 1 < steps.len();
            }
            plan.push(step);
            whys.push(why);
        }
        let mut is_compared = true;
        let seen = match capture {
            Some(number) if is_check => {
                let shot = self.own_picture(run, number, &front)?;
                // A run would take a new one now.
                is_compared = *self.latest == Some(shot);
                is_compared.then_some(shot)
            }
            Some(number) => Some(self.seen(run, number, &front).await?),
            // Nobody can look before something was opened.
            None if in_guided || in_switcher => None,
            None => {
                self.check_looked(run)?;
                None
            }
        };
        if reply.is_closed() {
            return Err("the agent left".into());
        }
        check_allowed(&**self.access, run.caller, Need::Act, run.takes)?;
        let halt = self.halting.begin(self.locks);
        let batch = Batch {
            expect: (!in_guided).then_some(expect),
            seen,
            keep_out,
            halt,
            gate: Some(Arc::new(Guard {
                access: self.access.clone(),
                caller: run.caller.clone(),
                takes: run.takes,
                progress: run.progress.clone(),
                watch: (!is_check).then(|| self.switcher.memory.watch.clone()),
            })),
            show: show && !in_switcher,
            // The limit of this server, which is for agents.
            time: None,
            steps: plan,
        };
        Ok(Ready {
            batch,
            whys,
            front,
            is_compared,
        })
    }

    fn count_check(&mut self, run: &Run<'_>) -> Result<(), String> {
        if self.checks.count(&run.caller.connection, STEPS, true) {
            Ok(())
        } else {
            Err(TOO_MANY_CHECKS.into())
        }
    }

    /// The same report and limit as for steps, without asking for the screen.
    pub(super) fn check_open(
        &mut self,
        run: &Run<'_>,
        app: &str,
        link: Option<&Given>,
    ) -> Result<Checked, String> {
        self.count_check(run)?;
        let result = match link {
            Some(link) => check_link(&**self.access, app, &link.0).map(|_| rules::LINK_UNCHECKED),
            None => rules::check_guide(app, self.access.may_open(app)?).map_err(|why| why.message),
        };
        let (problems, not_checked) = match result {
            Ok(reason) => (vec![], vec![(0, reason)]),
            Err(why) => (vec![(0, why)], vec![]),
        };
        Ok(Checked {
            problems,
            not_checked,
            is_cut: false,
            taken_over: false,
        })
    }

    /// Does the checks of [`Self::batch`] and sends nothing. The answer is no permission: a
    /// run checks everything again.
    pub(super) async fn check(
        &mut self,
        run: &Run<'_>,
        reply: &Reply,
        (steps, wrong, capture): (&[Move], &[(usize, String)], Option<u64>),
    ) -> Result<Checked, String> {
        // Before anything is looked up, so that every try counts.
        self.count_check(run)?;
        let mut problems = Problems::All(wrong.to_vec());
        let what = (steps, capture, &Then::Nothing);
        let ready = self.ready(run, reply, what, &mut problems).await;
        let Problems::All(mut problems) = problems else {
            return Err("nothing was checked".into());
        };
        let ready = match ready {
            Ok(ready) => ready,
            Err(why) => return Ok(Checked::cut(steps.len(), problems, why)),
        };
        // A run would end before it looks.
        let looks = problems.is_empty() && ready.is_compared;
        let control = self.asking(run, self.phone);
        let report = match control.check_batch(ready.batch, looks).await {
            Ok(report) => report,
            Err(Reason::Halted) if self.halting.is_for_lock() => return Err(SCREEN_OFF.into()),
            Err(reason) => return Err(self.explain(&reason)),
        };
        for (i, reason) in &report.problems {
            if problems.iter().any(|(at, _)| at == i) {
                continue;
            }
            let why = ready.whys.get(*i).and_then(Option::as_ref);
            let unclear = self.unclear_name(run, why, Some(reason)).await;
            let why = self.why_stopped(steps.get(*i), Some(reason), unclear);
            problems.push((*i, why));
        }
        problems.sort_by_key(|(at, _)| *at);
        let is_known = |i: usize| problems.iter().any(|(at, _)| *at == i);
        let not_checked = report.unsure.iter().filter(|(i, _)| !is_known(*i));
        let not_checked = not_checked.map(|(i, why)| match why {
            Unsure::NotLooked if problems.is_empty() => (*i, NOT_COMPARED),
            why => (*i, why.as_str()),
        });
        Ok(Checked {
            not_checked: not_checked.collect(),
            problems,
            is_cut: false,
            taken_over: false,
        })
    }

    /// Why a step with a name found nothing, if that is why it ended. The inner error says why
    /// the agent may not know.
    async fn unclear_name(
        &mut self,
        run: &Run<'_>,
        why: Option<&WhyNot>,
        reason: Option<&Reason>,
    ) -> Option<Result<String, String>> {
        let is_unclear = matches!(reason, Some(Reason::NotPicked(_)));
        let unclear = why?.take().filter(|_| is_unclear)?;
        // Another app could have come to the front, or the owner changed the rules.
        Some(match self.access.permit(run.caller, Need::Look) {
            Ok(()) => self.front(run).await.map(|_| unclear.in_batch()),
            Err(why) => Err(why),
        })
    }

    fn why_stopped(
        &self,
        step: Option<&Move>,
        reason: Option<&Reason>,
        unclear: Option<Result<String, String>>,
    ) -> String {
        let is_wait = matches!(
            step,
            Some(Move::WaitForNamed { .. } | Move::If { .. } | Move::Until { .. })
        );
        match reason {
            None => "nobody could check this step".into(),
            Some(Reason::Halted) if self.halting.is_for_lock() => SCREEN_OFF.into(),
            Some(reason) => match unclear {
                Some(Ok(why)) if is_wait => format!("it did not come up: {why}"),
                Some(Err(why)) if is_wait => why,
                None => self.explain(reason),
                Some(Ok(why)) => format!("{NOT_ONE}: {why}"),
                Some(Err(why)) => format!("nothing was tapped: {why}"),
            },
        }
    }

    pub(super) async fn batch(
        &mut self,
        run: &Run<'_>,
        reply: &Reply,
        (steps, capture, then): (&[Move], Option<u64>, &Then),
    ) -> Result<Batched, String> {
        let what = (steps, capture, then);
        let ready = self.ready(run, reply, what, &mut Problems::First).await?;
        let Ready {
            batch, whys, front, ..
        } = ready;
        let show = *then == Then::Picture;
        let halt = batch.halt.clone();
        let task = self
            .tasks
            .begin(&**self.access, run.caller, run.takes, &front);
        let grants = self.guiding.end();
        run.give(&**self.access);
        if self.switcher.is_open() {
            self.switcher.begins();
        }
        let mut report = {
            let control = self.asking(run, self.phone);
            let mut running = std::pin::pin!(control.batch(batch));
            let mut left = false;
            loop {
                tokio::select! {
                    biased;
                    report = &mut running => break report,
                    // Nobody would learn how the rest went.
                    () = sleep(WATCH), if !left => if reply.is_closed() {
                        halt.stop();
                        left = true;
                    },
                }
            }
        };
        let stopped = report.stopped.as_ref();
        let last = stopped.map_or(Outcome::Sent, |s| s.report.outcome);
        run.ended.set(Some(last));
        if last == Outcome::NotSent {
            self.guiding.go_on(grants);
        }
        let instead = stopped.and_then(|s| s.report.reason.as_ref()?.front());
        if let Some(front) = instead {
            self.guiding.saw(front);
        }
        task.note(|trail| learn::batch_ended(trail, steps, &report, last));
        if run.stopping.get() {
            return Err("it was stopped".into());
        }
        // The report of a quick tap does not say if its finger was lifted.
        if stopped.is_some_and(|s| s.report.outcome == Outcome::Unknown) && !stop(self.phone).await
        {
            run.held.set(true);
        }
        let is_locking = self.halting.is_for_lock();
        let unclear = match stopped {
            Some(s) => {
                let why = whys.get(s.step).and_then(Option::as_ref);
                self.unclear_name(run, why, s.report.reason.as_ref()).await
            }
            None => None,
        };
        let stopped = stopped.map(|s| Stopped {
            step: s.step,
            outcome: s.report.outcome,
            more: s.more_sent,
            why: {
                let reason = s.report.reason.as_ref();
                let mut why = self.why_stopped(steps.get(s.step), reason, unclear);
                let is_text = matches!(steps.get(s.step), Some(Move::Type { .. }));
                let went_out = is_text && s.report.outcome != Outcome::NotSent;
                let look = went_out.then_some(LOOK_BEFORE_TYPING);
                for left in s.report.left_behind().chain(look) {
                    why = format!("{why}. {left}");
                }
                why
            },
        });
        let done = report.done.len();
        let steps_done = report.done.iter().enumerate();
        let left_out: Vec<_> = steps_done
            .filter(|(_, step)| step.reason == Some(Reason::LeftOut))
            .map(|(i, _)| i)
            .collect();
        let mut batched = Batched {
            outcome: overall(
                steps,
                done,
                (&left_out, !report.rounds.is_empty()),
                stopped.as_ref(),
            ),
            done,
            left_out,
            took: run.progress.took(steps.len()),
            rounds: std::mem::take(&mut report.rounds),
            of: steps.len(),
            stopped,
            stopped_tap: report.stopped_tap.take(),
            detail: match (run.held.get(), report.added_to()) {
                (true, _) => Some(HELD.to_owned()),
                (false, Some(step)) => Some(format!("Step {}: {}", step + 1, Reason::TextAdded)),
                (false, None) => None,
            },
            pictures: Vec::new(),
            view: None,
            text: None,
            unchanged: None,
            taken_over: false,
        };
        // Other steps, such as opening an app that is there already, may change nothing.
        let mut done = steps.iter().take(batched.done).enumerate();
        let has_acted = done.any(|(i, step)| step.needs_look() && !batched.left_out.contains(&i));
        if batched.stopped.is_none() && has_acted {
            let look = self.looks.get(&run.caller.connection);
            let mut look = look.copied().unwrap_or_default();
            if steps.iter().any(|step| matches!(step, Move::Type { .. })) {
                // What is in most fields is withheld, so a text says the same then.
                look.text = None;
            }
            run.before.set(look);
        }
        if batched.outcome != Outcome::NotSent {
            self.captures.clear();
            self.looks.clear();
        }
        let left = |(step, report): (&Move, &Report)| {
            step.leaves(&front) && report.outcome == Outcome::Sent && report.reason.is_none()
        };
        if steps.iter().zip(&report.done).any(left) {
            let named = report.done.iter().rev().find_map(|r| r.front.as_ref());
            self.leave_switcher(report.front.as_ref().or(named)).await;
        }
        // Also when nothing had to be done.
        let is_worth_a_look = batched.outcome != Outcome::NotSent || batched.stopped.is_none();
        let may_look = self.access.permit(run.caller, Need::Look).is_ok();
        if let Some(tap) = &mut batched.stopped_tap
            && (!may_look || is_locking || self.may_be_in_switcher())
        {
            tap.screen = None;
        }
        for (i, step) in report.done.iter_mut().enumerate() {
            if steps.get(i) == Some(&Move::Picture)
                && let Some(shot) = step.capture.take()
            {
                *self.latest = Some(shot.id);
                // The batch was sent, so only the picture is missing when nobody can tell.
                if may_look && self.may_show(step.front.as_ref()).unwrap_or(false) {
                    batched.pictures.push((i, shot.png));
                }
            }
        }
        let shot = report.capture.take();
        if let Some(shot) = &shot {
            *self.latest = Some(shot.id);
        }
        if show && may_look && !is_locking && is_worth_a_look {
            let at = Instant::now();
            let view = match (shot, report.front.take()) {
                // With a reading, the front could be from another moment.
                (Some(shot), Some(front))
                    if report.screen.is_none() && !self.switcher.is_open() =>
                {
                    self.view_checked(run, front, shot, at)
                }
                (Some(shot), Some(front)) => self.view(run, front, shot, at).await,
                _ => self.screenshot(run).await,
            };
            match view {
                Ok(view) => batched.view = Some(Box::new(view)),
                Err(why) => {
                    let before = batched.detail.take();
                    let before = before.map_or(String::new(), |d| format!("{d}. "));
                    batched.detail = Some(format!("{before}No picture: {why}"));
                }
            }
        }
        let goal = match then {
            Then::Text => None,
            Then::Choices(goal) => Some(goal.as_deref().unwrap_or_default()),
            Then::Picture | Then::Nothing => return Ok(batched),
        };
        if may_look && !is_locking && is_worth_a_look {
            match self.read_result(run, None, goal).await {
                Ok((text, is_same)) => {
                    batched.text = Some(Box::new(text));
                    let is_same = is_same == Some(true);
                    batched.unchanged = is_same.then_some(Unchanged::SameText);
                }
                Err(why) => {
                    let before = batched.detail.take();
                    let before = before.map_or(String::new(), |d| format!("{d}. "));
                    let what = if goal.is_some() { "list" } else { "text" };
                    batched.detail = Some(format!("{before}No {what}: {why}"));
                }
            }
        }
        Ok(batched)
    }

    /// Only what surely shows an app that is not protected.
    fn may_show(&self, front: Option<&Front>) -> Result<bool, String> {
        Ok(match front {
            Some(Front::App(app)) => !self.access.is_protected(app)?,
            Some(Front::Home) => true,
            _ => false,
        })
    }

    /// The second says why a step with a name found nothing.
    async fn plan(&mut self, run: &Run<'_>, step: &Move) -> Result<(Step, Option<WhyNot>), String> {
        let step = match step {
            Move::TapNamed { name, kind, press } => {
                let (pick, why) =
                    elements::picker_for_batch(Wanted::Named(Named::only(name.clone(), *kind)));
                let press = *press;
                return Ok((Step::TapRead { pick, press }, Some(why)));
            }
            Move::WaitForNamed { wanted, at_most } => {
                let (pick, why) = elements::shown_for_batch(wanted.clone());
                return Ok((Step::Wait(Condition::Read(pick), *at_most), Some(why)));
            }
            Move::If {
                wanted,
                at_most,
                then,
                other,
            } => {
                let (pick, why) = elements::shown_for_batch(wanted.clone());
                let step = Step::If {
                    pick,
                    time: *at_most,
                    then: *then,
                    other: *other,
                };
                return Ok((step, Some(why)));
            }
            Move::Until {
                wanted,
                at_most,
                times,
                body,
            } => {
                let (pick, why) = elements::shown_for_batch(wanted.clone());
                let step = Step::Until {
                    pick,
                    time: *at_most,
                    times: *times,
                    body: *body,
                };
                return Ok((step, Some(why)));
            }
            Move::Tap { at, press } => Step::Tap {
                target: Target::Point(*at),
                press: *press,
            },
            Move::Scroll(direction) => Step::Scroll {
                direction: *direction,
                until: None,
                max_steps: 1,
            },
            Move::Type { text, into } => Step::Type {
                text: text.clone(),
                field: Field::Focused,
                into: into.clone().map(elements::field_for_batch),
                clear: false,
                submit: false,
            },
            Move::Open(app) => Step::Open(Launch {
                app: self.app_to_use(run, app).await?,
                ..Launch::default()
            }),
            Move::Follow(app, link) => {
                let link = self.link_for(app, link)?;
                Step::Open(Launch {
                    app: self.app_to_use(run, app).await?,
                    link: Some(link),
                    ..Launch::default()
                })
            }
            Move::Home => Step::Go(Go::Home),
            Move::Back => Step::Go(Go::Back),
            Move::WaitFor { app, at_most } => {
                let app = self.app_to_use(run, app).await?;
                Step::Wait(Condition::Front(Expect::App(app)), *at_most)
            }
            Move::Pause(time) => Step::Pause(*time),
            Move::Picture => Step::Capture,
            Move::Wrong => stand_in(step),
        };
        Ok((step, None))
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[test]
    fn cutting_a_round_keeps_only_complete_taps_from_that_round() {
        let steps = [
            Move::Until {
                wanted: Named::only("End".into(), None),
                at_most: Duration::from_secs(5),
                times: 3,
                body: 1,
            },
            Move::TapNamed {
                name: "private label".into(),
                kind: None,
                press: Press::Once,
            },
            Move::Home,
        ];
        let progress = Progress::default();
        for rounds in [1, 2] {
            {
                let mut counts = progress.counts();
                counts.last_sent_tap = Some(1);
                counts.completed(0, rounds);
                counts.done = 1;
                counts.begun = 2;
            }
            for sent in [false, true] {
                if sent {
                    progress.counts().last_sent_tap = Some(1);
                }
                let cut = progress.cut(&steps, "stopped".into());
                assert_eq!(cut.outcome, Outcome::Unknown);
                assert_eq!(cut.rounds, [(0, rounds)]);
                let stopped = cut.stopped.unwrap();
                assert_eq!((stopped.step, stopped.more), (1, 0));
                let tap = cut.stopped_tap.unwrap();
                assert_eq!(tap.sent, sent);
                assert!(tap.screen.is_none());
                assert!(cut.view.is_none() && cut.text.is_none() && cut.pictures.is_empty());
            }
        }
    }
}
