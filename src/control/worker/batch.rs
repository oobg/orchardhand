//! Runs the steps of a [`Batch`] with the same rules as single requests.

use super::*;
use crate::control::{
    Batch, BatchReport, Condition, Gate, Go, Next, Step, Stopped, event::Evidence,
    tree::FocusedField,
};

/// What earlier steps leave for later ones.
pub(super) struct Run {
    pub expect: Option<Expect>,
    pub last: bool,
    /// The last step shows the screen to the caller.
    pub show: bool,
    /// Something was sent, so the screen may still be changing.
    pub sent: bool,
    /// The next input is a text for the field that this step gives the keyboard to.
    pub before_text: bool,
    /// Whether a keyboard was up when the caller looked, when a later tap leads to a text.
    /// After another app was opened, before the first input there.
    pub had_keys: Option<bool>,
    /// The field that such a tap was on.
    pub tapped: Option<FocusedField>,
}

impl Run {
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

impl<C: Connect> Worker<C> {
    pub(super) async fn batch(&mut self, mut batch: Batch, tx: oneshot::Sender<BatchReport>) {
        let time = batch.time.unwrap_or(self.limits.batch);
        self.deadline = Instant::now() + time;
        self.name(batch.seen);
        self.keep_out = std::mem::take(&mut batch.keep_out);
        self.halt = batch.halt.clone();
        let mut run = Run {
            expect: batch
                .expect
                .clone()
                .or_else(|| self.last_app.clone().map(Expect::App)),
            last: false,
            show: batch.show,
            sent: false,
            before_text: false,
            had_keys: None,
            tapped: None,
        };
        let mut report = BatchReport {
            input: self.tracks.batch.as_ref().map(|track| track.input),
            done: Vec::new(),
            stopped: None,
            change: Change::NotCompared,
            front: None,
            screen: None,
            capture: None,
        };
        if let Err((step, reason)) = self.check_steps(&batch.steps, time) {
            report.stopped = Some(Stopped {
                step,
                report: Report::new(Outcome::NotSent, Some(reason)),
                more_sent: 0,
            });
            let _ = tx.send(report);
            return;
        }
        let count = batch.steps.len();
        let mut i = 0;
        while i < count && report.stopped.is_none() {
            // Right after an app was opened, its keyboard may still be on the way.
            let may_look = run.had_keys.is_none() && (i == 0 || batch.steps[i].is_input());
            let looks_first = may_look && taps_a_field_later(&batch.steps[i..]);
            let quick = match looks_first {
                true => 0,
                false => self.quick_steps(&batch.steps[i..]),
            };
            if quick > 1 {
                run.last = i + quick == count;
                // Boxed, because the futures of all steps together are large.
                Box::pin(self.quick(&mut batch, (i, i + quick), &mut run, &mut report)).await;
                i = report.done.len();
                continue;
            }
            run.last = i + 1 == count;
            run.before_text = leads_to_text(&batch.steps[i + 1..]);
            let mut step = batch.steps[i].clone();
            self.start_input();
            self.track = self.tracks.steps.get(i).cloned().flatten();
            let result = Box::pin(async {
                if let Some(gate) = &batch.gate {
                    self.pass(gate.as_ref(), i, &mut step, &run).await?;
                }
                if looks_first {
                    run.had_keys = Some(self.sees_keys().await?);
                }
                self.step(step, &mut run).await
            })
            .await;
            let step = self.conclude(result);
            if let Some(gate) = &batch.gate {
                gate.after(i, &step);
            }
            run.sent |= self.touched;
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
        }
        self.end_tracks(&mut report, run.sent).await;
        if batch.show {
            self.show_now(&mut report, run.sent).await;
        } else {
            let last = match &report.stopped {
                Some(stopped) => Some(&stopped.report),
                None => report.done.last(),
            };
            let reason = |last: &Report| last.reason.as_ref().and_then(Reason::front).cloned();
            report.front = last.and_then(|last| last.front.clone().or_else(|| reason(last)));
        }
        self.touched = run.sent;
        let _ = tx.send(report);
    }

    /// Tell how the batch ended, and the taps that it did not finish.
    async fn end_tracks(&mut self, report: &mut BatchReport, sent: bool) {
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
            let last_up = self.last_up.filter(|at| *at <= up).unwrap_or(up);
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

    /// Whether the screen changed since the first tap, waiting for it if needed.
    async fn batch_change(&mut self) -> Change {
        let Some((mut changes, first, was_still)) = self.batch_watch.take() else {
            return Change::NotCompared;
        };
        let first = first + self.soonest();
        let last = self.last_down.borrow().unwrap_or(first);
        let left = (last + self.limits.change).saturating_duration_since(Instant::now());
        let over = over(self.turn.clone(), self.closing.clone());
        let change = changes.wait_for(|scene| scene.changed.is_some_and(|at| at >= first));
        tokio::select! {
            biased;
            () = over => Change::NotCompared,
            change = timeout(left, change) => match change {
                Ok(Ok(_)) => Change::Changed,
                Err(_) if was_still => Change::Same,
                _ => Change::NotCompared,
            },
        }
    }

    /// Find what can never work before anything is sent.
    fn check_steps(&self, steps: &[Step], most_time: Duration) -> Result<(), (usize, Reason)> {
        if steps.is_empty() || steps.len() > self.limits.batch_steps {
            let most = self.limits.batch_steps;
            let why = format!("a batch has between 1 and {most} steps");
            return Err((0, Reason::Invalid(why)));
        }
        let mut sent = false;
        let mut in_switcher = false;
        let mut last_input: Option<&Step> = None;
        let mut has_moved = false;
        let mut has_scrolled = false;
        for (i, step) in steps.iter().enumerate() {
            // A look during the batch does not count, because the caller has not
            // seen it. Leaving an app needs none.
            let is_harmless = match step {
                Step::Open(app) => !app.restarts(),
                step => matches!(step, Step::Go(_)) || !step.is_input(),
            };
            if self.look_after.is_some() && !is_harmless {
                return Err((i, Reason::LookFirst));
            }
            let leaves = matches!(step, Step::Open(_) | Step::Go(_));
            if in_switcher && !leaves {
                return Err((i, Reason::AppSwitcher));
            }
            in_switcher = matches!(step, Step::Go(Go::Recents));
            self.check_step(step, sent, most_time)
                .map_err(|reason| (i, reason))?;
            if leaves {
                (has_moved, has_scrolled) = (false, false);
            }
            let is_blind = is_point(step) || matches!(step, Step::Scroll { .. });
            if has_moved && is_blind {
                let why = "the keyboard has moved the screen since a text was typed; look again before the next tap or swipe";
                return Err((i, Reason::Invalid(why.into())));
            }
            // The keyboard may be the same after a swipe that moved the fields.
            if has_scrolled && is_point(step) && leads_to_text(&steps[i + 1..]) {
                let why = "a swipe moves the fields, so a point may be on another one after it; send the steps up to the swipe, look again, and then send the tap and the text";
                return Err((i, Reason::Invalid(why.into())));
            }
            has_scrolled |= matches!(step, Step::Scroll { .. });
            if is_for_focused(step) {
                has_moved = match last_input {
                    None => false,
                    Some(Step::Tap { .. }) => true,
                    Some(_) => {
                        let why =
                            "tap the field right before a text, unless the text is the first input";
                        return Err((i, Reason::Invalid(why.into())));
                    }
                };
            }
            if step.is_input() {
                sent = true;
                last_input = Some(step);
            }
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
            Step::Type { field, .. } => {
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
                    let planned = Planned::new(&request.text, Some(Layout::English))?;
                    typing::check_length(&planned.strokes, &self.limits, self.deadline)?;
                }
                Ok(())
            }
            Step::Scroll {
                until, max_steps, ..
            } => check_scroll(until.as_ref(), *max_steps),
            Step::Open(app) => self.allowed(&Front::App(app.app.clone())),
            Step::Go(_) => Ok(()),
            Step::Wait(condition, time) => {
                check_time(*time)?;
                self.check_condition(condition)
            }
            Step::Check(condition) => self.check_condition(condition),
            Step::Pause(time) => check_time(*time),
            Step::Capture => Ok(()),
        }
    }

    fn check_condition(&self, condition: &Condition) -> Result<(), Reason> {
        match condition {
            Condition::Front(Expect::App(app)) => self.allowed(&Front::App(app.clone())),
            Condition::Front(Expect::Home) => Ok(()),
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
                    // An element was just looked for, so it is where it is now.
                    let had_keys = run.had_keys.filter(|_| found.is_none());
                    run.tapped = Some(self.field_to_tap(point, run.sent, had_keys).await?);
                }
                let tap = Tap {
                    expect: Some(expect),
                    seen: None,
                    target,
                    press,
                    wait: Wait::Checked,
                };
                self.tap(tap, run.after(), found).await
            }
            Step::Type { field, .. } => {
                let expect = run.expect()?;
                if run.sent && field == Field::Read {
                    self.wait_for_keyboard(&expect).await?;
                }
                let tapped = run.tapped.take();
                let request = typing(&step, Some(expect.clone())).ok_or(Reason::NoField)?;
                let found = match field {
                    Field::Focused => Some(
                        self.find_field(&expect, &request.text, tapped.as_ref())
                            .await?,
                    ),
                    _ => None,
                };
                let result = self.type_text(request, After::Settled, found).await;
                self.release().await;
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
            Step::Open(app) => {
                run.had_keys = None;
                // Any app may be in front, but not the lock screen.
                let fallback = Expect::App(app.app.clone());
                let report = self.open(app).await?;
                run.expect = Some(match &report.front {
                    Some(Front::App(opened)) => Expect::App(opened.clone()),
                    _ => fallback,
                });
                Ok(report)
            }
            Step::Go(go) => {
                run.had_keys = None;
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
        let front = ask!(self, self.limits.call, ask_front()).map_err(Reason::Phone)?;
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
        let mut before = self.latest.clone();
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

    /// A field that was just tapped needs a moment to get its keyboard.
    async fn wait_for_keyboard(&mut self, expect: &Expect) -> Result<(), Reason> {
        // While keys come from a computer, the on-screen keyboard hides.
        self.release().await;
        let until = Instant::now() + self.limits.settle;
        loop {
            let screen = self.read_screen().await?;
            let ready = self.usable(&screen, expect)?
                && screen.focused().is_some()
                && screen.keyboard().is_some();
            // Typing itself says what is missing.
            if ready || Instant::now() >= until {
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
        loop {
            self.go_on()?;
            let missing = match condition {
                Condition::Front(wanted) => {
                    let front = ask!(self, self.limits.call, ask_front()).map_err(Reason::Phone)?;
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

    /// Show the caller where the batch ended. The last step has often done that.
    async fn show_now(&mut self, report: &mut BatchReport, sent: bool) {
        if self.unwanted().is_some() {
            return;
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
        if self.may_show().is_err() {
            report.front = shown;
            return;
        }
        if report.screen.is_none() && report.capture.is_none() {
            let Ok(front) = ask!(self, self.limits.call, ask_front()) else {
                return;
            };
            report.front = Some(front.clone());
            if front == Front::Locked || self.allowed(&front).is_err() {
                return;
            }
            // Whatever ended the batch, there is time for one look.
            self.halt = Halt::default();
            self.deadline = Instant::now() + self.limits.settle;
            match self.read_settled(true).await {
                Some((screen, _)) => {
                    report.front = Some(screen.front.clone());
                    report.screen = Some(screen);
                }
                None => {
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
                report.capture = None;
                report.front = reason.front().cloned();
                self.unsee(unseen);
            }
        }
        if report
            .front
            .as_ref()
            .is_some_and(|f| self.allowed(f).is_err())
        {
            report.screen = None;
            report.capture = None;
        }
        if let Some(screen) = &report.screen {
            // As good as a look by the caller.
            self.look_after = None;
            self.last_app = match &screen.front {
                Front::App(id) => Some(id.clone()),
                _ => None,
            };
        }
    }
}

/// Only what nobody can check on this phone at all may stay open.
pub(super) fn goes_on(step: &Report) -> bool {
    step.outcome != Outcome::Unknown
        && matches!(
            step.reason,
            None | Some(Reason::AppNotChecked | Reason::Restyled)
        )
        && step
            .typed
            .as_ref()
            .is_none_or(|typed| matches!(typed.verdict, Verdict::Exact | Verdict::Restyled))
}

fn is_point(step: &Step) -> bool {
    let Step::Tap { target, .. } = step else {
        return false;
    };
    matches!(target, Target::Point(_))
}

/// Whether a tap at a point leads to a text, after the first of these. Not across apps,
/// because nobody has seen those points together.
fn taps_a_field_later(steps: &[Step]) -> bool {
    let leaves = |step: &Step| matches!(step, Step::Open(_) | Step::Go(_));
    let end = steps.iter().position(leaves).unwrap_or(steps.len());
    (1..end).any(|i| is_point(&steps[i]) && leads_to_text(&steps[i + 1..]))
}

/// Whether the next input is a text for the field that has the keyboard then.
pub(super) fn leads_to_text(rest: &[Step]) -> bool {
    let next = rest.iter().find(|step| step.is_input());
    next.is_some_and(is_for_focused)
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
