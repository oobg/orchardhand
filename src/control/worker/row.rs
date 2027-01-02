//! Taps several things on one reading, in quick succession.

use super::{
    batch::{Ground, Run},
    *,
};
use crate::control::{
    Batch, LaunchWait, PickRow, RowReport, Step, Stopped, TapRow, When, batch_begun,
};

/// What is tapped, in this order, and on which reading.
struct Row {
    keys: Vec<(tree::Element, Point)>,
    expect: Expect,
    ground: Ground,
    display: Option<Box<display::Display>>,
}

/// The reading, the points on it, and what shows the result.
type Chosen = (Ground, Vec<Point>, Option<Box<display::Display>>);

enum Use {
    Preset,
    Sequence,
    AfterOpen,
}

/// How long each part took.
type Times = Vec<(&'static str, Duration)>;

impl<C: Connect> Worker<C> {
    pub(super) async fn tap_row(
        &mut self,
        row: TapRow,
        mut pick: PickRow,
        tx: oneshot::Sender<RowReport>,
    ) {
        let began = Instant::now();
        self.halt = row.halt.clone();
        let mut times = Times::new();
        let input = self.tracks.batch.as_ref().map(|track| track.input);
        let mut taps = batch_begun(input);
        let mut unsure = None;
        let mut sent = false;
        let mut stage = TapsStop::Row;
        match self
            .ready_row(&row, &mut pick, &mut times, Use::Preset, &mut stage)
            .await
        {
            Err(reason) => {
                let refused = self.explain(Err(reason)).await;
                taps.stopped = Some(Stopped {
                    step: 0,
                    more_sent: 0,
                    report: self.conclude(refused),
                });
            }
            Ok(ready) => {
                let steps = ready.keys.iter().map(|(_, point)| Step::Tap {
                    target: Target::Point(*point),
                    press: Press::Once,
                });
                let mut batch = Batch {
                    steps: steps.collect(),
                    ..Batch::default()
                };
                let mut run = Run::on(ready.ground, ready.expect.clone());
                let (first_tap, all) = (Instant::now(), (0, row.count));
                Box::pin(self.quick(&mut batch, all, &mut run, &mut taps)).await;
                times.push(("taps", first_tap.elapsed()));
                sent = run.sent;
                if taps.stopped.is_none() {
                    let began = Instant::now();
                    let same = self.is_in_place(&row, &mut pick, &ready).await;
                    times.push(("check keys", began.elapsed()));
                    if let Err(reason) = same {
                        // The next input waits until someone has looked.
                        self.touched = true;
                        unsure = self.conclude(Err(reason)).reason;
                    }
                }
            }
        }
        self.end_tracks(&mut taps, began, sent).await;
        let last = match &taps.stopped {
            Some(stopped) => Some(&stopped.report),
            None => taps.done.last(),
        };
        taps.front = last.and_then(|last| last.front.clone());
        self.touched = sent;
        let _ = tx.send(RowReport {
            taps,
            unsure,
            times,
        });
    }

    /// Resolve the whole command before the first contact. Only the points
    /// guide input. Keep the original steps for the gate and a possible
    /// display handle for the separate result request.
    pub(super) async fn ready_sequence(
        &mut self,
        steps: &[Step],
        expect: Expect,
        after_open: bool,
    ) -> Result<Chosen, Reason> {
        self.show_keyboard().await;
        self.trust_events = true;
        let since = self.opened.clone().filter(|_| after_open);
        if let Some(cold) = &mut self.cold {
            cold.since.clone_from(&since);
        }
        let chosen = Box::pin(self.choose_sequence(steps, &expect, after_open, false)).await;
        if matches!(chosen, Err(Reason::Interrupted))
            && let Some(since) = since
            && let Some(events) = self.may_start_over(&since, &expect)
        {
            self.start_over(events, &expect).await?;
            if let Some(cold) = &mut self.cold {
                cold.since.clone_from(&self.opened);
            }
            return Box::pin(self.choose_sequence(steps, &expect, after_open, true)).await;
        }
        chosen
    }

    /// `again` goes by nothing but a new reading.
    async fn choose_sequence(
        &mut self,
        steps: &[Step],
        expect: &Expect,
        after_open: bool,
        again: bool,
    ) -> Result<Chosen, Reason> {
        if after_open {
            let timing = self
                .opened
                .as_ref()
                .and_then(|e| e.timing)
                .ok_or(Reason::Interrupted)?;
            let overlaps = self.cold.is_some();
            let has_pad = overlaps && !again && self.reader.state.layouts.saved_pad();
            if self.reader.state.layouts.enabled() && !overlaps {
                Box::pin(self.reconcile_keypad(expect))
                    .await
                    .inspect_err(|_| self.skip(CalculatorSkip::Taps(TapsStop::Reconcile)))?;
            }
            // Include time already spent confirming the app and arming. An
            // early notification alone does not end the launch animation.
            self.hold(PICTURE_AFTER.saturating_sub(timing.replied.elapsed()))
                .await?;
            if overlaps && let Some(mut events) = self.opened.take() {
                // Everything that is still missing comes during the reading
                // or after it, and is checked before the first tap.
                let settled = Box::pin(self.launch_settles(&mut events, expect)).await;
                self.opened = Some(events);
                settled.inspect_err(|_| self.skip(CalculatorSkip::Taps(TapsStop::Reconcile)))?;
                if has_pad {
                    let saved = Box::pin(self.saved_row(steps, expect)).await;
                    if let Some((ground, points)) = saved.inspect_err(|_| {
                        self.skip(CalculatorSkip::Taps(TapsStop::Layout));
                        self.tell_launch();
                    })? {
                        return Ok((ground, points, None));
                    }
                }
            } else if self.reader.state.layouts.collecting() {
                // The launch animation can outlast the minimum hold. Let
                // its layout notifications arrive before pinning AX.
                self.wait_until_still().await?;
                // The stream can settle before the first key frame or the
                // listener's next heartbeat. Wait before both disk lookup
                // and AX, without granting another launch interval.
                let until = timing
                    .settle_by
                    .min(self.deadline)
                    .min(Instant::now() + Duration::from_millis(500));
                while Instant::now() < until
                    && (self.monitored().is_none()
                        || self.scene().is_some() && self.calculator_frame().is_none())
                {
                    self.keypad_beat(until).await?;
                }
            }
            if !overlaps && self.monitored().is_some() {
                // The listener settled after the last notifications of the
                // launch. The saved pad is only looked for from here on, so
                // a layout change before this does not speak against it.
                let rev = self.device.as_ref().and_then(Device::front_revision);
                if let Some(events) = &mut self.opened {
                    events.poll_opening(rev.as_ref(), expect)?;
                }
            }
            if !has_pad
                && !again
                && let Some((ground, points)) = Box::pin(self.try_layout(steps, expect))
                    .await
                    .inspect_err(|_| {
                        self.skip(CalculatorSkip::Taps(TapsStop::Layout));
                        self.tell_launch();
                    })?
            {
                self.tell_launch();
                // Display handles belong only to the scan that produced them.
                return Ok((ground, points, None));
            }
            if !overlaps && self.reader.managed && self.reader.state.layouts.collecting() {
                // The saved pad was of no use, so this is a cold launch.
                let mut cold = launch::Cold::default();
                cold.trace = self.warm.take().unwrap_or_default();
                cold.begin(timing.replied, timing.settle_by);
                cold.since.clone_from(&self.opened);
                self.cold = Some(Box::new(cold));
            }
        }
        let mut picks = Vec::with_capacity(steps.len());
        for step in steps {
            let Step::TapRead { pick, .. } = step else {
                return Err(Reason::Invalid("expected a named tap".into()));
            };
            picks.push(pick.clone());
        }
        let row = TapRow {
            count: picks.len(),
            how: Read {
                reader: picks[0].reader.into(),
                keep_out: self.keep_out.clone(),
                quick: true,
                ..Read::default()
            },
            expect: Some(expect.clone()),
            retry_after: false,
            halt: self.halt.clone(),
        };
        let mut select: PickRow = Box::new(move |tree, _| {
            picks
                .iter()
                .map(|pick| {
                    let id =
                        (pick.select)(tree).map_err(|_| "not every button is on this screen")?;
                    let element = tree
                        .elements
                        .iter()
                        .find(|e| e.id == id)
                        .ok_or("no such button")?;
                    if pick.reader != picks[0].reader || !snapshot::reusable(tree, element) {
                        return Err("this target needs a fresh reading of its own".into());
                    }
                    Ok(id)
                })
                .collect()
        });
        let kind = if after_open {
            Use::AfterOpen
        } else {
            Use::Sequence
        };
        let mut stage = TapsStop::Row;
        let ready = self
            .ready_row(&row, &mut select, &mut Vec::new(), kind, &mut stage)
            .await
            .inspect_err(|_| {
                self.skip(CalculatorSkip::Taps(stage));
                self.tell_launch();
            })?;
        let points: Vec<_> = ready.keys.into_iter().map(|(_, point)| point).collect();
        if points
            .iter()
            .any(|point| point.y() < crate::control::TOP_EDGE)
        {
            return Err(Reason::OffLimits);
        }
        Ok((ready.ground, points, ready.display))
    }

    /// Everything before the first tap, like for a tap by name.
    async fn ready_row(
        &mut self,
        row: &TapRow,
        pick: &mut PickRow,
        times: &mut Times,
        kind: Use,
        stage: &mut TapsStop,
    ) -> Result<Row, Reason> {
        self.is_settled()?;
        let most = self.limits.batch_steps;
        if row.count == 0 || row.count > most {
            let why = format!("a row has between 1 and {most} taps");
            return Err(Reason::Invalid(why));
        }
        self.settle_screens();
        let mut expect = row.expect.clone();
        self.keep_out = row.how.keep_out.clone();
        let mut began = Instant::now();
        let sequence = !matches!(kind, Use::Preset);
        let mut opening = match kind {
            Use::AfterOpen => Some(self.opened.take().ok_or(Reason::Interrupted)?),
            _ => None,
        };
        let launch = opening
            .as_ref()
            .and_then(|events| events.timing)
            .map(|timing| timing.settle_by);
        *stage = TapsStop::RowWatch;
        if let (Some(events), Some(expect)) = (&mut opening, &expect) {
            // A launch may already have armed a monitored view. Keep it
            // live while the listener finishes publishing the transition.
            if self.prepared_view.is_some() {
                self.launch_view(events, expect, false).await?;
            } else {
                loop {
                    let rev = self.device.as_ref().and_then(Device::front_revision);
                    if events.poll_opening(rev.as_ref(), expect)?.is_some()
                        && (self.cold.is_some()
                            || rev.as_ref().is_some_and(|r| events.saw_arrival(r, expect))
                            || !publishing(rev.as_ref(), expect, began))
                    {
                        break;
                    }
                    if began.elapsed() >= self.limits.settle {
                        return Err(Reason::Interrupted);
                    }
                    self.hold(NOTICE).await?;
                }
            }
        }
        *stage = TapsStop::RowArm;
        if self.prepared_view.is_some() {
            self.check_prepared_view()?;
        } else if self.trust_events
            && let (Some(view), Some(expect)) = (self.monitored(), &expect)
        {
            self.may_show()?;
            self.judge(view.front.clone(), expect)?;
            self.go_on()?;
            self.prepare(Input::Touch).await?;
            self.prepared_view = Some(view);
            self.check_prepared_view()?;
            times.push(("get ready", began.elapsed()));
            began = Instant::now();
        } else if let Some(expect) = expect.as_ref().filter(|_| self.armed_at.is_none()) {
            // Only then the phone tells whether the screen changes after the reading. If
            // nobody knows, it has to be read twice.
            self.arm_touch_until(expect, launch).await?;
            if self.trust_events
                && let Some(view) = self.monitored()
            {
                self.judge(view.front.clone(), expect)?;
                self.prepared_view = Some(view);
            }
            times.push(("get ready", began.elapsed()));
            began = Instant::now();
        }
        if let (Some(events), Some(expect)) = (&mut opening, &expect) {
            let rev = self.device.as_ref().and_then(Device::front_revision);
            events.opening(rev.as_ref(), expect)?;
        } else if self.prepared_view.is_none() {
            let revision = self.device.as_ref().and_then(Device::front_revision);
            self.pending_tap = Some(batch::TapEvents::new(revision.as_ref(), true));
        }
        let mut delivered = self.delivered_button().filter(|_| opening.is_none());
        let from_map = delivered
            .as_ref()
            .is_some_and(|button| self.calculator_map(button, &row.how));
        let mut cached = delivered
            .as_ref()
            .and_then(|button| self.keypad_reading(&button.screen, &row.how, &mut expect));
        if sequence
            && (opening.is_none() || !self.reader.state.layouts.collecting())
            && cached.is_none()
            && matches!(&expect, Some(Expect::App(id)) if id == crate::elements::CALCULATOR)
        {
            self.prime_keypad();
        }
        if self.cold.is_some() {
            // Whatever this reading finds is checked after permission.
            self.verify_launch = true;
        } else if launch.is_some() && self.reader.state.layouts.enabled() {
            // Nothing says that this launch is the one the layouts are for.
            // Direction and foreground are checked after permission.
            self.skip(CalculatorSkip::Layout(SkipReason::Version));
            self.verify_launch = true;
        }

        let (mut shown, mut layout_changed, keys) = loop {
            *stage = TapsStop::RowRead;
            let reuse = cached.is_some();
            let shown = if let Some(shown) = cached.take() {
                shown
            } else if from_map && let Some(button) = &delivered {
                Box::pin(self.recheck_map(button, &row.how, &mut expect, false)).await?
            } else {
                self.watch_launch();
                let read = self
                    .read_for_tap(&row.how, &mut expect, opening.as_mut())
                    .await;
                // A reading of a moving screen is neither used nor an answer.
                if let (Some(events), Some(app)) = (&mut opening, &expect)
                    && self.moved_while_reading()
                    && matches!(
                        read,
                        Ok(_) | Err(Reason::ScreenMoved | Reason::Moved | Reason::Incomplete)
                    )
                {
                    let revision = self.device.as_ref().and_then(Device::front_revision);
                    events.opening(revision.as_ref(), app)?;
                    if !self.drop_reading() {
                        return Err(Reason::Moved);
                    }
                    Box::pin(self.launch_settles(events, app)).await?;
                    continue;
                }
                read?
            };
            *stage = TapsStop::RowCheck;
            // A positive contradiction spends this request. The fresh
            // reading is for observation only, never a retry of the row.
            if opening.is_some() && !self.reader.state.layouts.accepts_reading(&shown.tree) {
                return Err(Reason::ScreenMoved);
            }
            let expected = expect.as_ref().ok_or(Reason::NoExpectedApp)?;
            let changed = self
                .check_row_reading(&shown, expected, opening.as_mut())
                .await?;
            if opening.is_none() && self.prepared_view.is_none() && self.armed_at.is_some() {
                if shown.monitored {
                    self.prepared_view = self.reading_view.clone();
                } else if sequence && let Some(view) = self.monitored() {
                    // The first listener may start during the scan. Both direct
                    // checks must agree and no intervening event is allowed.
                    self.judge(view.front.clone(), expected)?;
                    self.prepared_view = Some(view);
                }
            }
            // Nothing moved, but it looks different. Compare two readings.
            let changed = changed || !self.renew_picture();
            *stage = TapsStop::RowSelect;
            let keys = choose_row(pick, &shown.tree, When::Before, row.count)?;
            if reuse && let Some(button) = &mut delivered {
                // A preset can start with Clear or any other key. Start the
                // frame window only after the entire selection has returned.
                if from_map && !self.map_ready(button).await? {
                    continue;
                }
                self.button = delivered.take();
            }
            break (shown, changed, keys);
        };
        times.push(("read keys", began.elapsed()));
        let expect = expect.ok_or(Reason::NoExpectedApp)?;
        let says = shown.tree.says();
        let app_mark = shown.tree.app_mark();
        let mut readings = 1;
        loop {
            let points = keys.iter().map(|key| shown.tree.point_of(key));
            let points = points.collect::<Result<Vec<_>, _>>()?;
            began = Instant::now();
            *stage = TapsStop::RowDirection;
            let known = if layout_changed {
                // No contact is possible on this reading. Compare the
                // replacement first, then arm and check its direction once.
                // check_row_reading still pins the direction of both dumps.
                shown.began
            } else if sequence || self.prepared_view.is_some() {
                if let Some(reason) = self
                    .arm_and_turn(&expect, Press::Once, shown.said.as_ref(), launch)
                    .await
                    .inspect_err(|_| self.skip(CalculatorSkip::Row(RowWhy::Preparation)))?
                {
                    self.skip(CalculatorSkip::Row(match reason {
                        Reason::OrientationUnknown => RowWhy::OrientationMissing,
                        _ => RowWhy::OrientationChanged,
                    }));
                    return Err(reason);
                }
                if let Some(events) = &mut opening {
                    layout_changed |= self.launch_view(events, &expect, true).await?;
                }
                self.check_prepared_view()
                    .inspect_err(|_| self.skip(CalculatorSkip::Row(RowWhy::PreparedView)))?;
                Instant::now()
            } else {
                let is_ready = match &shown.said.take() {
                    Some(said) => self
                        .arm_after(said, &expect)
                        .await
                        .inspect_err(|_| self.skip(CalculatorSkip::Row(RowWhy::ArmAfter)))?,
                    None => false,
                };
                match is_ready {
                    true => shown.began,
                    false => self
                        .arm_touch(&expect)
                        .await
                        .inspect_err(|_| self.skip(CalculatorSkip::Row(RowWhy::ArmTouch)))?,
                }
            };
            self.stay_in(&expect);
            self.go_on()
                .inspect_err(|_| self.skip(CalculatorSkip::Row(RowWhy::Cancelled)))?;
            times.push(("get ready", began.elapsed()));
            if !layout_changed
                && (((sequence || shown.monitored) && self.prepared_view.is_some())
                    || self.may_go(&shown, readings))
            {
                if let Some(events) = opening {
                    // Only the listener epoch pinned before AX can bind
                    // its display handle. No further exceptions during the
                    // permit callback and before the first actual down.
                    self.verify_launch |= !self.reader.managed && events.watched_origin();
                    self.pending_tap = Some(events);
                }
                if self.tracks.read_result && self.cold.is_some() {
                    // The result is read by this view. It is a beat away,
                    // and a reading without it takes longer than that.
                    self.listener_catches_up(&expect).await?;
                }
                if let Some(cold) = &mut self.cold {
                    cold.chosen(&shown.tree, launch);
                }
                let read = shown.began;
                // Bind to the scan that actually authorized the row. A
                // replacement may have a different layout or handle.
                let view = self
                    .reading_view
                    .clone()
                    .filter(|view| shown.monitored && Some(view) == self.prepared_view.as_ref())
                    .or_else(|| self.view_of_launch(&shown.tree));
                let picture = self.picture_of_launch();
                let display = view.filter(|_| sequence && !from_map).and_then(|view| {
                    self.display_from_pad(&mut shown.tree, read, &keys, view, &row.how, picture)
                });
                if sequence && display.is_none() && self.tracks.read_result {
                    self.skip(CalculatorSkip::Display(SkipReason::Monitor));
                }
                let keys = keys.into_iter().zip(points).collect();
                return Ok(Row {
                    display,
                    keys,
                    expect,
                    ground: Ground {
                        read,
                        known,
                        app_mark: shown.tree.app_mark(),
                    },
                });
            }
            *stage = TapsStop::RowCompare;
            if (sequence && (opening.is_none() || readings >= 2)) || readings == TAP_READINGS {
                return Err(Reason::Moved);
            }
            began = Instant::now();
            // The comparison is a separate scan, with the same foreground
            // requirements as the first one.
            self.watch_launch();
            shown = self
                .read_for_tap(&row.how, &mut Some(expect.clone()), opening.as_mut())
                .await?;
            if self.moved_while_reading() {
                return Err(Reason::Moved);
            }
            layout_changed = !self.renew_picture();
            times.push(("read keys again", began.elapsed()));
            if self
                .check_row_reading(&shown, &expect, opening.as_mut())
                .await?
                || shown.tree.app_mark() != app_mark
                || shown.tree.says() != says
            {
                return Err(Reason::Moved);
            }
            let now = choose_row(pick, &shown.tree, When::Before, row.count)?;
            let mut pairs = now.iter().zip(&keys);
            if !pairs.all(|(now, old)| now.is_still(old)) {
                return Err(Reason::Moved);
            }
            readings += 1;
        }
    }

    /// A picker may retain text or candidate coordinates even on failure.
    /// Validate every scan before exposing any of its elements to the caller.
    async fn check_row_reading(
        &mut self,
        shown: &Shown,
        expect: &Expect,
        opening: Option<&mut batch::TapEvents>,
    ) -> Result<bool, Reason> {
        self.pin_direction(shown.tree.screen.orientation)?;
        if let Some(events) = opening {
            return self.launch_view(events, expect, false).await;
        }
        self.check_prepared_view()?;
        if let Some(events) = &mut self.pending_tap {
            let revision = self.device.as_ref().and_then(Device::front_revision);
            events.update(revision.as_ref())?;
        }
        Ok(false)
    }

    /// A first list may arrive during orientation or on the next beat.
    /// Never downgrade a live view to video, or use a partial list as proof.
    async fn launch_view(
        &mut self,
        events: &mut batch::TapEvents,
        expect: &Expect,
        armed: bool,
    ) -> Result<bool, Reason> {
        let report = |worker: &Self, why| {
            if armed {
                worker.skip(CalculatorSkip::Row(why));
            }
        };
        let began = Instant::now();
        let mut moved = false;
        loop {
            let revision = self.device.as_ref().and_then(Device::front_revision);
            moved |= events
                .opening(revision.as_ref(), expect)
                .inspect_err(|_| report(self, RowWhy::LaunchEvents))?;
            if let Some(view) = self.monitored() {
                self.judge(view.front.clone(), expect)
                    .inspect_err(|_| report(self, RowWhy::LaunchFront))?;
                self.prepared_view = Some(view);
                return Ok(moved);
            }
            // A cold launch can settle during AX. Once armed, explicit
            // listener motion still vetoes the row even without a saved pad.
            if armed
                && matches!(expect, Expect::App(id) if id == crate::elements::CALCULATOR)
                && self.news().is_some_and(|h| h.moving_since.is_some())
            {
                if self.cold.is_some() && began.elapsed() < self.limits.settle {
                    // Read again if anything moved since. Otherwise only the
                    // listener is behind, and everything is checked later.
                    if moved {
                        return Ok(moved);
                    }
                    self.launch_waits_for(LaunchWait::App);
                    self.hold(NOTICE)
                        .await
                        .inspect_err(|_| report(self, RowWhy::LaunchWait))?;
                    continue;
                }
                report(self, RowWhy::LaunchMoving);
                return Err(Reason::ScreenMoved);
            }
            let publishing = self.cold.is_none() && publishing(revision.as_ref(), expect, began);
            let pending = revision
                .is_some_and(|r| r.needs_first_list() || r.last.as_deref() == Some(&Front::Home));
            if self.prepared_view.is_none()
                && !pending
                && !publishing
                && !(armed && self.awaits_first_news() && began.elapsed() < PICTURE_AFTER)
            {
                return Ok(moved);
            }
            if began.elapsed() >= self.limits.settle {
                report(self, RowWhy::LaunchTimeout);
                return Err(Reason::Interrupted);
            }
            self.hold(NOTICE)
                .await
                .inspect_err(|_| report(self, RowWhy::LaunchWait))?;
        }
    }

    /// Whether everything is where it was tapped.
    async fn is_in_place(
        &mut self,
        row: &TapRow,
        pick: &mut PickRow,
        ready: &Row,
    ) -> Result<(), Reason> {
        // The question from after the last tap is also the one before this reading.
        let mut expect = Some(ready.expect.clone());
        let shown = match self.read_to_tap(&row.how, &mut expect).await {
            // The last tap may still have changed the screen meanwhile.
            Err(Reason::KeptChanging | Reason::Moved | Reason::Incomplete) if row.retry_after => {
                self.go_on()?;
                self.read_to_tap(&row.how, &mut expect).await?
            }
            shown => shown?,
        };
        self.pin_direction(shown.tree.screen.orientation)?;
        let now = choose_row(pick, &shown.tree, When::After, row.count);
        let now = now.map_err(|_| Reason::KeysMoved)?;
        let mut pairs = now.iter().zip(ready.keys.iter());
        match pairs.all(|(now, (old, _))| now.is_placed_like(old)) {
            true => Ok(()),
            false => Err(Reason::KeysMoved),
        }
    }
}

// Allow one beat for the listener to adopt a direct launch answer.
fn publishing(
    revision: Option<&crate::control::FrontRevision>,
    expect: &Expect,
    began: Instant,
) -> bool {
    began.elapsed() < PICTURE_AFTER
        && revision.is_some_and(|r| {
            r.first_beat.is_some()
                && r.screen.is_none()
                && r.last.as_deref().is_some_and(|f| is_expected(f, expect))
        })
}

fn choose_row(
    pick: &mut PickRow,
    tree: &Tree,
    when: When,
    count: usize,
) -> Result<Vec<tree::Element>, Reason> {
    let ids = catch_unwind(AssertUnwindSafe(|| pick(tree, when)))
        .unwrap_or_else(|_| Err("choosing the elements failed".into()))
        .map_err(Reason::NotPicked)?;
    if ids.len() != count {
        return Err(Reason::NotPicked("not as many as announced".into()));
    }
    let find = |id: &String| tree.elements.iter().find(|e| e.id == *id).cloned();
    let all = ids.iter().map(find).collect::<Option<Vec<_>>>();
    all.ok_or_else(|| Reason::NotPicked("one of the elements does not exist".into()))
}
