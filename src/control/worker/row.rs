//! Taps several things on one reading, in quick succession.

use super::{
    batch::{Ground, Run},
    *,
};
use crate::control::{Batch, PickRow, RowReport, Step, Stopped, TapRow, When, batch_begun};

/// What is tapped, in this order, and on which reading.
struct Row {
    keys: Vec<tree::Element>,
    points: Vec<Point>,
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
                let steps = ready.points.iter().map(|point| Step::Tap {
                    target: Target::Point(*point),
                    press: Press::Once,
                });
                let mut batch = Batch {
                    steps: steps.collect(),
                    ..Batch::default()
                };
                let mut run = Run::on(ready.ground, ready.expect.clone());
                let (began, all) = (Instant::now(), (0, row.count));
                Box::pin(self.quick(&mut batch, all, &mut run, &mut taps)).await;
                times.push(("taps", began.elapsed()));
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
        self.end_tracks(&mut taps, sent).await;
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
        let mut began = Instant::now();
        if let Some(expect) = expect.as_ref().filter(|_| self.armed_at.is_none()) {
            // Only then the phone tells whether the screen changes after the reading. If
            // nobody knows, it has to be read twice.
            self.arm_touch(expect).await?;
            times.push(("get ready", began.elapsed()));
            began = Instant::now();
            // The stream has only just begun.
            self.wait_until_still().await?;
            times.push(("wait until still", began.elapsed()));
            began = Instant::now();
        }
        let mut shown = self.read_to_tap(&row.how, &mut expect).await?;
        times.push(("read keys", began.elapsed()));
        let expect = expect.ok_or(Reason::NoExpectedApp)?;
        let says = shown.tree.says();
        let keys = choose_row(pick, &shown.tree, When::Before, row.count)?;
        let mut readings = 1;
        loop {
            let points = keys.iter().map(|key| shown.tree.point_of(key));
            let points = points.collect::<Result<Vec<_>, _>>()?;
            began = Instant::now();
            let is_ready = match &shown.said.take() {
                Some(said) => self.arm_after(said, &expect).await?,
                None => false,
            };
            let known = match is_ready {
                true => shown.began,
                false => self.arm_touch(&expect).await?,
            };
            self.stay_in(&expect);
            self.go_on()?;
            times.push(("get ready", began.elapsed()));
            if self.may_go(&shown, readings) {
                let read = shown.began;
                return Ok(Row {
                    keys,
                    points,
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
            Err(Reason::KeptChanging | Reason::Moved | Reason::Incomplete) => {
                self.go_on()?;
                self.read_to_tap(&row.how, &mut expect).await?
            }
            shown => shown?,
        };
        let now = choose_row(pick, &shown.tree, When::After, row.count);
        let now = now.map_err(|_| Reason::KeysMoved)?;
        let mut pairs = now.iter().zip(&ready.keys);
        match pairs.all(|(now, old)| now.is_placed_like(old)) {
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
