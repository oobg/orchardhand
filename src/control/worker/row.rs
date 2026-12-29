//! Taps several things on one reading, in quick succession.

use super::{
    batch::{Ground, Run},
    *,
};
use crate::control::{Batch, PickRow, RowReport, Step, Stopped, TapRow, When, batch_begun};

/// What is tapped, in this order, and on which reading.
struct Row {
    keys: Vec<(tree::Element, Point)>,
    expect: Expect,
    ground: Ground,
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
        match self.ready_row(&row, &mut pick, &mut times, false).await {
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
    /// survive into the input loop. Keep the original steps for the gate.
    pub(super) async fn ready_sequence(
        &mut self,
        steps: &[Step],
        expect: Expect,
    ) -> Result<(Ground, Vec<Point>), Reason> {
        self.show_keyboard().await;
        self.trust_events = true;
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
                reader: picks[0].1.into(),
                keep_out: self.keep_out.clone(),
                quick: true,
                ..Read::default()
            },
            expect: Some(expect),
            retry_after: false,
            halt: self.halt.clone(),
        };
        let mut select: PickRow = Box::new(move |tree, _| {
            picks
                .iter()
                .map(|pick| {
                    let id = pick.0(tree).map_err(|_| "not every button is on this screen")?;
                    let element = tree
                        .elements
                        .iter()
                        .find(|e| e.id == id)
                        .ok_or("no such button")?;
                    if pick.1 != picks[0].1 || !snapshot::reusable(tree, element) {
                        return Err("this target needs a fresh reading of its own".into());
                    }
                    Ok(id)
                })
                .collect()
        });
        let ready = self
            .ready_row(&row, &mut select, &mut Vec::new(), true)
            .await?;
        let points: Vec<_> = ready.keys.into_iter().map(|(_, point)| point).collect();
        if points
            .iter()
            .any(|point| point.y() < crate::control::TOP_EDGE)
        {
            return Err(Reason::OffLimits);
        }
        Ok((ready.ground, points))
    }

    /// Everything before the first tap, like for a tap by name.
    async fn ready_row(
        &mut self,
        row: &TapRow,
        pick: &mut PickRow,
        times: &mut Times,
        sequence: bool,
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
            self.arm_touch(expect).await?;
            if self.trust_events
                && let Some(view) = self.monitored()
            {
                self.judge(view.front.clone(), expect)?;
                self.prepared_view = Some(view);
            }
            times.push(("get ready", began.elapsed()));
            began = Instant::now();
        }
        if self.prepared_view.is_none() {
            let revision = self.device.as_ref().and_then(Device::front_revision);
            self.pending_tap = Some(batch::TapEvents::new(revision.as_ref(), true));
        }
        let mut shown = match self.keypad_reading(&row.how, &mut expect) {
            Some(shown) => shown,
            None => self.read_to_tap(&row.how, &mut expect).await?,
        };
        times.push(("read keys", began.elapsed()));
        let expect = expect.ok_or(Reason::NoExpectedApp)?;
        self.pin_direction(shown.tree.screen.orientation)?;
        if self.prepared_view.is_none() && self.armed_at.is_some() {
            if shown.monitored {
                self.prepared_view = self.reading_view.clone();
            } else if sequence && let Some(view) = self.monitored() {
                // The first listener may start during the scan. Both direct
                // checks must agree and no intervening event is allowed.
                let revision = self.device.as_ref().and_then(Device::front_revision);
                self.track_tap_events(revision.as_ref())?;
                self.judge(view.front.clone(), &expect)?;
                self.prepared_view = Some(view);
            }
        }
        let says = shown.tree.says();
        let keys = choose_row(pick, &shown.tree, When::Before, row.count)?;
        let mut readings = 1;
        loop {
            let points = keys.iter().map(|key| shown.tree.point_of(key));
            let points = points.collect::<Result<Vec<_>, _>>()?;
            began = Instant::now();
            let known = if sequence || self.prepared_view.is_some() {
                if let Some(reason) = self
                    .arm_and_turn(&expect, Press::Once, shown.said.as_ref())
                    .await?
                {
                    return Err(reason);
                }
                self.check_prepared_view()?;
                Instant::now()
            } else {
                let is_ready = match &shown.said.take() {
                    Some(said) => self.arm_after(said, &expect).await?,
                    None => false,
                };
                match is_ready {
                    true => shown.began,
                    false => self.arm_touch(&expect).await?,
                }
            };
            self.stay_in(&expect);
            self.go_on()?;
            times.push(("get ready", began.elapsed()));
            if ((sequence || shown.monitored) && self.prepared_view.is_some())
                || self.may_go(&shown, readings)
            {
                let read = shown.began;
                let keys = keys.into_iter().zip(points).collect();
                return Ok(Row {
                    keys,
                    expect,
                    ground: Ground {
                        read,
                        known,
                        app_mark: shown.tree.app_mark(),
                    },
                });
            }
            if sequence || readings == TAP_READINGS {
                return Err(Reason::Moved);
            }
            began = Instant::now();
            shown = self
                .read_to_tap(&row.how, &mut Some(expect.clone()))
                .await?;
            times.push(("read keys again", began.elapsed()));
            self.pin_direction(shown.tree.screen.orientation)?;
            let now = choose_row(pick, &shown.tree, When::Before, row.count)?;
            let mut pairs = now.iter().zip(&keys);
            if shown.tree.says() != says || !pairs.all(|(now, old)| now.is_still(old)) {
                return Err(Reason::Moved);
            }
            readings += 1;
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
