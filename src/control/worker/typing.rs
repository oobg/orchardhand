//! Keys in quick succession. The phone is asked what is in front before, while and
//! after they go out, but no key waits for an answer.

use zeroize::Zeroizing;

use super::*;
use crate::control::{FrontRevision, Interruption};

/// Before Return or a shortcut, the right app was in front this recently.
const FOR_SHORTCUTS: Duration = Duration::from_millis(1500);
/// After an input that was stopped, the keyboard goes away this soon, even if the
/// phone is still writing.
const STOPPED: Duration = Duration::from_millis(300);
/// Caps Lock that is held for longer may lock the capitals instead.
const SHORT_PRESS: Duration = Duration::from_millis(50);

/// All keys that are down from a moment on. One of these is one report to the phone,
/// so the next key can go down in the same report that lets go of the last one.
#[derive(Debug, PartialEq)]
pub(super) struct Frame {
    /// The time since the frame before.
    wait: Duration,
    /// They may be a password, so they are overwritten when they are dropped.
    down: Zeroizing<Vec<u8>>,
    /// With the first frame of a stroke, how many keys go down in all of it.
    starts: usize,
    /// How long the phone may be busy from this frame on.
    behind: Duration,
}

/// What goes to the phone for some strokes. It ends with nothing down.
#[derive(Debug, Default)]
pub(super) struct Schedule {
    pub(super) frames: Vec<Frame>,
    /// How long the phone may still be busy with keys it already has.
    behind: Duration,
    /// Since the last Control-Space.
    since_switch: Option<Duration>,
    /// Since the last Caps Lock.
    since_caps: Option<Duration>,
}

impl Schedule {
    pub(super) fn of(strokes: &[Stroke], limits: &Limits) -> Self {
        Self::after_caps(strokes, limits, None)
    }

    fn after_caps(strokes: &[Stroke], limits: &Limits, since_caps: Option<Duration>) -> Self {
        let mut plan = Self {
            since_caps,
            ..Self::default()
        };
        let mut wait = Duration::ZERO;
        // The key that is still down, if the next one may replace it.
        let mut down = None;
        for &s in strokes {
            let gap = match s {
                Stroke::SWITCH => limits.caps_gap,
                Stroke::SLOW_SWITCH => limits.switch_gap,
                Stroke::SPACE => limits.space_gap,
                _ => Duration::ZERO,
            };
            let mut before = gap;
            if s == Stroke::SPACE
                && let Some(since) = plan.since_switch
            {
                before = before.max(limits.switch_to_space.saturating_sub(since));
            }
            let has_shift = s == Stroke::SHIFT || s.modifier == Some(keys::LEFT_SHIFT);
            if has_shift && let Some(since) = plan.since_caps {
                before = before.max(limits.caps_to_shift.saturating_sub(since));
            }
            let is_apart = !before.is_zero() || s.modifier.is_some();
            // The same key again, or a key that has to stand alone.
            if down.is_some_and(|key| is_apart || key == s.key) {
                plan.push(wait, vec![]);
                // The time until release counts toward the wait since a
                // keyboard change. The gap between keys starts at release.
                before = gap.max(before.saturating_sub(wait));
                wait = limits.key_gap;
            }
            if s == Stroke::SWITCH || s == Stroke::SLOW_SWITCH {
                // Letters that the phone has not written yet would change too.
                before += plan.behind;
            }
            // The phone cannot take back what it has, so it never has much.
            let ahead = limits.key_lag * limits.keys_ahead.saturating_sub(1);
            wait = wait.max(before).max(plan.behind.saturating_sub(ahead));
            let first = plan.frames.len();
            if let Some(modifier) = s.modifier {
                plan.push(wait, vec![modifier]);
                plan.push(Duration::ZERO, vec![modifier, s.key]);
                plan.behind += limits.key_lag;
                plan.push(limits.key_hold, vec![modifier]);
                plan.push(Duration::ZERO, vec![]);
                plan.frames[first].starts = 2;
                plan.frames[first + 1].behind = plan.frames[first + 1].behind.max(plan.behind);
            } else {
                plan.push(wait, vec![s.key]);
                plan.behind += limits.key_lag;
                plan.frames[first].starts = 1;
                plan.frames[first].behind = plan.behind;
                if !is_apart {
                    down = Some(s.key);
                    wait = limits.key_hold + limits.key_gap;
                    continue;
                }
                plan.push(limits.key_hold, vec![]);
            }
            if s == Stroke::SLOW_SWITCH {
                plan.since_switch = Some(Duration::ZERO);
            }
            if s == Stroke::SWITCH {
                plan.since_caps = Some(Duration::ZERO);
            }
            down = None;
            wait = match s {
                // The next letter already goes in with the other keyboard.
                Stroke::SWITCH => limits.key_gap,
                _ => gap.max(limits.key_gap),
            };
        }
        if down.is_some() {
            plan.push(limits.key_hold, vec![]);
        }
        plan
    }

    fn push(&mut self, wait: Duration, down: Vec<u8>) {
        self.behind = self.behind.saturating_sub(wait);
        for since in [&mut self.since_switch, &mut self.since_caps] {
            *since = since.map(|since| since + wait);
        }
        self.frames.push(Frame {
            wait,
            down: Zeroizing::new(down),
            starts: 0,
            behind: self.behind,
        });
    }

    /// Until the phone has written everything.
    pub(super) fn time(&self) -> Duration {
        self.frames.iter().map(|f| f.wait).sum::<Duration>() + self.behind
    }
}

/// Refuse keys that would take too long, or longer than there is time now.
pub(super) fn check_length(
    strokes: &[Stroke],
    limits: &Limits,
    deadline: Instant,
) -> Result<(), Reason> {
    check_time(Schedule::of(strokes, limits).time(), limits, deadline)
}

fn check_time(time: Duration, limits: &Limits, deadline: Instant) -> Result<(), Reason> {
    let left = deadline.saturating_duration_since(Instant::now());
    if time * 2 > limits.action {
        return Err(Reason::Invalid(
            "the text is too long to type at once; split it".into(),
        ));
    }
    if time > left {
        return Err(Reason::TooLittleTime);
    }
    Ok(())
}

impl<C: Connect> Worker<C> {
    fn schedule(&self, strokes: &[Stroke]) -> Schedule {
        Schedule::after_caps(strokes, &self.limits, self.caps_up.map(|up| up.elapsed()))
    }

    /// The time left after checking the first letters must cover any remaining
    /// wait for Shift too.
    pub(super) fn check_remaining(&self, strokes: &[Stroke]) -> Result<(), Reason> {
        check_time(self.schedule(strokes).time(), &self.limits, self.deadline)
    }

    /// Get ready for keys. Gives a time at which the right app was in front.
    pub(super) async fn arm_keys(&mut self, expect: &Expect) -> Result<Instant, Reason> {
        self.checking = None;
        let was_there = self.front.as_ref().is_some_and(|(front, asked)| {
            is_expected(front, expect) && asked.elapsed() <= self.limits.seen
        });
        if !was_there {
            // A locked phone or another app must not even notice the keyboard.
            let asked = Instant::now();
            self.check_front(expect).await?;
            self.plug_in().await?;
            return Ok(asked);
        }
        self.still_wanted()?;
        // Both at once, because each waits for the phone.
        let (asked, mut question) = (Instant::now(), self.question()?);
        self.plug_in().await?;
        match self.answer(&mut question, self.limits.call).await? {
            Some(Ok(front)) => {
                if let Err(reason) = self.judge(front, expect) {
                    self.front = None;
                    self.release().await;
                    return Err(reason);
                }
                self.saw(expected_front(expect), asked);
                Ok(asked)
            }
            None | Some(Err(Fault::Slow)) => Err(Reason::TooSlow),
            Some(Err(fault)) => Err(Reason::Phone(fault)),
        }
    }

    async fn plug_in(&mut self) -> Result<(), Reason> {
        if self.reached.is_some() {
            // The keyboard on the screen would go.
            return self.permitted();
        }
        self.armed_at = Some(Instant::now());
        self.has_keyboard = true;
        ask!(self, self.limits.open, arm(Input::Keys)).map_err(Reason::Phone)
    }

    /// `known` is when the right app was in front.
    pub(super) async fn press_all(
        &mut self,
        expect: &Expect,
        strokes: &[Stroke],
        known: Option<Instant>,
    ) -> Result<(), Reason> {
        self.press_sequence(expect, strokes, known, &mut None).await
    }

    // Submission has one budget, including any recheck after unclear news.
    fn return_limit(&self, start: Instant) -> (Instant, Reason) {
        let limit = start + FOR_SHORTCUTS.min(self.limits.fresh);
        if self.deadline <= limit {
            (self.deadline, Reason::OutOfTime)
        } else {
            (limit, Reason::TooSlow)
        }
    }

    async fn verify_return(&mut self, expect: &Expect, start: Instant) -> Result<(), Reason> {
        let (until, expired) = self.return_limit(start);
        if Instant::now() >= until {
            return Err(expired);
        }
        self.still_wanted()?;
        let asked = Instant::now();
        let mut question = self.question()?;
        let answer = self
            .answer(
                &mut question,
                until.saturating_duration_since(Instant::now()),
            )
            .await;
        if Instant::now() >= until {
            return Err(expired);
        }
        let front = answer?.ok_or(expired)?.map_err(Reason::Phone)?;
        self.still_wanted()?;
        self.judge(front, expect)?;
        self.saw(expected_front(expect), asked);
        Ok(())
    }

    pub(super) async fn press_sequence(
        &mut self,
        expect: &Expect,
        strokes: &[Stroke],
        known: Option<Instant>,
        continuity: &mut Option<Continuity>,
    ) -> Result<(), Reason> {
        // Return or a shortcut can do more harm than a letter.
        let is_text = keys::is_text(strokes);
        let fresh = if is_text {
            self.limits.fresh
        } else {
            FOR_SHORTCUTS
        };
        // A silent departure during a slow field scan can end while
        // orientation is being checked. Renew an expired answer first.
        let known = match known.filter(|known| known.elapsed() <= fresh) {
            Some(known) => known,
            None => {
                let asked = Instant::now();
                if continuity.as_ref().is_some_and(|span| span.submitting) {
                    self.verify_return(expect, asked).await?;
                } else {
                    self.check_front(expect).await?;
                }
                asked
            }
        };
        // From here on, news about another app stops the keys at once.
        self.stay_in(expect);
        self.recheck_direction(expect).await?;
        let plan = self.schedule(strokes);
        // With room for all, because a list that grows leaves a copy behind.
        let mut down = Zeroizing::new(Vec::with_capacity(16));
        let mut behind = None;
        let mut result = self
            .send_keys(
                expect,
                &plan.frames,
                (is_text, continuity),
                known,
                &mut down,
                &mut behind,
            )
            .await;
        // A refused Return needs no new rest period. Leave the body's
        // existing cleanup deadline alone.
        if result.is_err()
            && down.is_empty()
            && continuity
                .as_ref()
                .is_some_and(|s| s.submitting && !s.return_started)
        {
            return result;
        }
        let sent = behind.is_some();
        let behind = behind.unwrap_or_default();
        let written = Instant::now() + behind;
        self.keys_until = Some(written + self.limits.key_rest);
        if !down.is_empty() {
            let released = self
                .let_go(|i| Event::Key(down[i]), down.len(), false)
                .await;
            result = result.and(released);
        } else if sent && let Err(fault) = self.check_release().await {
            // The last empty report released the whole keyboard, but a write
            // alone cannot clear it. Retry that report without retaining text.
            self.held.push(Event::KeysUp);
            self.lift_failures = 0;
            self.lift_at = Instant::now() + self.limits.retry_first;
            result = result.and(Err(Reason::Phone(fault)));
        } else if result.is_ok() {
            // Whatever comes next must not overtake the letters.
            let left = written.saturating_duration_since(Instant::now());
            result = self.hold(left).await;
        }
        if result.is_err() && !behind.is_zero() {
            self.keys_until = Some(written.min(Instant::now() + STOPPED));
            let is_letter =
                |s: &Stroke| ![Stroke::SWITCH, Stroke::SLOW_SWITCH, Stroke::SHIFT].contains(s);
            self.letters_follow = is_text && strokes.iter().any(is_letter);
        }
        result
    }

    /// Stops at the first news about another app, and at the first wrong answer. Only
    /// [`Limits::unproven_keys`] go out after the last moment at which the right app was
    /// certainly in front. News may be late, so it is only certain some time later, and
    /// where that does not keep up, the phone is asked too. `down` holds every key that
    /// may be down. `behind` stays None until the first report starts, then records
    /// how long the phone may still be writing, even on failure.
    async fn send_keys(
        &mut self,
        expect: &Expect,
        frames: &[Frame],
        (is_text, continuity): (bool, &mut Option<Continuity>),
        known: Instant,
        down: &mut Vec<u8>,
        behind: &mut Option<Duration>,
    ) -> Result<(), Reason> {
        let mut proof = Proof {
            sent: 0,
            proven: 0,
            went: VecDeque::new(),
            question: None,
            next_question: known + self.limits.recheck,
            asked: known,
            cleared: None,
            is_text,
        };
        let submitting = continuity.as_ref().is_some_and(|span| span.submitting);
        // One ordinary key has just had a direct check and only its
        // release follows. A speculative list cannot protect another down
        // in this sequence, and would queue the delivery check behind it.
        let single_key = matches!(frames, [press, release] if press.starts == 1 && release.down.is_empty())
            && self.requires_direct()
            && continuity.as_ref().is_none_or(|span| {
                is_text
                    && !span.stop_on_doubt
                    && !span.submitting
                    && self
                        .monitored()
                        .is_some_and(|v| is_expected(&v.front, expect))
            });
        let mut last = Instant::now();
        for (index, frame) in frames.iter().enumerate() {
            // From when the last one went out, so nothing has to catch up.
            self.hold((last + frame.wait).saturating_duration_since(Instant::now()))
                .await?;
            // Arming asks in parallel with the field read. A switch during that
            // read need not reach the listener. Ask directly after the last
            // wait, before the first down, even if the earlier answer is fresh.
            if index == 0
                && !submitting
                && (!self.keep_out.is_empty()
                    || continuity.as_ref().is_some_and(|s| s.recheck_front))
            {
                let asked = Instant::now();
                self.ask_for(expect).await?;
                proof.asked = asked;
                proof.next_question = asked + self.limits.recheck;
            }
            self.learn(&mut proof);
            // News may also be missing altogether.
            let is_due = Instant::now() >= proof.next_question
                && (!self.keeps_up(&proof) || proof.asked.elapsed() >= self.limits.recheck_news);
            if !submitting && !single_key && proof.question.is_none() && is_due {
                self.ask_about(&mut proof)?;
            }
            if proof.is_answered() {
                self.take_answer(&mut proof, expect).await?;
            }
            // A modifier and its letter start together for accounting, but
            // the second report adds a key too. Never obstruct a release.
            let adds = frame.down.iter().any(|k| !down.contains(k));
            loop {
                if adds && let Some(state) = continuity {
                    self.check_continuity(
                        state,
                        &mut proof,
                        expect,
                        down,
                        frame.starts == 0,
                        known,
                    )
                    .await?;
                }
                if frame.starts == 0 || !self.has_doubt(&proof, frame.starts) {
                    break;
                }
                self.set_keys(&[], down, |_| Ok(())).await?;
                if submitting {
                    let (until, expired) = self.return_limit(known);
                    let result = tokio::time::timeout_at(
                        until,
                        self.make_sure(&mut proof, expect, frame.starts),
                    )
                    .await;
                    if Instant::now() >= until {
                        return Err(expired);
                    }
                    result.map_err(|_| expired)??;
                } else {
                    self.make_sure(&mut proof, expect, frame.starts).await?;
                }
            }
            // Even without a permit callback the first poll can be deferred.
            let before = adds.then(|| self.before_down());
            if index == 0 {
                self.permitted()?;
            } else if adds {
                self.has_permit()?;
            }
            let was_caps = down.contains(&Stroke::SWITCH.key);
            let since = last;
            self.set_keys(&frame.down, down, |worker| {
                if let Some(before) = &before {
                    worker.check_key_down(before, continuity.as_mut(), expect)?;
                }
                if adds && submitting {
                    let (until, expired) = worker.return_limit(known);
                    if Instant::now() >= until {
                        return Err(expired);
                    }
                }
                if adds && let Some(span) = continuity {
                    span.started = true;
                    span.return_started |= span.submitting;
                }
                *behind = Some(frame.behind);
                last = Instant::now();
                if frame.starts > 0 {
                    proof.sent += frame.starts;
                    proof.went.push_back((last, proof.sent));
                }
                worker.begin_input();
                worker.input_at = None;
                worker.keyboard_left |= frame.down.contains(&Stroke::SWITCH.key)
                    || *frame.down == [keys::LEFT_CONTROL, Stroke::SPACE.key];
                // An arrow key on its own is what the caller wants.
                worker.cursor_left |= is_text && *frame.down == [Stroke::LEFT.key];
                Ok(())
            })
            .await?;
            if adds && let Some(state) = continuity {
                // The key itself can change the layout. Each new arming
                // pins the field again before its first down.
                state.field_read = None;
            }
            self.cursor_left &= *frame.down != [Stroke::RIGHT.key];
            if was_caps {
                // Count the gap to Shift from the completed release, including
                // when the next sequence starts after checking the first word.
                last = Instant::now();
                self.caps_up = Some(last);
                if last - since > SHORT_PRESS {
                    return Err(Reason::CapsHeld);
                }
            }
        }
        Ok(())
    }

    // Capture both kinds of source before reading the field. A legacy
    // receiver obtained later might belong to the very first listener.
    pub(super) fn text_start(&mut self) -> Continuity {
        let direct = Arc::new(crate::control::FrontLog::default());
        self.direct_answers = Arc::downgrade(&direct);
        self.text_source(direct)
    }

    fn text_source(&mut self, direct: Arc<crate::control::FrontLog>) -> Continuity {
        let revision = self.device.as_ref().and_then(Device::front_revision);
        let legacy = if revision.is_none() {
            self.device.as_mut().and_then(Device::fronts)
        } else {
            None
        };
        let mut pending = revision.as_ref().is_some_and(|r| r.unclear);
        let since = legacy.as_ref().and_then(|rx| {
            rx.borrow().as_ref().map(|h| {
                pending |= matches!(h.front, Front::Unclear(_));
                h.since
            })
        });
        Continuity {
            direct,
            connection: self.connection.load(Ordering::Acquire),
            pending,
            revision,
            legacy,
            since,
            stop_on_doubt: false,
            recheck_front: false,
            field_read: None,
            submitting: false,
            return_started: false,
            started: false,
            closed: false,
        }
    }

    pub(super) fn text_continuity(
        &mut self,
        mut initial: Continuity,
    ) -> Result<Continuity, Reason> {
        // Bind the first listener before arming, but count all its news
        // from the start. A replacement during arming is a different source.
        let absent = initial.revision.is_none() && initial.legacy.is_none();
        if absent {
            let mut first = self.text_source(initial.direct);
            if let Some(revision) = &mut first.revision {
                revision.observed = 0;
                revision.gaps = 0;
                revision.doubts = 0;
            }
            if first.legacy.is_some() {
                // A latest-only receiver cannot describe the interval before subscription.
                return Err(Reason::Interrupted);
            }
            first.connection = initial.connection;
            initial = first;
        }
        // Even a short entry can span a field read and a direct answer.
        Ok(initial)
    }

    // A permit callback can publish news too. Do not await anything here.
    fn check_latest_source(&mut self, state: &Continuity) -> Result<(), Reason> {
        if state.revision.is_some() {
            return Ok(());
        }
        let current = self.device.as_mut().and_then(Device::fronts);
        if let Some(old) = &state.legacy {
            if current.as_ref().is_some_and(|rx| !rx.same_channel(old))
                || old.borrow().as_ref().map(|h| h.since) != state.since
            {
                return Err(Reason::Interrupted);
            }
        } else if current.is_some()
            && self
                .device
                .as_ref()
                .and_then(Device::front_revision)
                .is_none()
        {
            return Err(Reason::Interrupted);
        }
        Ok(())
    }

    /// No wait between the permit, the last history check and changing the clipboard.
    pub(super) fn before_paste(
        &mut self,
        state: &mut Continuity,
        expect: &Expect,
    ) -> Result<(), Reason> {
        state.stop_on_doubt = true;
        self.check_latest_source(state)?;
        self.check_before_key(state, expect)?;
        if state.pending {
            return Err(Reason::Interrupted);
        }
        state.started = true;
        Ok(())
    }

    pub(super) fn check_history(
        &mut self,
        state: &mut Continuity,
        expect: &Expect,
    ) -> Result<(), Reason> {
        self.check_field_history(state, expect, None)
    }

    // A web process can appear or go away while the same app stays in
    // front. A matching foreground answer cannot confirm a focused field.
    fn check_before_key(&mut self, state: &mut Continuity, expect: &Expect) -> Result<(), Reason> {
        let before = state.revision.as_ref().map_or(0, |r| r.web_changes);
        self.check_history(state, expect)?;
        if state
            .revision
            .as_ref()
            .is_some_and(|now| now.web_changes != before)
        {
            return Err(self.typing_interrupted(Interruption::Focus));
        }
        Ok(())
    }

    pub(super) fn typing_interrupted(&mut self, why: Interruption) -> Reason {
        if let Some(device) = &mut self.device {
            device.note(why.timing().into());
        }
        Reason::Interrupted
    }

    /// Capture this before asking for AX. The phone can finish the reading
    /// before the worker gets to await it, particularly during arming.
    pub(super) fn field_revision(
        &mut self,
        state: &Continuity,
    ) -> Result<Option<FieldRevision>, Reason> {
        let current = self.device.as_ref().and_then(Device::front_revision);
        // Never ask for a replacement tree after a known interruption.
        if state.recheck_front
            && let Some(old) = &state.revision
            && let Some(why) = interrupted(current.as_ref(), old.source, old.app_changes)
        {
            return Err(self.typing_interrupted(why));
        }
        Ok(current.as_ref().map(FieldRevision::from))
    }

    /// Only a full field comparison started after the last change can
    /// cover an ambiguous publication. A direct check still precedes down.
    pub(super) fn check_field_history(
        &mut self,
        state: &mut Continuity,
        expect: &Expect,
        checked: Option<&tree::FocusedField>,
    ) -> Result<(), Reason> {
        self.still_wanted()?;
        if state.connection != self.connection.load(Ordering::Acquire) {
            return Err(self.typing_interrupted(Interruption::Listener));
        }
        let answers = state.direct.revision();
        if (state.stop_on_doubt && answers.doubts > 0)
            || answers.different > 0
            || answers
                .last
                .as_deref()
                .is_some_and(|front| !is_expected(front, expect))
        {
            return Err(self.typing_interrupted(answers.interruption));
        }
        let current = self.device.as_ref().and_then(Device::front_revision);
        if let Some(read) = state.field_read
            && Some(read) != current.as_ref().map(FieldRevision::from)
        {
            let why = interrupted(current.as_ref(), read.source, read.app_changes)
                .unwrap_or(Interruption::Focus);
            return Err(self.typing_interrupted(why));
        }
        if state.stop_on_doubt && current.as_ref().is_some_and(|r| r.provisional || r.unclear) {
            return Err(Reason::Interrupted);
        }
        if state.submitting {
            // With a log, require positive evidence from the same source.
            // Devices without a log retain their normal foreground checks.
            if let Some(now) = &current
                && (state.revision.is_none()
                    || now.provisional
                    || now.unclear
                    || !now
                        .last
                        .as_deref()
                        .is_some_and(|front| is_expected(front, expect)))
            {
                return Err(Reason::ReturnHeldBack);
            }
            // No history support is different from a new channel that
            // appeared after the body began. Do not adopt it at submit.
            if state.revision.is_none()
                && state.legacy.is_none()
                && self.device.as_mut().and_then(Device::fronts).is_some()
            {
                return Err(Reason::ReturnHeldBack);
            }
            if let Some(rx) = &state.legacy
                && (rx.has_changed().is_err()
                    || !rx
                        .borrow()
                        .as_ref()
                        .is_some_and(|h| is_expected(&h.front, expect)))
            {
                return Err(Reason::ReturnHeldBack);
            }
        }
        match (&state.revision, &current) {
            (Some(old), Some(now)) => {
                let verified = checked.is_some_and(tree::FocusedField::has_identifier)
                    && state.field_read.is_some()
                    && state.recheck_front
                    && !state.stop_on_doubt
                    && !state.submitting
                    && now.last_interruption <= old.app_changes
                    && !now.unclear
                    && !now.provisional
                    && old.last == now.last
                    && now.last.as_deref().is_some_and(|f| is_expected(f, expect));
                if old.source != now.source
                    || old.gaps != now.gaps
                    || state.recheck_front && old.app_changes != now.app_changes && !verified
                    || now.different > old.observed
                    || (now.observed > old.observed
                        && now
                            .last
                            .as_deref()
                            .is_some_and(|front| !is_expected(front, expect)))
                {
                    let why = interrupted(Some(now), old.source, old.app_changes)
                        .unwrap_or(Interruption::Focus);
                    return Err(self.typing_interrupted(why));
                }
                // The mandatory direct question starts after this reading.
                // Later news is checked against this revision before any key.
                state.pending |= !verified && old.doubts != now.doubts;
            }
            // Arming may start the first listener. Everything in its
            // history then belongs to this request.
            (None, Some(now)) if !state.started && state.legacy.is_none() => {
                if now.gaps > 0
                    || state.recheck_front && (now.changes > 0 || now.web_changes > 0)
                    || now.different > 0
                    || now
                        .last
                        .as_deref()
                        .is_some_and(|front| !is_expected(front, expect))
                {
                    return Err(Reason::Interrupted);
                }
                // There was no revision to capture when AX started.
                // Bind this clean first listener through the first down.
                if state.recheck_front {
                    state.field_read = Some(FieldRevision::from(now));
                }
                state.pending |= now.doubts > 0;
            }
            // Losing the entire history can hide a change and return.
            // A closed listener retaining its final revision instead
            // takes the doubts path above.
            (None, Some(_)) | (Some(_), None) => return Err(Reason::Interrupted),
            (None, None) => {
                let current = self.device.as_mut().and_then(Device::fronts);
                if let Some(fronts) = &state.legacy {
                    if current.as_ref().is_some_and(|rx| !rx.same_channel(fronts)) {
                        return Err(Reason::Interrupted);
                    }
                    if state.submitting && current.is_none() {
                        return Err(Reason::ReturnHeldBack);
                    }
                    if !state.closed && current.is_none() {
                        state.closed = true;
                        state.pending = true;
                    }
                    if let Some(h) = fronts.borrow().as_ref() {
                        match state.since.replace(h.since) {
                            None if is_expected(&h.front, expect) => {}
                            None if matches!(h.front, Front::Unclear(_)) => state.pending = true,
                            Some(since) if since == h.since => {}
                            _ => return Err(Reason::Interrupted),
                        }
                    }
                } else if current.is_some() {
                    // A new latest-only channel cannot account for earlier changes.
                    return Err(Reason::Interrupted);
                }
            }
        }
        state.revision = current;
        Ok(())
    }

    /// Only local state is read in the ordinary case. An unclear interval
    /// requires an answer to a request made after observing that interval.
    async fn check_continuity(
        &mut self,
        state: &mut Continuity,
        proof: &mut Proof,
        expect: &Expect,
        down: &mut Vec<u8>,
        chord: bool,
        start: Instant,
    ) -> Result<(), Reason> {
        loop {
            self.check_before_key(state, expect)?;
            if !state.pending {
                return Ok(());
            }
            // A later answer cannot restore the history of a login or paste.
            if state.stop_on_doubt || chord {
                // Releasing and pressing the modifier again would repeat input.
                return Err(Reason::Interrupted);
            }
            if !down.is_empty() {
                self.set_keys(&[], down, |_| Ok(())).await?;
            }
            if state.submitting {
                self.verify_return(expect, start).await?;
                state.pending = false;
                continue;
            }
            // Drain an earlier question but never let it clear this doubt.
            let fresh = proof.question.is_none();
            if fresh {
                self.ask_about(proof)?;
            }
            while !proof.is_answered() {
                self.hold(NOTICE).await?;
            }
            self.take_answer(proof, expect).await?;
            if fresh {
                if proof.asked.elapsed() > self.limits.fresh {
                    return Err(Reason::TooSlow);
                }
                state.pending = false;
            }
        }
    }

    /// Whether news alone is enough, because it comes sooner than an answer would.
    fn keeps_up(&self, proof: &Proof) -> bool {
        let late = match proof.is_text {
            true => self.news_for_letters(),
            false => self.limits.news,
        };
        self.is_guarded() && late <= self.limits.news_for_letters
    }

    /// Whether more keys have to wait until it is known what is in front.
    fn has_doubt(&self, proof: &Proof, more: usize) -> bool {
        // Something came to the front or is on its way, and nobody knows yet what.
        let is_unclear = self
            .unclear_since()
            .is_some_and(|since| proof.cleared != Some(since));
        is_unclear || proof.sent + more > proof.proven + self.limits.unproven_keys
    }

    /// Wait for news or an answer, whichever comes first.
    async fn make_sure(
        &mut self,
        proof: &mut Proof,
        expect: &Expect,
        more: usize,
    ) -> Result<(), Reason> {
        // The first answer may be slow only because its service had to be opened.
        let mut tries = 0;
        while tries < 2 {
            while !proof.is_answered() && self.has_doubt(proof, more) {
                if proof.question.is_none() && !self.keeps_up(proof) {
                    self.ask_about(proof)?;
                }
                self.hold(NOTICE).await?;
                self.learn(proof);
            }
            if proof.is_answered() {
                // One from before the news says nothing about it.
                let asked = proof.question.as_ref().map(|q| q.at);
                if self.unclear_since() <= asked {
                    tries += 1;
                }
                self.take_answer(proof, expect).await?;
            }
            if !self.has_doubt(proof, more) {
                proof.next_question = Instant::now();
                return Ok(());
            }
        }
        Err(Reason::TooSlow)
    }

    /// Takes in what the phone told by itself.
    fn learn(&mut self, proof: &mut Proof) {
        self.notice_first_news();
        let late = match proof.is_text {
            true => self.news_for_letters(),
            false => self.limits.news,
        };
        let Some(until) = self.sure_until(late) else {
            return;
        };
        while let Some(&(at, sent)) = proof.went.front()
            && at <= until
        {
            proof.went.pop_front();
            proof.proven = proof.proven.max(sent);
        }
    }

    fn ask_about(&mut self, proof: &mut Proof) -> Result<(), Reason> {
        let at = Instant::now();
        proof.asked = at;
        proof.next_question = at + self.limits.recheck;
        proof.question = Some(Asked {
            at,
            sent: proof.sent,
            answer: self.question()?,
        });
        Ok(())
    }

    /// Takes in the answer. One that came too late proves nothing.
    async fn take_answer(&mut self, proof: &mut Proof, expect: &Expect) -> Result<(), Reason> {
        let Some(mut asked) = proof.question.take() else {
            return Ok(());
        };
        match self.answer(&mut asked.answer, self.limits.call).await? {
            Some(Ok(front)) => self.judge(front, expect)?,
            None | Some(Err(Fault::Slow)) => return Err(Reason::TooSlow),
            Some(Err(fault)) => return Err(Reason::Phone(fault)),
        }
        if asked.at.elapsed() <= self.limits.fresh {
            proof.proven = proof.proven.max(asked.sent);
            proof.cleared = self.unclear_since().filter(|since| *since <= asked.at);
        }
        Ok(())
    }

    // A permit can publish news or outlive the listener. A later direct
    // answer cannot restore the evidence for the key about to go down.
    fn check_key_down(
        &mut self,
        before: &BeforeDown,
        state: Option<&mut Continuity>,
        expect: &Expect,
    ) -> Result<(), Reason> {
        let latest;
        let now = if let Some(state) = state {
            self.check_latest_source(state)?;
            self.check_before_key(state, expect)?;
            if state.pending {
                return Err(Reason::Interrupted);
            }
            state.revision.as_ref()
        } else {
            latest = self.device.as_ref().and_then(Device::front_revision);
            latest.as_ref()
        };
        self.check_dispatch(before, now)?;
        if let (Some(old), Some(now)) = (&before.revision, now)
            && (old.web_changes != now.web_changes
                || now.observed > old.observed
                    && now.last.as_deref().is_some_and(|f| !is_expected(f, expect)))
        {
            return Err(Reason::Interrupted);
        }
        self.go_on()
    }

    async fn set_keys(
        &mut self,
        keys: &[u8],
        down: &mut Vec<u8>,
        begin: impl FnOnce(&mut Self) -> Result<(), Reason>,
    ) -> Result<(), Reason> {
        // select! can yield before either branch runs. Check on the first
        // poll of the report, before marking any key as sent or held.
        let stopped = over(self.turn.clone(), self.closing.clone());
        tokio::select! {
            biased;
            () = stopped => Err(Reason::Phone(Fault::Slow)),
            sent = async {
                begin(self)?;
                // Until the phone has it, both the old and the new ones may be down.
                for key in keys {
                    if !down.contains(key) {
                        down.insert(0, *key);
                    }
                }
                call!(self, self.limits.event, keys(keys)).map_err(Reason::Phone)?;
                down.retain(|k| keys.contains(k));
                Ok(())
            } => sent,
        }
    }
}

/// A generic focus notification invalidates a reading. Only app news
/// or an identified keyboard or web process transition can warrant a replacement.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FieldRevision {
    source: u64,
    changes: u64,
    app_changes: u64,
    keyboard_changes: u64,
    web_changes: u64,
}

impl FieldRevision {
    pub(super) fn needs_reread(self, later: Self, recheck_front: bool) -> bool {
        self.web_changes != later.web_changes
            || recheck_front
                && (self.app_changes != later.app_changes
                    || self.keyboard_changes != later.keyboard_changes)
    }
}

impl From<&crate::control::FrontRevision> for FieldRevision {
    fn from(r: &crate::control::FrontRevision) -> Self {
        Self {
            source: r.source,
            changes: r.changes,
            app_changes: r.app_changes,
            keyboard_changes: r.keyboard_changes,
            web_changes: r.web_changes,
        }
    }
}

pub(super) struct Continuity {
    direct: Arc<crate::control::FrontLog>,
    connection: u64,
    revision: Option<crate::control::FrontRevision>,
    legacy: Option<crate::control::Fronts>,
    since: Option<Instant>,
    pub(super) stop_on_doubt: bool,
    pub(super) recheck_front: bool,
    pub(super) field_read: Option<FieldRevision>,
    pub(super) submitting: bool,
    pub(super) return_started: bool,
    started: bool,
    closed: bool,
    pending: bool,
}

fn interrupted(now: Option<&FrontRevision>, source: u64, since: u64) -> Option<Interruption> {
    match now {
        Some(now) if now.source == source => {
            (now.last_interruption > since).then_some(now.interruption)
        }
        _ => Some(Interruption::Listener),
    }
}

impl Continuity {
    /// Focus and the keyboard can change the layout. A possible owner
    /// touch or a trip to another app breaks the link to the named tap.
    pub(super) fn after_tap(&mut self, view: &snapshot::View) -> Result<(), Interruption> {
        let now = self.revision.as_mut().ok_or(Interruption::Listener)?;
        if let Some(why) = interrupted(Some(now), view.source, view.app_changes) {
            return Err(why);
        }
        // Do not adopt a new baseline at lift. Even a soft change between
        // contact and this step still needs the full identified field check.
        now.app_changes = view.app_changes;
        self.recheck_front = true;
        Ok(())
    }
}

/// Which keys certainly went to the right app.
struct Proof {
    /// Keys so far, and those from before the right app was last known to be in front.
    sent: usize,
    proven: usize,
    /// When keys went out, and how many there were by then.
    went: VecDeque<(Instant, usize)>,
    question: Option<Asked>,
    next_question: Instant,
    /// When the phone was asked last.
    asked: Instant,
    /// Only letters, and no Return or shortcut.
    is_text: bool,
    /// Something unclear came at this time, and the right app was still in front.
    cleared: Option<Instant>,
}

impl Proof {
    fn is_answered(&self) -> bool {
        self.question
            .as_ref()
            .is_some_and(|q| q.answer.is_finished())
    }
}

/// A question about the app in front, and how many keys had gone out before it.
struct Asked {
    at: Instant,
    sent: usize,
    answer: Question,
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Stroke = Stroke {
        modifier: None,
        key: 4,
    };
    const B: Stroke = Stroke {
        modifier: None,
        key: 5,
    };

    fn sent(strokes: &[Stroke], limits: &Limits) -> Vec<Vec<u8>> {
        let frames = Schedule::of(strokes, limits).frames.into_iter();
        frames.map(|f| f.down.to_vec()).collect()
    }

    #[test]
    fn another_key_replaces_the_last_one_and_the_same_key_is_let_go_first() {
        let limits = Limits::default();
        assert_eq!(sent(&[A, B], &limits), [vec![4], vec![5], vec![]]);
        assert_eq!(sent(&[A, A], &limits), [vec![4], vec![], vec![4], vec![]]);
        let shifted = Stroke {
            modifier: Some(0xE1),
            ..B
        };
        assert_eq!(
            sent(&[A, shifted, A], &limits),
            [
                vec![4],
                vec![],
                vec![0xE1],
                vec![0xE1, 5],
                vec![0xE1],
                vec![],
                vec![4],
                vec![]
            ]
        );
    }

    #[test]
    fn too_long_a_text_is_something_else_than_too_little_time() {
        let limits = Limits::default();
        let in_a_second = Instant::now() + Duration::from_secs(1);
        let later = Instant::now() + Duration::from_secs(1000);
        let check = |keys: usize, until| check_length(&[A, B].repeat(keys / 2), &limits, until);
        assert_eq!(check(20, in_a_second), Ok(()));
        assert_eq!(check(100, in_a_second), Err(Reason::TooLittleTime));
        assert_eq!(check(100, later), Ok(()));
        for until in [in_a_second, later] {
            assert!(matches!(check(4000, until), Err(Reason::Invalid(_))));
        }
    }

    #[test]
    fn a_space_only_stands_alone_when_it_has_to() {
        let mut limits = Limits::default();
        let text = [A, Stroke::SPACE, B];
        let space = Stroke::SPACE.key;
        let alone = [vec![4], vec![], vec![space], vec![], vec![5], vec![]];
        assert_eq!(sent(&text, &limits), alone);
        limits.space_gap = Duration::ZERO;
        assert_eq!(
            sent(&text, &limits),
            [vec![4], vec![space], vec![5], vec![]]
        );
        // Soon after a change of keyboard, it still waits.
        let changed = [Stroke::SLOW_SWITCH, A, Stroke::SPACE];
        let frames = Schedule::of(&changed, &limits).frames;
        let at = frames.iter().position(|f| *f.down == [space]).unwrap();
        let switched = frames.iter().position(|f| f.down.is_empty()).unwrap();
        let waited: Duration = frames[switched + 1..=at].iter().map(|f| f.wait).sum();
        assert_eq!(waited, limits.switch_to_space);
    }

    #[test]
    fn a_change_of_keyboard_waits_until_the_phone_wrote_what_came_before() {
        let limits = Limits::default();
        for (switch, gap) in [
            (Stroke::SWITCH, limits.caps_gap),
            (Stroke::SLOW_SWITCH, limits.switch_gap),
        ] {
            let mut strokes = [A, B].repeat(20);
            strokes.extend([switch, A]);
            let plan = Schedule::of(&strokes, &limits);
            let first = switch.modifier.unwrap_or(switch.key);
            let at = plan.frames.iter().position(|f| *f.down == [first]);
            let until: Duration = plan.frames[..=at.unwrap()].iter().map(|f| f.wait).sum();
            assert!(until >= limits.key_lag * 40 + gap, "{until:?}");
            // The phone never has more than it writes in a moment.
            let most = plan.frames.iter().map(|f| f.behind).max().unwrap();
            assert!(most <= limits.key_lag * 8, "{most:?}");
            // And the whole takes at least as long as the phone needs for it.
            assert!(plan.time() >= limits.key_lag * 42);
        }
    }

    #[test]
    fn letters_and_spaces_follow_caps_lock_at_once() {
        let limits = Limits::default();
        let caps = Stroke::SWITCH.key;
        let frames = Schedule::of(&[A, Stroke::SWITCH, Stroke::SPACE, B], &limits).frames;
        let at = |down: &[u8]| frames.iter().position(|f| *f.down == down).unwrap();
        let (caps, space) = (at(&[caps]), at(&[Stroke::SPACE.key]));
        // Held for longer, it would lock the capitals.
        assert!(frames[caps + 1].down.is_empty());
        assert_eq!(frames[caps + 1].wait, limits.key_hold);
        let waited: Duration = frames[caps + 1..=space].iter().map(|f| f.wait).sum();
        assert!(waited <= Duration::from_millis(50), "{waited:?}");
    }

    #[test]
    fn a_field_check_spends_part_or_all_of_the_wait_for_shift() {
        let limits = Limits::default();
        let gap = limits.caps_to_shift;
        let plan =
            |strokes: &[Stroke], elapsed| Schedule::after_caps(strokes, &limits, Some(elapsed));
        for spent in [Duration::ZERO, gap / 2, gap, gap * 2] {
            let shift = plan(&[Stroke::SHIFT], spent);
            assert_eq!(shift.frames[0].wait, gap.saturating_sub(spent));
            assert_eq!(plan(&[A], spent).frames[0].wait, Duration::ZERO);
        }
    }

    #[test]
    fn shift_waits_after_caps_lock_and_only_then() {
        let limits = Limits::default();
        let capital = Stroke {
            modifier: Some(keys::LEFT_SHIFT),
            ..B
        };
        let waited = |strokes: &[Stroke]| -> Duration {
            let frames = Schedule::of(strokes, &limits).frames;
            let first = strokes[0].key;
            let begin = frames.iter().position(|f| *f.down == [first]).unwrap();
            let shift = frames
                .iter()
                .position(|f| *f.down == [keys::LEFT_SHIFT])
                .unwrap();
            // From when the first key goes up.
            frames[begin + 2..=shift].iter().map(|f| f.wait).sum()
        };
        for shift in [capital, Stroke::SHIFT] {
            assert!(waited(&[Stroke::SWITCH, shift]) >= limits.caps_to_shift);
            // Also when other letters are in between.
            assert_eq!(waited(&[Stroke::SWITCH, A, shift]), limits.caps_to_shift);
            assert!(waited(&[A, shift]) <= Duration::from_millis(50));
        }
        // It waited long enough already.
        let mut late = vec![Stroke::SWITCH];
        late.extend([A, B].repeat(20));
        let without = Schedule::of(&late, &limits).time();
        late.push(capital);
        let more = Schedule::of(&late, &limits).time() - without;
        assert!(more <= Duration::from_millis(100), "{more:?}");
    }
}
