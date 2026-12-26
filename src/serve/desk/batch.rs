//! Several steps in one request. The control module runs them, and before each one
//! the owner's rules are checked again.

use std::pin::Pin;

use super::*;
use crate::{
    cli::switcher::{Apart, Watch},
    control::{Batch, Condition, Gate, Go, Next, Step},
    elements::{Kind as ElementKind, Wanted, WhyNot},
};

/// Each picture is a few megabytes.
const PICTURES: usize = 3;

pub const NOTHING: &str = "nothing in this batch does anything. Use iphone_screenshot to look";
pub const NO_CAPTURE: &str = "without `capture`, the number of your newest screenshot, a batch has to begin with a tap by \
     name or with opening an app, and cannot tap a point or scroll";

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
    /// A step came again, so something was sent.
    again: bool,
    /// How the step ended that was not done.
    failed: Option<Outcome>,
    /// When each step began that has not ended, and how long it took.
    times: Vec<(Option<Instant>, Option<Duration>)>,
}

impl Counts {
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
        let took = self.took(steps.len());
        let counts = self.counts();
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
        Batched {
            outcome: overall(
                steps,
                done,
                (&counts.left_out, counts.again),
                Some(&stopped),
            ),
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
    watch: Watch,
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
            Apart::before(&self.watch, next.action).await;
            self.check(&next)?;
            let mut counts = self.progress.counts();
            if next.step < counts.done {
                counts.done = next.step;
                counts.again = true;
            }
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

impl Hands<'_> {
    pub(super) async fn batch(
        &mut self,
        run: &Run<'_>,
        reply: &Reply,
        (steps, capture, then): (&[Move], Option<u64>, &Then),
    ) -> Result<Batched, String> {
        let show = *then == Then::Picture;
        let leaves = matches!(steps, [Move::Home | Move::Back]);
        let must_look = self.must_look.contains(&run.caller.connection);
        if must_look && !leaves {
            return Err(LEFT.into());
        }
        if !steps.iter().any(Move::is_input) {
            return Err(NOTHING.into());
        }
        let pictures = steps.iter().filter(|s| **s == Move::Picture).count();
        if pictures > PICTURES {
            return Err(format!("a batch can take at most {PICTURES} pictures"));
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
        if capture.is_none() && steps.iter().any(Move::needs_look) && !is_by_name(steps) {
            return Err(NO_CAPTURE.into());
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
            let (mut step, why) = self.plan(run, step).await?;
            if let Step::Open(app) = &mut step {
                app.ready = *then != Then::Nothing || i + 1 < steps.len();
            }
            plan.push(step);
            whys.push(why);
        }
        let seen = match capture {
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
            halt: halt.clone(),
            gate: Some(Arc::new(Guard {
                access: self.access.clone(),
                caller: run.caller.clone(),
                takes: run.takes,
                progress: run.progress.clone(),
                watch: self.switcher.memory.watch.clone(),
            })),
            show: show && !in_switcher,
            // The limit of this server, which is for agents.
            time: None,
            steps: plan,
        };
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
        let unclear = stopped.and_then(|s| {
            let is_unclear = matches!(s.report.reason, Some(Reason::NotPicked(_)));
            whys.get(s.step)?.as_ref()?.take().filter(|_| is_unclear)
        });
        let unclear = match unclear {
            None => None,
            // Another app could have come to the front, or the owner changed the rules.
            Some(unclear) => Some(match self.access.permit(run.caller, Need::Look) {
                Ok(()) => self.front(run).await.map(|_| unclear.in_batch()),
                Err(why) => Err(why),
            }),
        };
        let stopped = stopped.map(|s| Stopped {
            step: s.step,
            outcome: s.report.outcome,
            more: s.more_sent,
            why: {
                let is_wait = matches!(
                    steps.get(s.step),
                    Some(Move::WaitForNamed { .. } | Move::If { .. } | Move::Until { .. })
                );
                let mut why = match &s.report.reason {
                    None => "nobody could check this step".into(),
                    Some(Reason::Halted) if is_locking => SCREEN_OFF.into(),
                    Some(reason) => match &unclear {
                        Some(Ok(why)) if is_wait => format!("it did not come up: {why}"),
                        Some(Err(why)) if is_wait => why.clone(),
                        None => self.explain(reason),
                        Some(Ok(why)) => format!("{NOT_ONE}: {why}"),
                        Some(Err(why)) => format!("nothing was tapped: {why}"),
                    },
                };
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
        };
        Ok((step, None))
    }
}
