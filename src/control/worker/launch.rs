//! A cold Calculator launch, from the reply to the first finger down.
//!
//! What this waits for overlaps: the animation, the direct answer about the
//! app and the reading of the screen. So none of it is proof by itself. A
//! reading only counts while the screen stood still from before it began to
//! its end, and the app, the lock, the direction and the picture are checked
//! again after permission. How long the launch took never makes a tap safe or
//! unsafe. Old evidence is replaced instead, until [`GIVE_UP`].
use super::{seen::FrameMark, *};
use crate::control::{
    FrontRevision, LaunchStop, LaunchTrace, LaunchWait, NoUse, OpenedBy, PadKept, TapFrame,
};

/// The direct list can name the app that was left for a moment.
const ASK_AGAIN: Duration = POLL;
/// From the launch reply until the first tap. Whatever is read or asked again
/// has to fit into this, too.
const GIVE_UP: Duration = Duration::from_secs(10);
/// Readings that may be dropped because the screen still moved.
const DROPPED: u32 = 2;

#[derive(Default)]
pub(super) struct Cold {
    replied: Option<Instant>,
    /// The one that is out, and when it was asked.
    question: Option<(Question, Instant)>,
    ask_at: Option<Instant>,
    retried: bool,
    settle_by: Option<Instant>,
    give_up_at: Option<Instant>,
    was_late: bool,
    waits_for: Option<LaunchWait>,
    /// What the last look found wrong.
    looked: Option<LaunchStop>,
    /// The size that the points belong to.
    screen: Option<tree::Size>,
    /// The last answer still named Home.
    at_home: bool,
    answered: Option<Answered>,
    watch: Option<Watch>,
    last: Option<FrameMark>,
    /// What the listener knew when the question went out and when it was
    /// answered. Only tells why an answer was of no use.
    asked_on: Option<FrontRevision>,
    /// Where the log of the listener began for this launch. Only tells what
    /// came in between when the launch stops.
    pub(super) since: Option<batch::TapEvents>,
    heard_on: Option<FrontRevision>,
    /// What the chosen points were read from.
    pub(super) pad: Option<Box<layout::Pad>>,
    pub(super) trace: LaunchTrace,
}

/// Calculator, when that was asked, and the epoch of the listener that this
/// answer belongs to.
type Answered = (Front, Instant, Option<(u64, u64, u64)>);

/// The screen that a reading began on. It can only refuse a tap.
struct Watch {
    scene: Scene,
    stream: Changes,
    /// From before the reading began, if the decoder had one by then. Only
    /// a pad that was read on a known picture is kept for the next launch.
    start: Option<TapFrame>,
    /// `None` until the decoder has one. Renewed once after the reading.
    picture: Option<TapFrame>,
    /// Once not a single pixel changed during a whole reading, none may
    /// change until the tap either.
    exact: Option<FrameMark>,
}

/// What the screen is now, compared with the one that was read.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Look {
    Same,
    /// It moves, or its picture is not here yet.
    Waits,
    Changed,
}

impl Cold {
    pub(super) fn begin(&mut self, replied: Instant, settle_by: Instant) {
        self.replied = Some(replied);
        self.settle_by = Some(settle_by);
        self.give_up_at = Some(replied + GIVE_UP);
        self.trace.dropped.get_or_insert(0);
        self.trace.redraws.get_or_insert(0);
        self.trace.app_asked.get_or_insert(0);
        self.trace.app_unused.get_or_insert_default();
    }

    fn no_use(&mut self, why: NoUse) {
        self.trace.app_unused.get_or_insert_default().add(why);
    }

    pub(super) fn has_begun(&self) -> bool {
        self.replied.is_some()
    }

    fn since(&self) -> Option<u32> {
        let ms = self.replied?.elapsed().as_millis();
        Some(u32::try_from(ms).unwrap_or(u32::MAX))
    }

    fn opened(&mut self, by: OpenedBy) {
        if self.trace.opened_by.is_none() {
            self.trace.opened_ms = self.since();
            self.trace.opened_by = Some(by);
        }
    }

    pub(super) fn reads(&mut self) {
        self.trace.text_ms = self.since();
    }

    /// Only what was measured stays.
    pub(super) fn start_over(&mut self) {
        *self = Self {
            replied: self.replied,
            settle_by: self.settle_by,
            give_up_at: self.give_up_at,
            trace: self.trace,
            ..Self::default()
        };
    }

    pub(super) fn chosen(&mut self, tree: &Tree, settle_by: Option<Instant>) {
        self.screen = Some(tree.screen.clone());
        self.pad = layout::Pad::read(tree);
        self.trace.chosen_ms = self.since();
        self.trace.late = settle_by.map(|at| Instant::now() >= at);
    }
}

impl<C: Connect> Worker<C> {
    pub(super) fn starts_cold(&self, app: &Launch) -> bool {
        app.ready
            && app.app == crate::elements::CALCULATOR
            && !app.restarts()
            && app.link.is_none()
            && self.reached.is_none()
            && self.tracks.batch.is_some()
            && self.reader.managed
            && self.reader.state.layouts.enabled()
    }

    pub(super) fn tell_launch(&self) {
        let trace = self.cold.as_ref().map(|cold| cold.trace).or(self.warm);
        if let Some(trace) = trace {
            self.skip(CalculatorSkip::Launch(trace));
        }
    }

    /// A launch that ended before the first tap, whatever the stage.
    pub(super) fn tell_stopped_launch(&mut self, reason: &Reason) {
        let mut stop = LaunchStop::of(reason);
        if let Some(cold) = &mut self.cold {
            stop = match stop {
                LaunchStop::NoAnswer if cold.was_late => LaunchStop::TimeLimit,
                LaunchStop::Moved => cold.looked.unwrap_or(stop),
                stop => stop,
            };
            if stop == LaunchStop::TimeLimit {
                cold.trace.waited_for = cold.waits_for;
            }
        }
        self.launch_trace().stop = Some(stop);
        self.tell_launch();
        if let Some(since) = self.cold.as_ref().and_then(|cold| cold.since.as_ref()) {
            let rev = self.device.as_ref().and_then(Device::front_revision);
            let app = Expect::App(crate::elements::CALCULATOR.into());
            let broken = rev.and_then(|rev| since.broken_by(&rev, &app));
            self.skip(CalculatorSkip::Again(broken.map(|(why, _)| why), false));
        }
    }

    /// The limit is for the way to the first tap, not for what comes after
    /// the launch has stopped.
    pub(super) fn launch_ends(&mut self) {
        let is_late = self.launch_is_late();
        if let Some(cold) = &mut self.cold {
            (cold.was_late, cold.give_up_at) = (is_late, None);
        }
    }

    pub(super) fn launch_is_late(&self) -> bool {
        let limit = self.cold.as_ref().and_then(|cold| cold.give_up_at);
        limit.is_some_and(|at| Instant::now() >= at)
    }

    pub(super) fn launch_limit(&self) -> Instant {
        let limit = self.cold.as_ref().and_then(|cold| cold.give_up_at);
        limit.map_or(self.deadline, |at| at.min(self.deadline))
    }

    pub(super) fn launch_waits_for(&mut self, what: LaunchWait) {
        if let Some(cold) = &mut self.cold {
            cold.waits_for = Some(what);
        }
    }

    pub(super) fn launch_trace(&mut self) -> &mut LaunchTrace {
        match &mut self.cold {
            Some(cold) => &mut cold.trace,
            None => self.warm.get_or_insert_default(),
        }
    }

    /// An answer to one of the questions after permission.
    pub(super) fn asks_in_launch(&mut self) {
        if let Some(cold) = &mut self.cold {
            *cold.trace.app_asked.get_or_insert(0) += 1;
        }
    }

    pub(super) fn no_use_in_launch(&mut self, why: NoUse) {
        if let Some(cold) = &mut self.cold {
            cold.no_use(why);
        }
    }

    fn front_epoch(&self) -> Option<(u64, u64, u64)> {
        Some(self.device.as_ref()?.front_revision()?.epoch())
    }

    /// Ask for the app while everything else goes on. The answer ends the
    /// listener's own wait too, which otherwise takes seconds after the last
    /// notification. A change in between spends the question, not the launch.
    async fn keep_asking(
        &mut self,
        events: &mut batch::TapEvents,
        expect: &Expect,
    ) -> Result<Option<Front>, Reason> {
        let now = Instant::now();
        if let Some(listener) = self.monitored()
            && let Some(cold) = &mut self.cold
            && is_expected(&listener.front, expect)
            && cold.trace.listener_ms.is_none()
        {
            cold.trace.listener_ms = cold.since();
        }
        let revision = self.device.as_ref().and_then(Device::front_revision);
        let epoch = revision.as_ref().map(FrontRevision::epoch);
        let since = |old: &Option<FrontRevision>| match (old, &revision) {
            (Some(old), Some(now)) => now.no_use_since(old),
            _ => NoUse::Listener,
        };
        let Some(cold) = &mut self.cold else {
            return Ok(None);
        };
        // News after an answer needs a newer one before the listener settles.
        let is_old = cold.answered.as_ref().is_some_and(|(.., of)| *of != epoch);
        if is_old && cold.question.is_none() && cold.ask_at.is_none() {
            cold.answered = None;
            cold.ask_at = Some(now);
            cold.no_use(since(&cold.heard_on));
        }
        if cold.ask_at.is_some_and(|at| at <= now) {
            cold.ask_at = None;
            let question = self.question()?;
            if let Some(cold) = &mut self.cold {
                cold.question = Some((question, now));
                cold.asked_on.clone_from(&revision);
            }
            self.asks_in_launch();
            return Ok(None);
        }
        let Some((mut question, asked)) = cold.question.take_if(|(q, _)| q.is_finished()) else {
            return Ok(None);
        };
        let answer = self.answer(&mut question, NOTICE).await?;
        let Some(cold) = &mut self.cold else {
            return Ok(None);
        };
        match answer {
            Some(Ok(front)) if is_expected(&front, expect) => {
                cold.at_home = false;
                cold.answered = Some((front.clone(), asked, epoch));
                cold.heard_on = revision;
                Ok(Some(front))
            }
            Some(Ok(front)) => {
                let rev = self.device.as_ref().and_then(Device::front_revision);
                if front == Front::Home
                    && rev.is_some_and(|rev| {
                        events.retry_home(&rev, expect) || events.may_lag(&rev, expect)
                    })
                    && let Some(cold) = &mut self.cold
                {
                    cold.ask_at = Some(now + ASK_AGAIN);
                    cold.at_home = true;
                    cold.no_use(NoUse::Home);
                    return Ok(None);
                }
                Ok(Some(front))
            }
            Some(Err(Fault::ForegroundChanged)) | None => {
                cold.ask_at = Some(now + NOTICE);
                cold.no_use(match since(&cold.asked_on) {
                    // Nothing but this answer tells of it.
                    NoUse::Old => NoUse::News,
                    why => why,
                });
                Ok(None)
            }
            Some(Err(fault @ (Fault::Slow | Fault::Failed(_)))) if !cold.retried => {
                cold.no_use(match fault {
                    Fault::Slow => NoUse::Slow,
                    _ => NoUse::Failed,
                });
                cold.retried = true;
                cold.ask_at = Some(now);
                Ok(None)
            }
            Some(Err(fault)) => Err(Reason::Phone(fault)),
        }
    }

    /// Whether the iPhone told of this app since the launch. That is no
    /// reason to read anything while there are apps to keep out. Then the app
    /// has to be asked for first.
    pub(super) fn launch_named(&self, events: &batch::TapEvents, expect: &Expect) -> bool {
        let Some(cold) = &self.cold else {
            return false;
        };
        let may_read = self.keep_out.is_empty() || cold.trace.opened_by == Some(OpenedBy::Answer);
        may_read
            && self
                .device
                .as_ref()
                .and_then(Device::front_revision)
                .is_some_and(|rev| events.named(&rev, expect))
    }

    /// What the launch brought to the front. Either the iPhone tells of it
    /// or it says so when asked, whichever comes first.
    pub(super) async fn launch_front(
        &mut self,
        events: &mut batch::TapEvents,
        expect: &Expect,
        began: Instant,
    ) -> Result<Front, Reason> {
        if let Some(cold) = &mut self.cold
            && cold.question.is_none()
        {
            cold.ask_at.get_or_insert(Instant::now());
        }
        events.asking = true;
        self.launch_waits_for(LaunchWait::App);
        loop {
            let named = self
                .news()
                .is_some_and(|heard| heard.since >= began && is_expected(&heard.front, expect))
                && self.launch_named(events, expect);
            if named && let Some(cold) = &mut self.cold {
                cold.opened(OpenedBy::Notice);
                let front = expected_front(expect);
                self.saw(front.clone(), began);
                return Ok(front);
            }
            if let Some(front) = Box::pin(self.keep_asking(events, expect)).await? {
                if is_expected(&front, expect)
                    && let Some(cold) = &mut self.cold
                {
                    cold.opened(OpenedBy::Answer);
                }
                self.saw(front.clone(), began);
                return Ok(front);
            }
            self.keypad_beat(Instant::now() + NOTICE).await?;
        }
    }

    /// Until the launch animation is over for the motion detector. Single
    /// pixels may still be refined then, sometimes for seconds.
    pub(super) async fn launch_settles(
        &mut self,
        events: &mut batch::TapEvents,
        expect: &Expect,
    ) -> Result<(), Reason> {
        // A reading that begins on a moving screen is of no use. A picture
        // that is late can still come during the reading.
        let until = self.launch_limit();
        let mut still_since = None;
        loop {
            Box::pin(self.keep_asking(events, expect)).await?;
            let is_still = self.scene().is_none_or(|scene| {
                scene.is_still
                    && scene
                        .last_moved()
                        .is_none_or(|at| at.elapsed() >= seen::PAD_QUIET)
            });
            let since = *still_since.get_or_insert_with(Instant::now);
            if !is_still {
                still_since = None;
            }
            let has_picture = matches!(
                self.device.as_ref().map(Device::tap_frame),
                None | Some(TapFrame::Unsupported)
            ) || self.last_picture().is_some();
            if is_still && (has_picture || since.elapsed() >= PICTURE_CALM) {
                break;
            }
            self.launch_waits_for(match is_still {
                true => LaunchWait::Picture,
                false => LaunchWait::Still,
            });
            self.keypad_beat(until).await?;
        }
        let moved = self.scene().and_then(|scene| scene.last_moved());
        if let Some(cold) = &mut self.cold
            && cold.trace.still_ms.is_none()
        {
            cold.trace.still_ms = cold.since();
            cold.trace.stopped_ms = moved.and_then(|at| {
                let ms = at.saturating_duration_since(cold.replied?).as_millis();
                u32::try_from(ms).ok()
            });
        }
        Ok(())
    }

    /// The direct answer that a reading may begin on, if nothing came since.
    pub(super) fn answered_launch(&self) -> Option<(Front, Instant)> {
        let (front, asked, epoch) = self.cold.as_ref()?.answered.as_ref()?;
        (*epoch == self.front_epoch() && asked.elapsed() <= self.limits.settle)
            .then(|| (front.clone(), *asked))
    }

    /// What the screen came to rest on. No later picture may have come, so
    /// this can only be what a newer one is compared with.
    fn last_picture(&mut self) -> Option<TapFrame> {
        let (scene, _) = self.watched_still()?;
        let frame = self.device.as_ref()?.tap_frame();
        match &frame {
            TapFrame::Current { came, .. }
                if Some(*came) >= scene.last_moved() && *came <= Instant::now() =>
            {
                Some(frame)
            }
            _ => None,
        }
    }

    /// What the screen shows now. That holds either because the picture is
    /// this new, or because the decoder knows that none came after it. The
    /// app in front is asked for separately, so news about that, which often
    /// repeats after the picture, does not make the picture any older.
    pub(super) fn picture_now(&mut self) -> Option<TapFrame> {
        let (scene, _) = self.watched_still()?;
        let device = self.device.as_ref()?;
        if let Some(frame) = seen::current(device, scene) {
            return Some(frame);
        }
        let frame = self.last_picture()?;
        let TapFrame::Current { came, .. } = &frame else {
            return None;
        };
        let device = self.device.as_ref()?;
        // Packets that go on coming say nothing about that. The decoder may
        // not have got to them yet.
        let is_last = came.elapsed() < seen::PAD_QUIET || device.stationary_frame(*came);
        is_last.then_some(frame)
    }

    /// Right before a reading begins.
    pub(super) fn watch_launch(&mut self) {
        let stream = self.device.as_mut().and_then(Device::changes);
        let picture = self.last_picture();
        let Some(cold) = &mut self.cold else {
            return;
        };
        cold.reads();
        // Losing the detector never ends what it was watched for.
        let Some(stream) = stream else {
            return;
        };
        let scene = *stream.borrow();
        cold.watch = Some(Watch {
            scene,
            stream,
            start: picture.clone(),
            picture,
            exact: None,
        });
    }

    /// Read, and take the answer about the app whenever it comes. Another app
    /// or a lock ends the reading at once, and nothing of it is used.
    pub(super) async fn read_while_asking(
        &mut self,
        mut reading: TreeReading,
        events: &mut batch::TapEvents,
        expect: &Expect,
    ) -> Result<Result<Result<RawTree, Unread>, tokio::time::error::Elapsed>, Unread> {
        let until = Instant::now() + self.limits.read;
        self.launch_waits_for(LaunchWait::Reading);
        loop {
            if self.launch_is_late() {
                return Err(Unread::Refused(Reason::TooSlow));
            }
            tokio::select! {
                biased;
                () = over(self.turn.clone(), self.closing.clone()) => {
                    return Err(Unread::Refused(Reason::Interrupted));
                }
                result = tokio::time::timeout_at(until, &mut reading) => return Ok(result),
                () = sleep(NOTICE) => {}
            }
            let front = self.keep_asking(events, expect).await;
            if let Some(front) = front.map_err(Unread::Refused)?
                && let Err(reason) = self.judge(front, expect)
            {
                self.skip(CalculatorSkip::Taps(TapsStop::Reconcile));
                return Err(Unread::Refused(reason));
            }
        }
    }

    /// The first answer about the app from after the launch.
    pub(super) async fn answer_launch(
        &mut self,
        events: &mut batch::TapEvents,
        expect: &Expect,
    ) -> Result<(), Reason> {
        let replied = self.cold.as_ref().and_then(|cold| cold.replied);
        let replied = replied.ok_or(Reason::Interrupted)?;
        if self
            .answered_launch()
            .is_some_and(|(front, asked)| asked >= replied && is_expected(&front, expect))
        {
            let rev = self.device.as_ref().and_then(Device::front_revision);
            events.answered(rev.as_ref());
            return Ok(());
        }
        self.close_launch(events, expect, replied).await.map(drop)
    }

    /// Goes by a saved pad from here on, as long as every pixel stays.
    pub(super) fn goes_by(&mut self, frame: FrameMark) -> bool {
        let is_there =
            !self.moved_while_reading() && self.picture_now().and_then(seen::mark) == Some(frame);
        let Some(cold) = self.cold.as_mut().filter(|_| is_there) else {
            return false;
        };
        let Some(watch) = &mut cold.watch else {
            return false;
        };
        watch.exact = Some(frame);
        cold.trace.pad = Some(PadKept::Reused);
        cold.trace.chosen_ms = cold.since();
        true
    }

    /// The app once more, asked after the reading ended. The launch window
    /// limits how long a list may go on naming Home, not how old the launch is.
    pub(super) async fn close_launch(
        &mut self,
        events: &mut batch::TapEvents,
        expect: &Expect,
        ended: Instant,
    ) -> Result<Front, Reason> {
        let settle_by = self.cold.as_ref().and_then(|cold| cold.settle_by);
        let until = (Instant::now() + self.limits.fresh)
            .max(settle_by.unwrap_or(ended))
            .min(self.launch_limit());
        self.launch_waits_for(LaunchWait::App);
        if let Some(cold) = &mut self.cold {
            cold.at_home = false;
            if cold.question.is_none() {
                cold.ask_at = Some(Instant::now());
            }
        }
        loop {
            if let Some(front) = self.keep_asking(events, expect).await? {
                let is_later = self
                    .cold
                    .as_ref()
                    .and_then(|cold| cold.answered.as_ref())
                    .is_some_and(|(_, asked, _)| *asked >= ended);
                if !is_expected(&front, expect) || is_later {
                    // From here on, Home means that somebody left again.
                    let rev = self.device.as_ref().and_then(Device::front_revision);
                    events.answered(rev.as_ref());
                    self.saw(front.clone(), ended);
                    return self.judge_launch(front, expect);
                }
                if let Some(cold) = &mut self.cold {
                    cold.ask_at = Some(Instant::now());
                    cold.no_use(NoUse::Early);
                }
            }
            let now = Instant::now();
            if self.at_home() && settle_by.is_some_and(|at| now >= at) {
                return self.judge_launch(Front::Home, expect);
            }
            if now >= until {
                return Err(Reason::TooSlow);
            }
            let left = settle_by.map(|at| at.saturating_duration_since(now));
            let left = left.filter(|left| !left.is_zero());
            self.hold(left.unwrap_or(NOTICE).min(NOTICE / 4)).await?;
        }
    }

    pub(super) fn at_home(&self) -> bool {
        self.cold.as_ref().is_some_and(|cold| cold.at_home)
    }

    pub(super) fn judge_launch(&mut self, front: Front, expect: &Expect) -> Result<Front, Reason> {
        self.judge(front.clone(), expect)
            .inspect_err(|_| self.skip(CalculatorSkip::Taps(TapsStop::Reconcile)))?;
        Ok(front)
    }

    fn note_pixels(&mut self) -> Option<FrameMark> {
        let now = self.picture_now().and_then(seen::mark);
        let cold = self.cold.as_mut()?;
        if let Some(now) = now {
            if cold.last.is_some_and(|last| last != now) {
                cold.trace.redraws = Some(cold.trace.redraws.unwrap_or(0) + 1);
                cold.trace.redrawn_ms = cold.since();
            }
            cold.last = Some(now);
        }
        now
    }

    /// Whether the screen that was read is still there. Compare what it
    /// shows, because the encoder keeps refining a screen that stands still.
    pub(super) fn look_at_launch(&mut self) -> Look {
        let (look, why) = self.compare_launch();
        if let Some(cold) = &mut self.cold {
            cold.looked = why;
            match why {
                Some(LaunchStop::Motion) => cold.waits_for = Some(LaunchWait::Still),
                Some(LaunchStop::NoPicture) => cold.waits_for = Some(LaunchWait::Picture),
                _ => {}
            }
        }
        look
    }

    fn compare_launch(&mut self) -> (Look, Option<LaunchStop>) {
        let same = (Look::Same, None);
        let changed = |why| (Look::Changed, Some(why));
        self.note_pixels();
        let now = self.picture_now();
        let live = self.device.as_mut().and_then(Device::changes);
        let Some(watch) = self.cold.as_ref().and_then(|cold| cold.watch.as_ref()) else {
            return same;
        };
        let Some(live) =
            live.filter(|live| watch.stream.same_channel(live) && live.has_changed().is_ok())
        else {
            return changed(LaunchStop::Channel);
        };
        let scene = *live.borrow();
        let has_settled = scene == watch.scene
            || scene
                .last_moved()
                .is_some_and(|at| at.elapsed() >= seen::PAD_QUIET);
        if !scene.is_still || !has_settled {
            return (Look::Waits, Some(LaunchStop::Motion));
        }
        match (&watch.picture, now) {
            (None, _) if scene == watch.scene => same,
            (None, _) => changed(LaunchStop::Motion),
            (Some(_), None) => (Look::Waits, Some(LaunchStop::NoPicture)),
            (Some(old), Some(now)) => match seen::looks_same(old, &now) {
                false => changed(LaunchStop::Picture),
                true if watch.exact.is_some() && seen::mark(now) != watch.exact => {
                    changed(LaunchStop::Refined)
                }
                true => same,
            },
        }
    }

    /// The screen moved while it was read, so the points may be anywhere.
    pub(super) fn moved_while_reading(&mut self) -> bool {
        let live = self.device.as_mut().and_then(Device::changes);
        let watch = self.cold.as_ref().and_then(|cold| cold.watch.as_ref());
        watch.is_some_and(|watch| {
            live.is_none_or(|live| {
                !watch.stream.same_channel(&live)
                    || live.has_changed().is_err()
                    || *live.borrow() != watch.scene
            })
        })
    }

    /// The listener usually settles during the reading of a cold launch. Its
    /// view belongs to that reading as long as nothing moved since before it
    /// began, because the app was asked for after it ended.
    pub(super) fn view_of_launch(&mut self, read: &Tree) -> Option<snapshot::View> {
        let is_same = self.cold.as_ref()?.watch.is_some() && !self.moved_while_reading();
        let view = self.prepared_view.clone().filter(|_| is_same)?;
        self.app_label = Some((view.source, view.app_changes, read.app_mark()));
        Some(view)
    }

    pub(super) fn picture_of_launch(&mut self) -> Option<(TapFrame, Changes)> {
        let read = self.cold.as_ref()?.watch.as_ref()?.picture.clone();
        let (_, stream) = self.watched_still()?;
        Some((self.picture_now().or(read)?, stream))
    }

    /// Whether another reading may replace one that the screen moved under.
    pub(super) fn drop_reading(&mut self) -> bool {
        if self.scene().is_none() {
            return false;
        }
        let Some(cold) = &mut self.cold else {
            return false;
        };
        let dropped = cold.trace.dropped.unwrap_or(0);
        if dropped >= DROPPED {
            return false;
        }
        cold.trace.dropped = Some(dropped + 1);
        true
    }

    /// Between a reading and permission, go by the newest picture of the
    /// same screen. `false` when it differs, although nothing seemed to move.
    pub(super) fn renew_picture(&mut self) -> bool {
        let look = self.look_at_launch();
        let now = self.picture_now();
        if let Some(watch) = self.cold.as_mut().and_then(|cold| cold.watch.as_mut())
            && let Some(now) = now
            && (look == Look::Same || watch.picture.is_none())
        {
            let mark = seen::mark(now.clone());
            let old = watch.picture.take().and_then(seen::mark);
            watch.exact = mark.filter(|_| mark == old);
            watch.picture = Some(now);
        }
        look != Look::Changed
    }

    /// Give a pulse or a decoder that is behind a moment. Nothing was asked
    /// yet, so this makes no answer older.
    async fn settled_look(&mut self) -> Result<Look, Reason> {
        let until = Instant::now() + self.limits.fresh;
        loop {
            self.check_prepared_view()?;
            let look = self.look_at_launch();
            if look != Look::Waits || Instant::now() >= until {
                return Ok(look);
            }
            self.hold(NOTICE).await?;
        }
    }

    /// After permission, and in this order: the same screen, its direction,
    /// the app and the lock. What changed meanwhile costs another round,
    /// because then the answers are older than the screen.
    pub(super) async fn verify_cold(&mut self, expect: &Expect) -> Result<(), Reason> {
        for _ in 0..3 {
            let look = self.settled_look().await?;
            if look == Look::Waits
                && let Err(reason) = self.layout_frame(None)
            {
                self.skip(CalculatorSkip::Frame(reason));
            }
            if look != Look::Same {
                break;
            }
            let before = self.note_pixels();
            self.launch_waits_for(LaunchWait::App);
            let way = self.orientation_now().await;
            self.pin_direction(way)?;
            self.ask_for(expect).await?;
            self.listener_catches_up(expect).await?;
            let after = self.note_pixels();
            if self.look_at_launch() == Look::Same {
                if let Some(cold) = &mut self.cold {
                    cold.trace.checked_ms = cold.since();
                }
                if self
                    .cold
                    .as_ref()
                    .is_some_and(|cold| cold.trace.pad.is_none())
                {
                    let exact = before.filter(|mark| Some(*mark) == after);
                    let kept = self.keep_pad(exact).await;
                    if let Some(cold) = &mut self.cold {
                        cold.trace.pad = Some(kept);
                    }
                }
                return Ok(());
            }
        }
        self.skip(CalculatorSkip::Row(RowWhy::FallbackFrame));
        Err(Reason::ScreenMoved)
    }

    /// The same answer settles the listener on its next beat. The taps after
    /// the first one go by it, so give it that beat.
    pub(super) async fn listener_catches_up(&mut self, expect: &Expect) -> Result<(), Reason> {
        if self.prepared_view.is_some() {
            return Ok(());
        }
        let until = Instant::now() + PICTURE_AFTER;
        while Instant::now() < until {
            if let Some(view) = self.monitored() {
                self.judge(view.front.clone(), expect)?;
                self.prepared_view = Some(view);
                break;
            }
            self.keypad_beat(until).await?;
        }
        Ok(())
    }

    /// The last look, right before the finger goes down.
    pub(super) fn check_cold(&mut self) -> Result<(), Reason> {
        let Some(cold) = &self.cold else {
            return Ok(());
        };
        // Some phones say at once what is in front, and how large it is.
        if let Some((front, screen)) = self.device.as_ref().and_then(Device::input_surface) {
            self.judge(front, &Expect::App(crate::elements::CALCULATOR.into()))?;
            if cold.screen.as_ref().is_some_and(|read| *read != screen) {
                return Err(Reason::Interrupted);
            }
        }
        if self.look_at_launch() != Look::Same {
            return Err(Reason::ScreenMoved);
        }
        Ok(())
    }

    async fn keep_pad(&mut self, exact: Option<FrameMark>) -> PadKept {
        // No motion at all since before the reading, and still what it began
        // on. The next launch has to find the very same pixels, so they must
        // not have changed throughout the last questions.
        let (scene, now) = (self.scene(), self.picture_now());
        let watch = self.cold.as_ref().and_then(|cold| cold.watch.as_ref());
        let is_same = watch.is_some_and(|watch| {
            let shown = watch.start.as_ref().zip(now.as_ref());
            scene == Some(watch.scene) && shown.is_some_and(|(old, now)| seen::looks_same(old, now))
        });
        match exact.filter(|_| is_same) {
            Some(frame) => self.learn_pad(frame).await,
            None => PadKept::Redrawn,
        }
    }
}
