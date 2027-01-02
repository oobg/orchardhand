//! The connection worker is the sole executor of the reader. No second
//! command or scheduled refresh can start while it is running a job.
//! Field and password checks consume their raw answers once, in that job.
//! Only a sanitized public snapshot may be delivered again.

use super::*;
use crate::control::{Heard, PictureWatch, Refresh};

/// Let a burst drain and the screen settle. This is a one-shot deadline,
/// never rearmed by a heartbeat or by completing the background read.
const AFTER_INPUT: Duration = Duration::from_millis(750);
const IDLE: Duration = Duration::from_secs(120);

struct Plan {
    scope: Arc<Refresh>,
    // A veto leaves the app subscription alive, without a timer.
    due: Option<Instant>,
    front: Option<Foreground>,
}

fn may_join(job: &Job, how: &Read) -> bool {
    let Ask::Tree(request, TreeUse::Screen, _) = &job.ask else {
        return false;
    };
    snapshot::eligible(request)
        && request.reader == how.reader
        && request.keep_out == how.keep_out
        && job.keep_out == how.keep_out
        && !job.turn.is_over()
        && job.refresh.as_ref().is_some_and(|scope| {
            scope.reader == how.reader && (scope.rules)().as_ref() == Some(&how.keep_out)
        })
}

enum Alarm {
    Switch(Fronts, Option<Foreground>),
    Deadline(Fronts, Option<Foreground>, Instant),
    Reconcile(Fronts),
    Due,
}

#[derive(Clone, PartialEq)]
struct Foreground {
    front: Front,
    since: Instant,
    moving: bool,
}

fn foreground(news: &Option<Heard>) -> Option<Foreground> {
    news.as_ref().map(|heard| Foreground {
        front: heard.front.clone(),
        since: heard.since,
        moving: heard.moving_since.is_some(),
    })
}

async fn switched(mut fronts: Fronts, before: Option<Foreground>) {
    let _ = fronts
        .wait_for(|news| match (news, &before) {
            (Some(now), Some(old)) => {
                old.front != now.front
                    || old.since != now.since
                    || old.moving != now.moving_since.is_some()
            }
            (None, None) => false,
            _ => true,
        })
        .await;
}

#[derive(Default)]
pub(super) struct Reader {
    pub state: OhandState,
    pub sample: Option<Sample>,
    pub pending: Option<Pending>,
    pub readings: u64,
    pub managed: bool,
    /// A direct veto survives stale heartbeats until a checked reading.
    pub verify_front: bool,
    images: Images,
    captures: u64,
    plan: Option<Plan>,
}

#[derive(Default)]
pub(super) struct OhandState {
    pub layouts: layout::Cache,
    // Includes capture time, orientation, foreground and listener generation.
    pub ax: Option<snapshot::Snapshot>,
    // Time of the actual device request. Delivering a cached answer never
    // moves this forward, even when a wait asks again and again.
    checked_at: Option<Instant>,
    pub image: Option<Arc<Image>>,
    // The ticket-based Device::read API is separate from iOS AX.
    pub latest: Option<Screen>,
}

pub(super) struct Image {
    pub picture: rotation::Picture,
    // Until the consumer has checked the foreground and its live policy,
    // only the number and timestamp exist here. The PNG belongs to the caller.
    accepted: OnceLock<Instant>,
}

impl Image {
    // The caller cannot start looking until delivery. Only give it that
    // time when changes since the original request can still veto input.
    pub(super) fn named(&self) -> rotation::Picture {
        let mut picture = self.picture;
        if picture.watch.is_some()
            && let Some(&accepted) = self.accepted.get()
        {
            picture.asked = accepted;
        }
        picture
    }
}

/// A delivery acknowledgement cannot keep an obsolete capture alive or
/// accept a later picture. Only the reader owns the strong link.
#[derive(Clone, Default)]
pub(in crate::control) struct Images(Arc<std::sync::Mutex<std::sync::Weak<Image>>>);

impl Images {
    pub(in crate::control) fn watch(&self, id: ShotId) -> Option<PictureWatch> {
        let current = self.0.lock().unwrap().upgrade()?;
        current.picture.watch.filter(|_| current.picture.id == id)
    }

    pub(in crate::control) fn holds(&self, id: ShotId) -> bool {
        self.0
            .lock()
            .unwrap()
            .upgrade()
            .is_some_and(|image| image.picture.id == id && image.accepted.get().is_some())
    }

    pub(in crate::control) fn accept(&self, shot: &Shot) {
        let current = self.0.lock().unwrap().upgrade();
        if let Some(image) = current
            && image.picture.id == shot.id
        {
            image.accepted.get_or_init(Instant::now);
        }
    }
}

/// A reading that goes on while the worker does other things.
pub(super) struct Pending {
    pub(super) number: u64,
    front: Front,
    began: Instant,
    asked_at: SystemTime,
    task: JoinHandle<Result<RawScreen, Fault>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Reader {
    // The explicit result scan takes the place of the post-input refresh,
    // including when it fails. Keep the subscription and any direct veto.
    pub(super) fn defer_refresh(&mut self) {
        if let Some(due) = self.plan.as_mut().and_then(|plan| plan.due.as_mut()) {
            *due = Instant::now() + IDLE;
        }
    }

    pub(super) fn is_following(&self) -> bool {
        self.plan.is_some()
    }

    /// Opening the AX channel starts a query immediately, even when the
    /// caller prepares a keyboard before awaiting the reply.
    fn ax(&mut self, device: &mut impl Device, quick: bool) -> TreeReading {
        self.state.checked_at = Some(Instant::now());
        device.read_tree(quick)
    }

    fn publish_image(
        &mut self,
        png: Vec<u8>,
        asked: Instant,
        way: Option<Orientation>,
        aspect: Option<f64>,
        watch: Option<PictureWatch>,
    ) -> Shot {
        self.state.checked_at = Some(asked);
        self.captures += 1;
        let id = ShotId(self.captures);
        let image = Arc::new(Image {
            picture: rotation::Picture {
                id,
                asked,
                way,
                aspect,
                watch,
            },
            accepted: OnceLock::new(),
        });
        *self.images.0.lock().unwrap() = Arc::downgrade(&image);
        self.state.image = Some(image);
        Shot {
            id,
            orientation: way,
            png,
        }
    }

    pub(super) fn checking_picture(&self) -> bool {
        self.managed
            && self
                .state
                .image
                .as_ref()
                .is_some_and(|image| image.accepted.get().is_none())
    }

    pub(super) fn stop(&mut self) {
        self.plan = None;
        self.state = OhandState::default();
        self.sample = None;
    }

    pub(super) fn forget(&mut self) {
        self.stop();
        self.pending = None;
    }
}

impl<C: Connect> Worker<C> {
    pub(in crate::control) fn images(&self) -> Images {
        self.reader.images.clone()
    }

    /// A veto invalidates both kinds of screen evidence. Keep the last
    /// trusted AX root so another stale process answer cannot bless a new one.
    pub(super) fn discard_screen(&mut self) {
        self.reader.state.layouts.invalidate(PadGone::Veto);
        self.discard_view();
    }

    // A preflight sample has no target yet. It cannot discard another
    // app's saved layout, but no current screen evidence may survive.
    pub(super) fn discard_view(&mut self) {
        self.reader.verify_front = true;
        self.reader.state.ax = None;
        self.reader.state.image = None;
        self.reader.state.latest = None;
        self.reader.sample = None;
        self.button = None;
    }

    /// A stale monitor can go on naming the previous app indefinitely.
    /// Retain its identity so a heartbeat or layout change cannot restart AX.
    pub(super) fn block_screen(&mut self) {
        self.discard_screen();
        if let Some(plan) = &mut self.reader.plan {
            plan.due = None;
        }
    }

    pub(super) fn screen_blocked(&self) -> bool {
        self.reader
            .plan
            .as_ref()
            .is_some_and(|plan| plan.due.is_none())
    }

    /// Compare only within one reconciled foreground generation. A layout
    /// change alone cannot justify a new AX app name.
    pub(super) fn trusted_root(&self, view: &snapshot::View) -> Option<u64> {
        self.app_label
            .filter(|(source, changes, _)| (*source, *changes) == (view.source, view.app_changes))
            .map(|(_, _, mark)| mark)
    }

    /// A known protected label is a veto, never proof of an app's identity.
    /// AX labels are localized and must not be compared to a bundle suffix.
    pub(super) fn protected_root(&self, raw: &RawTree) -> bool {
        let Some(name) = raw.app_name.as_deref() else {
            return false;
        };
        if self.keep_out.is_empty() {
            return false;
        }
        let apps = self.known_apps.lock().unwrap_or_else(|e| e.into_inner());
        self.keep_out.iter().any(|id| {
            id.eq_ignore_ascii_case(name)
                || apps.iter().any(|app| {
                    id.eq_ignore_ascii_case(&app.bundle_id) && app.name.eq_ignore_ascii_case(name)
                })
        })
    }

    pub(super) fn follow_screen(&mut self, scope: Option<Arc<Refresh>>, input: bool) {
        let previous = self.reader.plan.take();
        let Some(scope) = scope else { return };
        if self.look_after.is_some() || self.handed_over {
            return;
        }
        // An input or a picture awaiting acceptance cannot lift a direct
        // veto. Only a checked foreground or a switch can do that.
        if self.reader.verify_front
            && let Some(mut plan) = previous.filter(|plan| plan.due.is_none())
        {
            plan.scope = scope;
            self.reader.plan = Some(plan);
            return;
        }
        if self.protected_seen {
            return;
        }
        let front = self
            .device
            .as_mut()
            .and_then(Device::fronts)
            .and_then(|rx| foreground(&rx.borrow()));
        let now = Instant::now();
        let due = if input && self.reader.state.image.is_none() {
            self.keys_until.unwrap_or(now).max(now) + AFTER_INPUT
        } else {
            self.reader.state.checked_at.unwrap_or(now) + IDLE
        };
        self.reader.plan = Some(Plan {
            scope,
            front,
            due: Some(due),
        });
    }

    /// Called only by the idle branch of the connection worker. In particular
    /// there is no independently running scanner to race a tap or a password.
    pub(super) fn reader_wake(&mut self) -> impl Future<Output = bool> + Send + use<C> {
        let alarm = self.reader.plan.as_mut().and_then(|plan| {
            let mut fronts = self.device.as_mut()?.fronts()?;
            fronts.has_changed().ok()?;
            let now = foreground(&fronts.borrow_and_update());
            let awaiting_list = |seen: &Foreground| {
                !seen.moving
                    && matches!(seen.front, Front::App(_) | Front::Home)
                    && self
                        .device
                        .as_ref()
                        .and_then(Device::front_revision)
                        .is_none_or(|r| {
                            r.screen.is_none()
                                || r.unclear
                                || r.provisional
                                || r.last.as_deref() != Some(&seen.front)
                        })
            };
            if plan.due.is_none() {
                // Keep the vetoed identity through gaps, movement and even
                // a tentative switch that falls back to the old foreground.
                let Some(new) = now.as_ref().filter(|new| {
                    !new.moving
                        && matches!(new.front, Front::App(_) | Front::Home | Front::Locked)
                        && plan.front.as_ref().is_none_or(|old| old.front != new.front)
                }) else {
                    return Some(Alarm::Switch(fronts, now));
                };
                if awaiting_list(new) {
                    return Some(Alarm::Reconcile(fronts));
                }
            }
            if plan.front != now {
                // First publication after connecting can reconcile the
                // caller's own scan. It is not a second app launch.
                if plan.front.is_some() || plan.due.is_none() {
                    self.reader.state.ax = None;
                    self.button = None;
                    // Moving and settled publications can describe the same
                    // picture. Keep the original watch and deadline, even if
                    // its matching process list has yet to arrive.
                    let keep = plan.due.is_some()
                        && plan
                            .front
                            .as_ref()
                            .zip(now.as_ref())
                            .is_some_and(|(old, new)| {
                                old.front == new.front
                                    && old.since == new.since
                                    && matches!(new.front, Front::App(_))
                            })
                        && self
                            .reader
                            .state
                            .image
                            .as_ref()
                            .and_then(|i| i.picture.watch)
                            .zip(self.device.as_ref().and_then(Device::front_revision))
                            .is_some_and(|(old, rev)| {
                                let current = rev.picture_watch();
                                current == old || current.repeats_only(old)
                            });
                    if !keep {
                        self.reader.state.image = None;
                        plan.due = Some(Instant::now() + DRAWN);
                    }
                }
                plan.front = now;
            }
            // Settling can finish before the independent process list is
            // reconciled. Keep the event due and let the next notification
            // wake us. Never run AX on a timer while the baseline is missing.
            let deadline = plan.due?;
            if deadline > Instant::now() {
                return Some(Alarm::Deadline(fronts, plan.front.clone(), deadline));
            }
            if plan.front.as_ref().is_some_and(awaiting_list) {
                return Some(Alarm::Reconcile(fronts));
            }
            Some(Alarm::Due)
        });
        async move {
            match alarm {
                None => return std::future::pending().await,
                Some(Alarm::Due) => return true,
                Some(Alarm::Reconcile(mut fronts)) => {
                    let _ = fronts.changed().await;
                }
                Some(Alarm::Switch(fronts, before)) => switched(fronts, before).await,
                Some(Alarm::Deadline(fronts, before, deadline)) => {
                    // Re-evaluate the monitor at the deadline before consuming the event.
                    tokio::select! {
                        () = switched(fronts, before) => {}
                        () = sleep_until(deadline) => {}
                    }
                }
            }
            false
        }
    }

    // Missing coverage for a speculative refresh vetoes the view. A
    // confirmed foreground (including another allowed app) says nothing
    // about the saved Calculator geometry. Locks, policy vetoes and
    // conflicting or lost foreground evidence still invalidate it.
    fn discard_refresh(&mut self) {
        if self.news().is_some_and(|heard| {
            matches!(heard.front, Front::Home | Front::App(_))
                && self.allowed(&heard.front).is_ok()
                && self
                    .device
                    .as_ref()
                    .and_then(Device::front_revision)
                    .is_some_and(|rev| !rev.unclear && rev.last.as_deref() == Some(&heard.front))
        }) {
            self.discard_view();
        } else {
            self.discard_screen();
        }
    }

    /// Never count an unattended screen as seen. One scan is enough. If
    /// its provenance cannot be established, leave the next read to a caller.
    pub(super) async fn refresh_screen(
        &mut self,
        jobs: &mut mpsc::Receiver<Job>,
        rests: &mut Rests,
    ) {
        let Some(plan) = self.reader.plan.as_mut() else {
            return;
        };
        plan.due = Some(Instant::now() + IDLE);
        let scope = plan.scope.clone();
        let before = plan.front.clone();
        let Some(fronts) = self.device.as_mut().and_then(Device::fronts) else {
            return;
        };
        if self.quiet_since.is_some()
            || self.handed_over
            || self.film.as_ref().is_some_and(Film::is_paused)
            || !self.held.is_empty()
            || self.keys_until.is_some_and(|until| until > Instant::now())
            || self.look_after.is_some()
            || self.reader.pending.is_some()
            || self.device.as_ref().is_some_and(Device::is_reading_stuck)
            || self.doubt.load(Ordering::Acquire)
            || self.unread.iter().any(|turn| turn.has_left())
        {
            return;
        }
        let Some(keep_out) = (scope.rules)() else {
            self.reader.stop();
            return;
        };
        self.keep_out = keep_out.clone();
        if let Some(device) = &mut self.device {
            device.protect_apps(&keep_out);
        }
        if before
            .as_ref()
            .is_some_and(|seen| seen.front == Front::Locked || self.allowed(&seen.front).is_err())
        {
            self.block_screen();
            return;
        }
        let Some(view) = self.monitored_screen() else {
            self.discard_refresh();
            return;
        };
        if self.may_show().is_err()
            || self.is_flickering()
            || before
                .as_ref()
                .is_none_or(|old| old.front != view.front || old.moving)
        {
            return;
        }
        let how = Read {
            quick: true,
            reader: scope.reader.clone(),
            keep_out,
            ..Read::default()
        };
        let began = Instant::now();
        // A listener change interrupts the operation even while AX is
        // silent. The device owns STOP cleanup on cancellation. Never retry
        // here or fall back to an unsolicited screenshot.
        let closing = self.closing.clone();
        let video = match self.device.as_mut().and_then(Device::changes) {
            Some(_) => match self.watched_still() {
                Some(watch) => Some(watch),
                None => return,
            },
            None => None,
        };
        let baseline = self.trusted_root(&view);
        // Only a matching public read may wait for the speculative scan.
        // Keep the original queue order and let any second job preempt it.
        let mut joined = None;
        let mut interrupted = None;
        let turned = Arc::new(OnceLock::new());
        let result = tokio::select! {
            biased;
            () = closed(closing) => None,
            Some(tx) = rests.recv() => {
                self.handed_over = true;
                self.reader.stop();
                let _ = tx.send(self.release().await);
                None
            }
            () = switched(fronts, before) => None,
            job = async {
                let job = jobs.recv().await?;
                if began.elapsed() < STILL_GOOD && may_join(&job, &how) {
                    joined = Some((job, Instant::now()));
                    tokio::select! {
                        more = jobs.recv() => more,
                        () = sleep_until(began + STILL_GOOD) => None,
                    }
                } else {
                    Some(job)
                }
            } => {
                interrupted = Some(job);
                None
            }
            answer = async {
                self.reader.state.checked_at = Some(began);
                let reading = self.device.as_mut()?.refresh_tree(turned.clone());
                let raw = timeout(self.limits.read, reading).await.ok()?.ok()?;
                // Once a replacement has arrived the old map cannot authorize
                // input, even if a caller preempts the closing app check.
                self.reader.state.ax = None;
                let previous = self.button.take();
                if self.protected_root(&raw) || baseline.is_some_and(|label| label != raw.app_mark()) {
                    self.block_screen();
                    return None;
                }
                if !raw.has_ended {
                    return None;
                }
                // Two apps can have the same display name. When any app is
                // protected, check an independent list before publishing.
                if baseline.is_none() || self.reader.verify_front || !how.keep_out.is_empty() {
                    self.reader.verify_front = true;
                    let direct = self.device.as_mut()?.ask_front();
                    let actual = timeout(self.limits.call, direct).await.ok()?.ok()?;
                    if actual == Front::Locked || self.allowed(&actual).is_err() {
                        self.block_screen();
                        return None;
                    }
                    if actual != view.front {
                        // An allowed app can still contradict the monitor.
                        // Its stale revision cannot vouch for a saved pad.
                        self.discard_screen();
                        return None;
                    }
                }
                if video.is_some() {
                    sleep(PICTURE_AFTER).await;
                }
                Some((raw, previous))
            } => answer,
        };
        let arrival = joined.map(|(job, at)| {
            let turn = Arc::downgrade(&job.turn);
            admit(&mut self.waiting, self.limits.queue_length, job);
            (turn, at)
        });
        if let Some(job) = interrupted {
            if let Some(job) = job {
                admit(&mut self.waiting, self.limits.queue_length, job);
            }
            return;
        }
        // Deliberately do not update the foreground answers, input deadline,
        // known screen IDs or last caller's acknowledgement on this path.
        let Some((raw, previous)) = result else {
            self.discard_refresh();
            return;
        };
        if (scope.rules)().as_ref() != Some(&how.keep_out) {
            self.discard_screen();
            return;
        }
        let label = (view.source, view.app_changes, raw.app_mark());
        let mut tree = Tree::new(raw, true, Some(&view.front));
        if matches!(&view.front, Front::App(id) if id == crate::elements::CALCULATOR) {
            self.reader.state.layouts.check_pad(&tree);
        }
        if !self.same_video(Some(began), &video) || self.monitored_screen().as_ref() != Some(&view)
        {
            self.discard_refresh();
            return;
        }
        // A silent change found by the correction also vetoes the old
        // button. An unattended read can never select a replacement.
        self.button = previous.filter(|button| button.screen.agrees(&tree));
        if !tree.is_app_list()
            && let Some(mut snapshot) = self.remember_view(&how, &mut tree, Some(view), began)
        {
            self.app_label = Some(label);
            self.reader.verify_front = false;
            snapshot.refreshed = true;
            if let Some((turn, arrival)) = arrival
                && turned.get().is_some_and(|at| *at >= arrival)
                && tree.screen.orientation.is_some()
                && began.elapsed() <= STILL_GOOD
            {
                snapshot.joined = Some(turn);
            }
            self.reader.state.ax = Some(snapshot);
        }
    }

    /// The kind and the value come early, the identifiers later. With `quick`, nobody waits
    /// for those.
    pub(super) fn start_reading(&mut self, quick: bool) -> Result<TreeReading, Reason> {
        let lost = || Reason::Phone(Fault::Lost("not connected".into()));
        Ok(self
            .reader
            .ax(self.device.as_mut().ok_or_else(lost)?, quick))
    }

    fn picture_revision(&self) -> Option<crate::control::FrontRevision> {
        let rev = self.device.as_ref()?.front_revision()?;
        rev.screen?;
        if rev.unclear
            || rev.provisional
            || !matches!(rev.last.as_deref(), Some(Front::App(_) | Front::Home))
        {
            return None;
        }
        Some(rev)
    }

    pub(super) fn picture_watch(&self) -> Option<PictureWatch> {
        Some(self.picture_revision()?.picture_watch())
    }

    fn picture_note(&mut self, stage: &'static str) {
        if let Some(device) = &mut self.device {
            device.note(stage.into());
        }
    }

    pub(super) async fn capture(&mut self, wait: Duration) -> Result<Shot, Reason> {
        Box::pin(self.take_picture(wait, false, None)).await
    }

    pub(super) async fn capture_request(
        &mut self,
        wait: Duration,
        compare: Option<PictureWatch>,
    ) -> Result<Shot, Reason> {
        self.take_picture(wait, self.reader.managed, compare).await
    }

    // A private sample spanning a repeat is veto evidence only. Keep the
    // old watch so this sample cannot authorize a tap without a new proof.
    fn comparison_watch(&self, old: Option<PictureWatch>) -> Option<PictureWatch> {
        let Some(old) = old else {
            return self.picture_watch();
        };
        let rev = self.device.as_ref()?.front_revision()?;
        let now = rev.picture_watch();
        (now.single_repeat(old)
            || (now == old && rev.screen.is_some() && !rev.provisional && !rev.unclear))
            .then_some(old)
    }

    async fn take_picture(
        &mut self,
        wait: Duration,
        retry: bool,
        compare: Option<PictureWatch>,
    ) -> Result<Shot, Reason> {
        self.may_show()?;
        let until = Instant::now() + self.limits.settle.min(FIRST_NEWS);
        if self.reader.managed
            && let Some(device) = &mut self.device
        {
            device.resume_screen_events();
            if let Some(mut fronts) = device.fronts()
                && fronts.borrow().is_none()
            {
                // On reconnect the first process list can land during the
                // final pre-down query and advance the dispatch epoch. Take
                // the picture after reconciliation, never rebase a tap.
                if let Ok(Ok(first)) =
                    tokio::time::timeout_at(until, fronts.wait_for(Option::is_some)).await
                    && let Some(heard) = first.as_ref()
                {
                    self.may_be_shown(heard.front.clone())?;
                }
            }
        }
        // A moving publication can precede the replacement process list.
        // Let it bind the watch before requesting pixels, never afterwards.
        if retry
            && let Some(mut fronts) = self.device.as_mut().and_then(Device::fronts)
            && fronts
                .borrow_and_update()
                .as_ref()
                .is_some_and(|h| h.moving_since.is_some())
            && let Some(pending) = self.device.as_ref().and_then(Device::front_revision)
            && pending.tracks_app
            && pending.screen.is_none()
            && !pending.unclear
            && !pending.provisional
            && matches!(pending.last.as_deref(), Some(Front::App(_)))
        {
            let original = pending.epoch();
            while Instant::now() < until {
                self.still_wanted()?;
                match tokio::time::timeout_at(until, fronts.changed()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => return Err(Reason::ScreenMoved),
                    Err(_) => break,
                }
                let current = self
                    .device
                    .as_ref()
                    .and_then(Device::front_revision)
                    .ok_or(Reason::ScreenMoved)?;
                if current.epoch() != original {
                    return Err(Reason::ScreenMoved);
                }
                if current.screen.is_some() {
                    break;
                }
            }
        }
        // Retry only a missed direction, stale dimensions or a layout-only
        // notification. A different app epoch (even a round trip), loss of
        // the watch or two conflicting directions exhausts this request.
        let epoch = |worker: &Self| {
            let rev = worker.picture_revision()?;
            Some((rev.source, rev.app_changes, rev.last?))
        };
        let original = retry.then(|| epoch(self)).flatten();
        let mut pinned = None;
        for attempt in 0..PICTURE_TRIES {
            if attempt > 0 {
                let Some((_, _, front)) = &original else {
                    break;
                };
                self.hold(NOTICE).await?;
                if epoch(self) != original {
                    self.picture_note("capture epoch changed");
                    break;
                }
                self.may_show()?;
                self.allowed(front)?;
                self.still_shows(front).await?;
                if epoch(self) != original {
                    self.picture_note("capture epoch changed");
                    break;
                }
                self.picture_note("capture retry");
            }
            let watch = self
                .reader
                .managed
                .then(|| self.comparison_watch(compare))
                .flatten();
            if compare.is_some() && watch.is_none() {
                return Err(Reason::MayBeCovered);
            }
            let asked = Instant::now();
            let way = self.orientation_now().await;
            if attempt > 0 && (way.is_none() || pinned.is_some() && way != pinned) {
                self.picture_note("capture direction changed");
                break;
            }
            if attempt > 0 && (epoch(self) != original || self.comparison_watch(compare) != watch) {
                self.picture_note("capture watch changed");
                break;
            }
            let image = ask!(self, wait, capture()).map_err(Reason::Phone)?;
            if !is_whole_png(&image) {
                return Err(Reason::Phone(Fault::Failed(
                    "the iPhone sent a broken image".into(),
                )));
            }
            if let Some(film) = &self.film {
                film.has_size_of(&image);
            }
            let mut after = self.orientation_now().await;
            // A missing reply is not a turn. Ask once more under the same watch,
            // never after a conflicting direction or an interruption.
            if after.is_none()
                && way.is_some()
                && watch.is_some()
                && self.comparison_watch(compare) == watch
            {
                after = self.orientation_now().await;
            }
            if way.is_some() && after.is_some() && after != way {
                self.picture_note("capture direction changed");
                break;
            }
            pinned = way.or(after);
            if after != way {
                self.picture_note("capture direction missing");
                continue;
            }
            if watch.is_some() && self.comparison_watch(compare) != watch {
                self.picture_note("capture watch changed");
                continue;
            }
            let image = match Self::display_picture(image, way).await {
                Err(Reason::ScreenMoved) => {
                    self.picture_note("capture dimensions changed");
                    continue;
                }
                result => result?,
            };
            if attempt > 0 {
                let Some((_, _, front)) = &original else {
                    break;
                };
                self.still_shows(front).await?;
                if epoch(self) != original {
                    self.picture_note("capture epoch changed");
                    break;
                }
            }
            // Turning a native portrait buffer can take another frame.
            if watch.is_some() && self.comparison_watch(compare) != watch {
                self.picture_note("capture watch changed");
                continue;
            }
            let aspect = crate::control::picture::size(&image)
                .filter(|(w, h)| *w > 0 && *h > 0)
                .map(|(w, h)| f64::from(h) / f64::from(w));
            self.look_after = None;
            return Ok(self.reader.publish_image(image, asked, way, aspect, watch));
        }
        self.reader.state.image = None;
        Err(Reason::ScreenMoved)
    }

    pub(super) async fn display_picture(
        mut image: Vec<u8>,
        way: Option<Orientation>,
    ) -> Result<Vec<u8>, Reason> {
        use crate::control::picture;
        if let (Some(direction), Some((w, h))) = (way, picture::size(&image)) {
            if direction.is_landscape() && w < h {
                image = tokio::task::spawn_blocking(move || picture::display(&image, direction))
                    .await
                    .ok()
                    .flatten()
                    .ok_or_else(|| {
                        Reason::Phone(Fault::Failed("the picture could not be turned".into()))
                    })?;
            } else if direction == Orientation::Portrait && w > h {
                return Err(Reason::ScreenMoved);
            }
        }
        Ok(image)
    }

    pub(super) async fn begin_reading(&mut self) -> Result<Pending, Reason> {
        self.may_show()?;
        let began = Instant::now();
        let front = self.front_or_unclear().await?;
        let device = self
            .device
            .as_mut()
            .ok_or_else(|| Reason::Phone(Fault::Lost("not connected".into())))?;
        self.reader.readings += 1;
        Ok(Pending {
            number: self.reader.readings,
            front,
            began,
            asked_at: SystemTime::now(),
            task: tokio::spawn(device.read()),
        })
    }

    /// `None` when the phone is still answering after `wait`.
    pub(super) async fn finish_reading(
        &mut self,
        pending: &mut Pending,
        wait: Duration,
    ) -> Result<Option<Screen>, Reason> {
        let over = over(self.turn.clone(), self.closing.clone());
        let result = tokio::select! {
            biased;
            () = over => return Err(self.why(Reason::Interrupted)),
            result = timeout(wait, &mut pending.task) => result,
        };
        let Ok(result) = result else {
            return Ok(None);
        };
        let result = result.unwrap_or_else(|e| Err(Fault::Failed(e.to_string())));
        self.note(&result);
        self.unreadable = matches!(result, Err(Fault::Unsupported));
        let raw = result.map_err(Reason::NoScreen)?;
        if !raw.is_sound() {
            let fault = Fault::Failed("the iPhone sent a broken list of elements".into());
            return Err(Reason::NoScreen(fault));
        }
        let after = self.front_after(&pending.front, pending.began).await?;
        let kept_out = |front: &&Front| self.allowed(front).is_err();
        let front = if let Some(front) = [&pending.front, &after].into_iter().find(kept_out) {
            // Either may have been read.
            front.clone()
        } else if after == pending.front {
            after
        } else {
            if let Some(device) = &self.device {
                device.unclear(crate::control::UnclearKind::ReadChanged);
            }
            Front::Unclear("the app changed during the reading".into())
        };
        // With apps to keep out of, nobody gets to know what one of them may show.
        let is_unclear = matches!(front, Front::Unclear(_)) && !self.keep_out.is_empty();
        let is_private = is_unclear || self.allowed(&front).is_err();
        Ok(Some(Screen {
            reading: pending.number,
            front,
            size: raw.size,
            elements: raw.elements.into_iter().filter(|_| !is_private).collect(),
            covered: raw.covered.filter(|_| !is_private),
            asked_at: pending.asked_at,
        }))
    }

    pub(super) fn remember(&mut self, screen: &Screen) {
        if self
            .reader
            .state
            .latest
            .as_ref()
            .is_none_or(|l| l.reading < screen.reading)
        {
            self.reader.state.latest = Some(screen.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn only_the_current_picture_records_its_first_acceptance() {
        let mut reader = Reader::default();
        let images = reader.images.clone();
        let rejected = reader.publish_image(vec![1, 2, 3], Instant::now(), None, None, None);
        let pending = || {
            reader
                .state
                .image
                .as_ref()
                .unwrap()
                .accepted
                .get()
                .is_none()
        };
        assert!(pending());
        sleep(Duration::from_secs(245)).await;
        assert!(pending());

        let accepted = reader.publish_image(vec![4, 5], Instant::now(), None, None, None);
        images.accept(&rejected);
        assert!(
            reader
                .state
                .image
                .as_ref()
                .unwrap()
                .accepted
                .get()
                .is_none()
        );
        let first = Instant::now();
        images.accept(&accepted);
        sleep(Duration::from_millis(42)).await;
        images.accept(&accepted);
        assert!(images.holds(accepted.id));
        assert!(!images.holds(rejected.id));
        assert_eq!(
            reader.state.image.as_ref().unwrap().accepted.get(),
            Some(&first)
        );
        reader.state.image = None;
        images.accept(&accepted);
        assert!(images.0.lock().unwrap().upgrade().is_none());
    }

    #[test]
    #[ignore]
    fn perf_t3_suite_reader_accept_no_png_copy() {
        let mut reader = Reader::default();
        crate::control::perf_t3("accept 4MiB", || {
            let shot = reader.publish_image(vec![42; 4 << 20], Instant::now(), None, None, None);
            let at = std::time::Instant::now();
            reader.images.accept(std::hint::black_box(&shot));
            let elapsed = at.elapsed();
            assert!(reader.images.holds(shot.id));
            elapsed
        });
    }

    #[test]
    fn only_a_live_complete_read_in_the_same_scope_can_join() {
        let how = Read {
            quick: true,
            reader: "reader".into(),
            ..Default::default()
        };
        let make = |request: Read| Job {
            ask: Ask::Tree(request, TreeUse::Screen, oneshot::channel().0),
            refresh: Some(Arc::new(Refresh {
                reader: how.reader.clone(),
                rules: Box::new(|| Some(vec![])),
            })),
            learning: None,
            layouts: None,
            connection: 0,
            permit: None,
            keep_out: vec![],
            turn: Arc::new(Turn::new(Arc::default())),
        };
        let mut job = make(how.clone());
        assert!(may_join(&job, &how));
        job.turn.change(Turn::LEFT);
        assert!(!may_join(&job, &how));
        job = make(how.clone());
        job.refresh = None;
        assert!(!may_join(&job, &how));
        for other in [
            Read {
                quick: false,
                ..how.clone()
            },
            Read {
                reader: "other".into(),
                ..how.clone()
            },
            Read {
                keep_out: vec!["private".into()],
                ..how.clone()
            },
            Read {
                is_part: true,
                ..how.clone()
            },
            Read {
                is_result: true,
                ..how.clone()
            },
            Read {
                gone: vec!["old".into()],
                ..how.clone()
            },
        ] {
            assert!(!may_join(&make(other), &how));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn measured_refresh_keeps_the_direction_reply_for_only_the_joining_read() {
        use crate::{
            cli::{calls::Calls, session},
            control::{
                Say,
                iphone::{
                    Bench, IPhone,
                    synthetic::{CALC, Phone},
                },
            },
            serve::desk,
        };
        use std::sync::atomic::AtomicUsize;

        // The synthetic service supplies one direction with every AX dump.
        // Calls records any additional standalone orientation request.
        struct Delayed(Phone, Arc<AtomicUsize>);
        impl Connect for Delayed {
            type Device = IPhone;

            async fn connect(&mut self, say: Say<'_>) -> Result<IPhone, Fault> {
                let mut phone = self.0.connect(say).await?;
                phone.bench = Some(Box::new(Bench {
                    turns: self.1.clone(),
                    delay: Duration::from_millis(100),
                    ..Default::default()
                }));
                Ok(phone)
            }
        }

        async fn check(mut connect: impl Connect, calls: Calls, turns: Arc<AtomicUsize>) {
            let mut device = connect.connect(&|_| {}).await.unwrap();
            device.resume_screen_events();
            device
                .fronts()
                .unwrap()
                .wait_for(Option::is_some)
                .await
                .unwrap();
            sleep(Duration::from_millis(500)).await;
            let stamp = Arc::new(OnceLock::new());
            let reading = device.refresh_tree(stamp.clone());
            assert!(stamp.get().is_none());
            assert_eq!(
                reading.await.unwrap().orientation,
                Some(Orientation::Portrait)
            );
            assert_eq!(stamp.get(), Some(&Instant::now()));
            assert_eq!(turns.swap(0, Ordering::Relaxed), 1);
            calls.clear();

            let (_close, closing) = watch::channel(false);
            let mut w = Worker::new(
                connect,
                Limits::default(),
                watch::Sender::new(Link::Connecting),
                closing,
                Arc::new(Mutex::new(true)),
                Arc::new(Hub::new()),
            );
            w.device = Some(device);
            w.reader.managed = true;
            w.trust_events = true;
            w.deadline = Instant::now() + Duration::from_secs(10);
            let scope = Arc::new(Refresh {
                reader: "42".into(),
                rules: Box::new(|| Some(vec![])),
            });
            w.follow_screen(Some(scope.clone()), false);
            let how = Read {
                quick: true,
                reader: scope.reader.clone(),
                ..Default::default()
            };
            let (tx, mut jobs) = mpsc::channel(1);
            let (_rests, mut rests) = mpsc::unbounded_channel();
            let (answer, _rx) = oneshot::channel();
            let start = Instant::now();
            {
                let mut refresh = Box::pin(w.refresh_screen(&mut jobs, &mut rests));
                assert!(futures_util::poll!(&mut refresh).is_pending());
                tokio::time::advance(Duration::from_millis(50)).await;
                tx.send(read_job(how.clone(), scope, answer)).await.unwrap();
                refresh.await;
            }
            w.turn = Some(w.waiting.pop_front().unwrap().turn);
            let (first, _) = w.read_view(how.clone(), false).await.unwrap();
            assert_eq!(first.screen.orientation, Some(Orientation::Portrait));
            assert!(!first.told.is_set());
            first.told.set();
            let log = calls.since(start);
            assert_eq!(log.iter().filter(|c| c.call == "read elements").count(), 1);
            assert!(!log.iter().any(|c| c.call == "ask orientation"));
            assert_eq!(turns.load(Ordering::Relaxed), 1);

            // A later delivery still has to recheck the direction.
            w.turn = Some(Arc::new(Turn::new(Arc::default())));
            let (next, _) = w.read_view(how, false).await.unwrap();
            assert_eq!(turns.load(Ordering::Relaxed), 2);
            assert_ne!(first.screen_id, next.screen_id);
            assert!(!next.told.is_set());
            let log = calls.since(start);
            assert!(!log.iter().any(|c| c.call == "read elements"));
            assert_eq!(
                log.iter().filter(|c| c.call == "ask orientation").count(),
                1
            );
            w.device.as_mut().unwrap().release().await;
        }

        let calls = Calls::default();
        let phone = Phone::new(Some(CALC));
        let turns = Arc::new(AtomicUsize::new(0));
        let cli = session::measured(
            Delayed(phone.clone(), turns.clone()),
            Default::default(),
            calls.clone(),
        );
        check(cli, calls, turns).await;
        assert_eq!(phone.counts().input, 0);

        let calls = Calls::default();
        let phone = Phone::new(Some(CALC));
        let turns = Arc::new(AtomicUsize::new(0));
        let server = desk::measured(
            Delayed(phone.clone(), turns.clone()),
            Default::default(),
            Default::default(),
            calls.clone(),
        );
        check(server, calls, turns).await;
        assert_eq!(phone.counts().input, 0);
    }

    fn read_job(
        how: Read,
        scope: Arc<Refresh>,
        answer: oneshot::Sender<crate::control::TreeReply>,
    ) -> Job {
        Job {
            ask: Ask::Tree(how, TreeUse::Screen, answer),
            refresh: Some(scope),
            learning: None,
            layouts: None,
            connection: 0,
            permit: None,
            keep_out: vec![],
            turn: Arc::new(Turn::new(Arc::default())),
        }
    }

    #[tokio::test(start_paused = true)]
    #[ignore]
    async fn perf_t3_suite_synthetic_rtt_rpc_savings() {
        use crate::control::iphone::{
            Bench,
            synthetic::{CALC, Phone},
        };
        for ms in [0, 20, 100, 300] {
            let delay = Duration::from_millis(ms);
            let mut phone = Phone::new(Some(CALC));
            let mut device = phone.connect(&|_| {}).await.unwrap();
            device.resume_screen_events();
            device
                .fronts()
                .unwrap()
                .wait_for(Option::is_some)
                .await
                .unwrap();
            sleep(Duration::from_millis(500)).await;
            let (_close, closing) = watch::channel(false);
            let mut w = Worker::new(
                phone.clone(),
                Limits::default(),
                watch::Sender::new(Link::Connecting),
                closing,
                Arc::new(Mutex::new(true)),
                Arc::new(Hub::new()),
            );
            w.device = Some(device);
            w.shows = true;
            let _view = w.film.as_ref().unwrap().watch();
            let scope = Arc::new(Refresh {
                reader: "42".into(),
                rules: Box::new(|| Some(vec![])),
            });
            let (tx, mut jobs) = mpsc::channel(1);
            let (_rests, mut rests) = mpsc::unbounded_channel();
            let mut quick = Vec::new();
            let mut idle = Vec::new();
            let mut counts = None;
            for _ in 0..110 {
                tokio::task::yield_now().await;
                w.reader.state.ax = None;
                w.reader.managed = true;
                w.trust_events = true;
                w.deadline = Instant::now() + Duration::from_secs(10);
                w.device.as_mut().unwrap().bench = Some(Box::new(Bench {
                    delay,
                    ..Default::default()
                }));
                w.follow_screen(Some(scope.clone()), false);
                let how = Read {
                    quick: true,
                    reader: scope.reader.clone(),
                    ..Default::default()
                };
                let (answer, _rx) = oneshot::channel();
                let job = read_job(how.clone(), scope.clone(), answer);
                let start = Instant::now();
                {
                    let mut refresh = Box::pin(w.refresh_screen(&mut jobs, &mut rests));
                    assert!(futures_util::poll!(&mut refresh).is_pending());
                    if ms > 0 {
                        tokio::time::advance(delay / 2).await;
                    }
                    tx.send(job).await.unwrap();
                    refresh.await;
                }
                let job = w.waiting.pop_front().unwrap();
                w.turn = Some(job.turn);
                let (tree, _) = w.read_view(std::hint::black_box(how), false).await.unwrap();
                quick.push(start.elapsed());
                assert_eq!(tree.elements[0].name.as_deref(), Some("42"));
                assert!(!tree.told.is_set());
                tree.told.set();
                let b = w.device.as_mut().unwrap().bench.as_mut().unwrap();
                let reads = (b.ax, b.turns.load(Ordering::Relaxed));
                let scene = watch::Sender::new(Scene {
                    is_still: true,
                    changed: Some(Instant::now()),
                    settled: Some(Instant::now()),
                });
                b.scene = Some(scene.clone());
                let start = Instant::now();
                let last = {
                    let mut observe = Box::pin(w.observe_turn(None));
                    assert!(futures_util::poll!(&mut observe).is_pending());
                    tokio::time::advance((delay / 2).max(Duration::from_millis(1))).await;
                    scene.send_modify(|s| s.settled = Some(Instant::now()));
                    observe.await
                };
                let first = start.elapsed();
                sleep_until(last + Duration::from_secs(1)).await;
                let start = Instant::now();
                let mut second = Box::pin(w.observe_turn(Some(last)));
                let _ = timeout(Duration::from_secs(2), &mut second).await;
                drop(second);
                let b = w.device.as_ref().unwrap().bench.as_ref().unwrap();
                idle.push(
                    first
                        + if b.confirms > 2 {
                            start.elapsed()
                        } else {
                            Duration::ZERO
                        },
                );
                let current = (reads, b.confirms, b.turns.load(Ordering::Relaxed) - reads.1);
                assert_eq!(current, ((1, 1), 2, 1));
                if let Some(old) = counts {
                    assert_eq!(old, current);
                }
                counts = Some(current);
                assert_eq!(phone.counts().input, 0);
            }
            eprintln!("RTT {ms} (AX, turns), confirms, idle turns {counts:?}");
            for (label, v) in [("quick", quick), ("idle", idle)] {
                let mut times = v.into_iter();
                crate::control::perf_t3(label, || times.next().unwrap());
            }
            w.device.as_mut().unwrap().release().await;
        }
    }
}
