//! Taps several things on one reading, in quick succession.

use super::{
    batch::{Ground, Run},
    *,
};
use crate::control::{Batch, PickRow, RowReport, Step, Stopped, TapRow, When, batch_begun};

/// What is tapped, in this order, and on which reading.
struct Row {
    keys: Arc<[(tree::Element, Point)]>,
    expect: Expect,
    ground: Ground,
}

pub(super) struct Layout {
    keys: Arc<[(tree::Element, Point)]>,
    how: Read,
    began: Instant,
    checked_at: usize,
    video: Option<(Scene, Changes)>,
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
        match self.ready_row(&row, &mut pick, &mut times).await {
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
                self.row_layout = None;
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

    /// Everything before the first tap, like for a tap by name.
    async fn ready_row(
        &mut self,
        row: &TapRow,
        pick: &mut PickRow,
        times: &mut Times,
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
        if self.trust_events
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
        let mut shown = match self.keypad_reading(&row.how, &mut expect) {
            Some(shown) => shown,
            None => self.read_to_tap(&row.how, &mut expect).await?,
        };
        times.push(("read keys", began.elapsed()));
        let expect = expect.ok_or(Reason::NoExpectedApp)?;
        self.pin_direction(shown.tree.screen.orientation)?;
        let says = shown.tree.says();
        let keys = choose_row(pick, &shown.tree, When::Before, row.count)?;
        let mut readings = 1;
        loop {
            let points = keys.iter().map(|key| shown.tree.point_of(key));
            let points = points.collect::<Result<Vec<_>, _>>()?;
            began = Instant::now();
            let known = if self.prepared_view.is_some() {
                if let Some(report) = self
                    .ready_for_reading(&row.how, &expect, Press::Once, None)
                    .await?
                {
                    return Err(report.reason.unwrap_or(Reason::OrientationUnknown));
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
            if self.may_go(&shown, readings) {
                let read = shown.began;
                let keys: Arc<[_]> = keys.into_iter().zip(points).collect();
                if self.trust_events {
                    // Keep the stream from the reading. A different stream
                    // or motion since then cannot attest to these points.
                    let video = shown.changes.and_then(|changes| {
                        let scene = *changes.borrow();
                        (scene.is_still && scene.last_moved().is_none_or(|at| at < read))
                            .then_some((scene, changes))
                    });
                    self.row_layout = Some(Layout {
                        keys: keys.clone(),
                        how: row.how.clone(),
                        began: read,
                        checked_at: 0,
                        video,
                    });
                }
                return Ok(Row {
                    keys,
                    expect,
                    ground: Ground { read, known },
                });
            }
            if readings == TAP_READINGS {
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

    pub(super) fn row_is_current(&mut self) -> bool {
        let Some(layout) = self.row_layout.take() else {
            return true;
        };
        let reuse = (layout.checked_at != self.tracks.current).then_some(layout.began);
        let same = !self.is_flickering() && self.same_video(reuse, &layout.video);
        self.row_layout = Some(layout);
        same
    }

    /// A redraw might only affect the display, but video alone cannot say
    /// that. Recheck the remaining keys before using the planned points.
    pub(super) async fn recheck_row(&mut self, expect: &Expect) -> Result<(), Reason> {
        if self.row_is_current() {
            return Ok(());
        }
        let mut layout = self.row_layout.take().ok_or(Reason::Moved)?;
        for _ in 0..TAP_READINGS {
            self.check_prepared_view()?;
            let before = Some(self.watched_still().ok_or(Reason::Moved)?);
            let shown = self
                .read_to_tap(&layout.how, &mut Some(expect.clone()))
                .await?;
            self.check_prepared_view()?;
            self.pin_direction(shown.tree.screen.orientation)?;
            for (key, point) in &layout.keys[self.tracks.current..] {
                let mut matches = shown.tree.elements.iter().filter(|e| e.is_still(key));
                let found = matches.next().ok_or(Reason::KeysMoved)?;
                if matches.next().is_some() || shown.tree.point_of(found)? != *point {
                    return Err(Reason::KeysMoved);
                }
            }
            // A delayed frame can land during the scan. Retry only the
            // reading, never a contact or a change of listener.
            if !self.same_video(None, &before) {
                continue;
            }
            layout.began = shown.began;
            layout.checked_at = self.tracks.current;
            layout.video = before;
            self.row_layout = Some(layout);
            return Ok(());
        }
        Err(Reason::Moved)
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
