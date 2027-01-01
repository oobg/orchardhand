//! Quick taps can proceed on listener heartbeats. A switch notification can
//! arrive several taps late, so keep those taps open until the row ends.

use super::{batch::Run, *};
use crate::control::{Batch, BatchReport, Step, Stopped};

/// Only the controls belong to the keypad. The display can change on every tap.
pub(super) fn key_regions(tree: &Tree) -> Arc<[seen::Region]> {
    tree.elements
        .iter()
        .filter_map(|e| {
            if !matches!(e.kind, tree::Kind::Key | tree::Kind::Button) || e.tap.is_none() {
                return None;
            }
            let frame = e.frame?;
            let (w, h) = (tree.screen.width?, tree.screen.height?);
            Some(seen::Region {
                left: frame.x / w,
                right: (frame.x + frame.width) / w,
                top: frame.y / h,
                bottom: (frame.y + frame.height) / h,
            })
        })
        .collect()
}

/// What is known about the taps so far.
struct Watch {
    expect: Expect,
    untouched: Vec<(seen::Region, seen::FrameMark)>,
    question: Option<(Check, Question)>,
    /// Progress for pacing only. The listener may still name the previous app.
    paced_through: Instant,
    /// Taps since the last direct check, and when each was over.
    open: VecDeque<(usize, Instant)>,
    /// A tap that was cut off. No answer can make it certain.
    cut: Option<usize>,
}

#[derive(Clone, Copy)]
enum Check {
    Direct(Instant),
    Listener(Instant),
}

impl Check {
    fn asked(self) -> Instant {
        match self {
            Self::Direct(at) | Self::Listener(at) => at,
        }
    }
}

impl Watch {
    fn in_flight(&self) -> usize {
        self.open
            .iter()
            .rev()
            .take_while(|(_, over)| *over > self.paced_through)
            .count()
    }
}

impl<C: Connect> Worker<C> {
    /// Remember the source when asking. The listener may change before we
    /// handle the answer, including while stopping the row.
    fn delivery_question(&mut self) -> Result<(Check, Question), Reason> {
        let live = self.prepared_view.is_some() && self.monitored() == self.prepared_view;
        let asked = Instant::now();
        let check = if live {
            Check::Listener(asked)
        } else {
            Check::Direct(asked)
        };
        Ok((check, self.ask_app(live)?))
    }

    /// How many steps from here on are plain taps on points.
    pub(super) fn quick_steps(&self, steps: &[Step]) -> usize {
        let is_quick = |step: &&Step| {
            matches!(
                step,
                Step::Tap {
                    target: Target::Point(_),
                    press: Press::Once,
                }
            )
        };
        if self.careful {
            return 0;
        }
        let count = steps.iter().take_while(is_quick).count();
        // The tap before a text is looked at more closely.
        count - usize::from(count > 0 && batch::leads_to_text(&steps[count..]))
    }

    /// Run the steps `first..end`. Whatever ends them early is in the report.
    pub(super) async fn quick(
        &mut self,
        batch: &mut Batch,
        (first, end): (usize, usize),
        run: &mut Run,
        report: &mut BatchReport,
        check: Option<&mut row::Check<'_>>,
    ) {
        let mut watch = None;
        let mut before = None;
        let mut result = Ok(());
        let mut picture = (self.tracks.read_result && self.reader.state.layouts.hit())
            .then(|| self.launch_picture())
            .flatten();
        for step in first..end {
            result = self
                .quick_tap(batch, (step, end), run, &mut watch, &mut before, report)
                .await;
            if step == first
                && result.is_ok()
                && self.tracks.read_result
                && self.reader.state.layouts.hit()
                && !batch.show
                && let Step::TapRead { pick, .. } = &batch.steps[first]
            {
                run.reading = self.begin_display_scan(pick.reader, picture.take());
            }
            if self.touched {
                run.sent = true;
            }
            if result.is_err() || self.careful && run.ground.is_none() {
                break;
            }
        }
        let Some(mut watch) = watch else {
            // Refused before the first tap, or this phone needs more care.
            let last = match result {
                Ok(()) => {
                    return self
                        .quick_single(batch, first, before.as_ref(), run, report)
                        .await;
                }
                Err(reason) => self.conclude(Err(reason)),
            };
            return self.end_step(batch, first, last, report);
        };
        // Do not wait for foreground reconciliation on Stop or handover.
        if result.is_err()
            && let Err(reason) = self.finish_row_lift().await
        {
            // A late foreground answer cannot settle this contact.
            watch.cut = watch.open.pop_back().map(|(step, _)| step);
            result = Err(reason);
        }
        // From here on, the steps are settled by their numbers.
        self.track = None;
        // An answer may already be waiting when the row stops.
        if result.is_err()
            && let Some((check, question)) = watch.question.take_if(|(_, q)| q.is_finished())
            && let Ok(Ok(front)) = question.await
        {
            result = result.and(self.hear(batch, &mut watch, check, front, report));
        }
        // The phone told that another app came. If the only open tap was over before
        // that, the answer makes it certain.
        let is_away = self.guard.as_ref().is_some_and(|g| g.other().is_some());
        if result.is_err() && is_away {
            let asked = Instant::now();
            if let Ok(front) = ask!(self, self.limits.call, ask_front())
                && let Err(reason) = self.judge(front.clone(), &watch.expect)
            {
                let _ = self.hear(batch, &mut watch, Check::Direct(asked), front, report);
                result = Err(reason);
            }
        }
        let failed = result.err();
        let gone = matches!(failed, Some(Reason::WrongApp { .. } | Reason::KeptOut(_)));
        let mut last = None;
        let mut why = failed.clone();
        if !watch.open.is_empty() && !gone {
            let asked = Instant::now();
            let after = if run.last && batch.show && failed.is_none() {
                After::Settled
            } else {
                After::Front
            };
            // A delayed listener can still name the old app even after the
            // last up. Only a new direct answer can settle the open suffix.
            self.guard = None;
            let seen = async {
                let front = if let Some(check) = check
                    && failed.is_none()
                    && self.trust_events
                    && let Some(view) = self.monitored()
                    && self.prepared_view.as_ref() == Some(&view)
                    && !self.screen_blocked()
                {
                    // The direct question is issued after lift. Overlap only
                    // the private AX read, never the caller's key selection.
                    let mut question = self.question()?;
                    let mut expected = Some(watch.expect.clone());
                    let shown = Box::pin(self.read_to_tap(check.how, &mut expected)).await;
                    let answer = self
                        .answer(&mut question, self.limits.call)
                        .await?
                        .unwrap_or(Err(Fault::Slow))
                        .map_err(Reason::Phone)?;
                    check.shown = Some(match shown {
                        Ok(shown)
                            if shown.monitored && self.monitored().as_ref() == Some(&view) =>
                        {
                            Ok(Box::new(shown))
                        }
                        Ok(_) => Err(Reason::ScreenMoved),
                        Err(reason) => Err(reason),
                    });
                    answer
                } else {
                    ask!(self, self.limits.call, ask_front()).map_err(Reason::Phone)?
                };
                self.row_lift = None;
                self.saw(front.clone(), asked);
                self.judge(front.clone(), &watch.expect)?;
                Box::pin(self.after_front(&watch.expect, before.as_ref(), after, asked, front))
                    .await
            }
            .await;
            let released = self.finish_row_lift().await;
            match seen.and_then(|seen| released.map(|()| seen)) {
                Ok(seen) if seen.front_changed == Some(false) => {
                    let alone = watch.open.pop_back().map(|(step, _)| step);
                    self.settle_open(batch, &mut watch, asked, report);
                    let is_same = run.ground.is_some() && seen.front_changed == Some(false);
                    self.just_seen = seen.front.clone().filter(|_| is_same).map(|f| (f, asked));
                    last = alone.map(|step| (step, seen));
                }
                Ok(seen) => {
                    let wrong = seen
                        .front
                        .clone()
                        .and_then(|front| self.judge(front, &watch.expect).err());
                    why = why.or(wrong);
                    report.screen = seen.screen;
                    report.capture = seen.capture;
                }
                Err(reason) => {
                    why.get_or_insert(reason);
                }
            }
        }
        if let Some((step, mut seen)) = last {
            seen.basis = self.basis;
            seen.input = self.input_of(step);
            self.protect_record(&mut seen);
            if let Some(gate) = &batch.gate {
                gate.after(step, &seen);
            }
            report.done.push(seen);
        }
        let open = watch.open.iter().map(|(step, _)| *step);
        let open: Vec<usize> = open.chain(watch.cut).collect();
        self.touched = !open.is_empty();
        match (open.first(), why) {
            (None, None) => {}
            // A stop in the gap can arrive after the tap was confirmed.
            // Only the first unfinished step was refused.
            (None, Some(reason)) => {
                let refused = self.conclude(Err(reason));
                self.end_step(batch, report.done.len(), refused, report);
            }
            (Some(&unsure), why) => {
                let why = why.unwrap_or(Reason::Phone(Fault::Slow));
                let mut unknown = self.conclude(Err(why));
                for &step in &open[1..] {
                    unknown.input = self.input_of(step);
                    if let Some(gate) = &batch.gate {
                        gate.after(step, &unknown);
                    }
                }
                self.end_step(batch, unsure, unknown, report);
                if let Some(stopped) = &mut report.stopped {
                    stopped.more_sent = open.len() - 1;
                }
            }
        }
    }

    /// A stopped row or a failed delivery check still owes an independent
    /// reply. Keep the up for retry if the phone has gone away.
    async fn finish_row_lift(&mut self) -> Result<(), Reason> {
        if let Some(up) = self.row_lift.take()
            && let Err(fault) = self.check_release().await
        {
            self.held.push(up);
            self.lift_failures = 0;
            self.lift_at = Instant::now() + self.limits.retry_first;
            return Err(Reason::Phone(fault));
        }
        Ok(())
    }

    async fn quick_tap(
        &mut self,
        batch: &mut Batch,
        (i, end): (usize, usize),
        run: &Run,
        watch: &mut Option<Watch>,
        before: &mut Option<Screen>,
        report: &mut BatchReport,
    ) -> Result<(), Reason> {
        self.touched = false;
        self.tracks.current = i;
        self.track = self.tracks.steps.get(i).cloned().flatten();
        // A named row passed its first gate before reading the screen.
        if let Some(gate) = batch.gate.clone()
            && (run.points.is_empty() || i != run.at)
        {
            self.pass(gate.as_ref(), i, &mut batch.steps[i], run)
                .await?;
        }
        self.go_on()?;
        let point = match batch.steps[i] {
            Step::Tap {
                target: Target::Point(point),
                ..
            } => point,
            Step::TapRead { .. } => *run.points.get(i - run.at).ok_or(Reason::Moved)?,
            _ => return Err(Reason::Invalid("not a tap on a point".into())),
        };
        let watch = match (watch, &run.ground) {
            (Some(watch), _) => {
                self.nothing_on_top(run, before.as_ref(), false).await?;
                self.keep_watch(batch, watch, end - i, report).await?;
                let certain_from = self.last_up.map(|up| up + APP_KNOWN);
                if certain_from
                    .is_some_and(|from| !watch.open.is_empty() || watch.paced_through < from)
                {
                    match self.may_touch(None, &[point]) {
                        Err(Reason::OffLimits) => self.be_certain(batch, watch, report).await?,
                        other => other?,
                    }
                }
                watch
            }
            (watch, Some(ground)) => {
                // Everything was made ready with the reading.
                self.nothing_on_top(run, None, true).await?;
                watch.insert(Watch {
                    expect: run.expect()?,
                    untouched: Vec::new(),
                    question: None,
                    paced_through: ground.known,
                    open: VecDeque::new(),
                    cut: None,
                })
            }
            (watch, None) => {
                self.start_input();
                let expect = self.expected(Some(run.expect()?))?;
                let known = if let Some(decision) = self.tracks.picture.take() {
                    let original = self.named.as_mut().ok_or(Reason::MayBeCovered)?;
                    original.asked = original.asked.min(decision.delivered_at);
                    let mut proof = rotation::CanvasProof::new(&decision);
                    let tap = Tap {
                        target: Target::Point(point),
                        press: Press::Once,
                        expect: Some(expect.clone()),
                        seen: batch.seen,
                        wait: Wait::Checked,
                    };
                    let (_, screen) =
                        Box::pin(self.prepare_tap(&tap, &expect, None, Some(&mut proof))).await?;
                    *before = screen;
                    Instant::now()
                } else {
                    *before = self.read_screen().await.ok();
                    self.point_direction(before.as_ref()).await?;
                    self.uncovered(before.as_ref())?;
                    self.check_point_cover(&expect, before.as_ref(), false)
                        .await?;
                    let known = self.arm_touch(&expect).await?;
                    self.stay_in(&expect);
                    known
                };
                // A screen that can tell is worth reading before every tap.
                self.careful = before.as_ref().is_some_and(|s| s.covered.is_some());
                if self.careful {
                    return Ok(());
                }
                watch.insert(Watch {
                    expect,
                    untouched: Vec::new(),
                    question: None,
                    paced_through: known,
                    open: VecDeque::new(),
                    cut: None,
                })
            }
        };
        // Pixels can stop a row, never authorize or settle a contact. Ignore
        // keys already pressed since they may still show a highlight.
        if let Some(ground) = &run.ground
            && let Some(frame) = self.device.as_ref().map(Device::tap_frame)
        {
            if i == run.at {
                watch.untouched = ground
                    .keys
                    .iter()
                    .filter_map(|&region| Some((region, seen::mark_region(frame.clone(), region)?)))
                    .collect();
            } else if watch.untouched.iter().any(|&(region, old)| {
                seen::mark_region(frame.clone(), region).is_some_and(|new| new != old)
            }) {
                return Err(Reason::ScreenMoved);
            }
            watch.untouched.retain(|(r, _)| {
                !(r.left..=r.right).contains(&point.x()) || !(r.top..=r.bottom).contains(&point.y())
            });
        }
        // A fixed row checks its direction once after arming. The listener
        // can veto each subsequent down without another round trip.
        if run.ground.is_some() && i > run.at {
            self.prepared_direction = self.direction;
        }
        self.go_on()?;
        if let Some(track) = &self.track {
            track.begin(Some(&watch.expect), Some(point));
        }
        let mut watched = if run.ground.is_some() {
            self.note_down()
        } else {
            self.watch(before.as_ref())
        };
        if let Err(reason) = self
            .send_tap(
                &watch.expect,
                TapPoint::Direct(point),
                self.limits.tap_hold,
                Contact::First(&mut watched),
                run.ground.is_some(),
            )
            .await
        {
            // It may also have been refused before the finger went down.
            watch.cut = self.touched.then_some(i);
            return Err(reason);
        }
        if run.ground.is_some() {
            self.button = None;
        }
        self.follow(watched, None);
        watch.open.push_back((i, Instant::now()));
        let left = end - i - 1;
        if left == 0 {
            return Ok(());
        }
        if watch.question.is_none() && self.is_worth_asking(watch, left) {
            // On a fast connection the answer is there before the next tap.
            watch.question = Some(self.delivery_question()?);
        }
        // A verified keypad keeps the full contact and a distinct up
        // interval. Ordinary coordinate taps keep their original spacing.
        let gap =
            if self.prepared_view.is_some() && self.limits.tap_gap == Limits::default().tap_gap {
                Duration::from_millis(40)
            } else {
                self.limits.tap_gap
            };
        self.hold(gap).await
    }

    /// Nothing covers the app, as far as the phone can tell.
    async fn nothing_on_top(
        &mut self,
        run: &Run,
        before: Option<&Screen>,
        first: bool,
    ) -> Result<(), Reason> {
        let Some(ground) = &run.ground else {
            return self.uncovered(before);
        };
        if ground.read.elapsed() > self.limits.seen {
            return Err(Reason::TooSlow);
        }
        self.check_prepared_view()?;
        // A layout event can precede the listener's first process list.
        // Stop before waiting for delivery. check_down checks again at dispatch.
        if let Some(events) = &mut self.pending_tap {
            let revision = self.device.as_ref().and_then(Device::front_revision);
            events.update(revision.as_ref())?;
        }
        // Legacy cover detection is a preflight only. Keep monitoring the
        // app and the listener generation right through every down.
        if first
            && self.prepared_view.is_none()
            && self
                .read_screen()
                .await
                .is_ok_and(|screen| screen.covered == Some(true))
        {
            return Err(Reason::CoveredBySystem);
        }
        self.basis = Some(Basis::Tree);
        Ok(())
    }

    /// The check after the last tap covers as many as may be open. An answer that
    /// would only come after them holds up that check, because the phone gets one
    /// question at a time.
    fn is_worth_asking(&self, watch: &Watch, left: usize) -> bool {
        let one = self.limits.tap_hold + self.limits.tap_gap;
        let answer = Duration::from_millis(self.answer_ms.load(Ordering::Acquire));
        watch.in_flight() + left > self.limits.quick_taps || answer < one * left as u32
    }

    /// Look at the answers that have come, keep one question on its way, and wait
    /// only when too much has gone out since the last good answer.
    async fn keep_watch(
        &mut self,
        batch: &Batch,
        watch: &mut Watch,
        left: usize,
        report: &mut BatchReport,
    ) -> Result<(), Reason> {
        let give_up = Instant::now() + self.limits.call;
        loop {
            self.go_on()?;
            // Quiet time can let the next tap go out, but cannot settle a tap.
            if let Some(sure) = self
                .sure_until(self.limits.news)
                .filter(|sure| *sure > watch.paced_through)
            {
                watch.paced_through = sure;
            }
            let must_wait = watch.in_flight() >= self.limits.quick_taps
                || watch.paced_through.elapsed() > self.limits.fresh;
            if watch.question.is_none() && !must_wait && !self.is_worth_asking(watch, left) {
                return Ok(());
            }
            let (check, mut question) = match watch.question.take() {
                Some(question) => question,
                None => self.delivery_question()?,
            };
            let wait = if must_wait { NOTICE } else { Duration::ZERO };
            match self.answer(&mut question, wait).await? {
                None => {
                    watch.question = Some((check, question));
                    if !must_wait {
                        return Ok(());
                    }
                    if Instant::now() >= give_up {
                        return Err(Reason::TooSlow);
                    }
                }
                Some(Ok(front)) => {
                    self.hear(batch, watch, check, front, report)?;
                    if check.asked().elapsed() > self.limits.fresh {
                        return Err(Reason::TooSlow);
                    }
                    if watch.in_flight() == 0 {
                        // The next question comes after the next tap, so that its
                        // answer is about that tap.
                        return Ok(());
                    }
                }
                Some(Err(Fault::Slow)) => return Err(Reason::TooSlow),
                Some(Err(fault)) => return Err(Reason::Phone(fault)),
            }
        }
    }

    /// Wait for an answer that also counts for the last tap.
    async fn be_certain(
        &mut self,
        batch: &Batch,
        watch: &mut Watch,
        report: &mut BatchReport,
    ) -> Result<(), Reason> {
        // Its answer would be too old.
        watch.question = None;
        while self.last_up.is_some_and(|up| up.elapsed() < APP_KNOWN) {
            self.go_on()?;
            self.hold(NOTICE).await?;
        }
        let give_up = Instant::now() + self.limits.call;
        let mut question = self.question()?;
        let sent = self.question_sent.clone();
        while Instant::now() < give_up {
            self.go_on()?;
            match self.answer(&mut question, NOTICE).await? {
                None => {}
                Some(Ok(front)) => {
                    // It may have waited for the one before, and says nothing about then.
                    let asked = *sent.get().ok_or(Reason::TooSlow)?;
                    self.hear(batch, watch, Check::Direct(asked), front, report)?;
                    if asked.elapsed() > self.limits.fresh {
                        break;
                    }
                    return Ok(());
                }
                Some(Err(Fault::Slow)) => break,
                Some(Err(fault)) => return Err(Reason::Phone(fault)),
            }
        }
        Err(Reason::TooSlow)
    }

    /// Draw the conclusions from an answer.
    fn hear(
        &mut self,
        batch: &Batch,
        watch: &mut Watch,
        check: Check,
        front: Front,
        report: &mut BatchReport,
    ) -> Result<(), Reason> {
        if let Err(reason) = self.judge(front.clone(), &watch.expect) {
            // A single tap that opened something else is certain.
            if watch.open.len() == 1 && watch.open[0].1 <= check.asked() {
                let step = watch.open[0].0;
                watch.open.clear();
                self.file_sent(batch, step, front, true, report);
            }
            return Err(reason);
        }
        watch.paced_through = watch.paced_through.max(check.asked());
        if let Check::Direct(asked) = check {
            self.settle_open(batch, watch, asked, report);
        }
        Ok(())
    }

    /// Commit the prefix covered by a direct answer or the final row check.
    fn settle_open(
        &mut self,
        batch: &Batch,
        watch: &mut Watch,
        through: Instant,
        report: &mut BatchReport,
    ) {
        while let Some(&(step, over)) = watch.open.front()
            && over <= through
        {
            watch.open.pop_front();
            let front = match &watch.expect {
                Expect::App(app) => Front::App(app.clone()),
                Expect::Home => Front::Home,
            };
            self.file_sent(batch, step, front, false, report);
        }
    }

    fn file_sent(
        &mut self,
        batch: &Batch,
        step: usize,
        front: Front,
        changed: bool,
        report: &mut BatchReport,
    ) {
        let mut sent = Report::new(Outcome::Sent, None);
        sent.input = self.input_of(step);
        sent.basis = self.basis;
        sent.front = Some(front);
        sent.front_changed = Some(changed);
        self.protect_record(&mut sent);
        if let Some(gate) = &batch.gate {
            gate.after(step, &sent);
        }
        report.done.push(sent);
    }

    /// The first tap on a phone that turned out to need one check for each. The
    /// gate and all checks for this one have passed.
    async fn quick_single(
        &mut self,
        batch: &Batch,
        step: usize,
        before: Option<&Screen>,
        run: &mut Run,
        report: &mut BatchReport,
    ) {
        let Step::Tap {
            target: Target::Point(point),
            ..
        } = batch.steps[step]
        else {
            return;
        };
        let after = if batch.show && step + 1 == batch.steps.len() {
            After::Settled
        } else {
            After::Front
        };
        let result = async {
            let expect = run.expect()?;
            if let Some(track) = &self.track {
                track.begin(Some(&expect), Some(point));
            }
            let mut watched = self.watch(before);
            self.send_tap(
                &expect,
                TapPoint::Direct(point),
                self.limits.tap_hold,
                Contact::First(&mut watched),
                false,
            )
            .await?;
            self.follow(watched, None);
            self.aftermath(&expect, before, after).await
        }
        .await;
        run.sent |= self.touched;
        let last = self.conclude(result);
        self.end_step(batch, step, last, report);
    }

    fn input_of(&self, step: usize) -> Option<u64> {
        let track = self.tracks.steps.get(step)?.as_ref()?;
        Some(track.input)
    }

    /// File a finished step where it belongs.
    fn end_step(&self, batch: &Batch, step: usize, mut last: Report, report: &mut BatchReport) {
        last.input = self.input_of(step);
        if let Some(gate) = &batch.gate {
            gate.after(step, &last);
        }
        if batch::goes_on(&last) && last.outcome == Outcome::Sent {
            report.done.push(last);
        } else {
            report.stopped = Some(Stopped {
                step,
                report: last,
                more_sent: 0,
            });
        }
    }
}
