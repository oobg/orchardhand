//! One more try from the start, when nothing clearly spoke against a tap that
//! had not begun: a sign of life came late, or the picture was restless.
//! Nothing from before counts then. The app is asked for, the screen is read
//! and the permission is asked for anew, and every check comes once more.
//! Another app, Home, a lock or a touch always ends the request instead.
use super::{batch::TapEvents, *};
use crate::control::{Break, FrontRevision, RepeatWhy, TapFrame};

/// What a delivered result still was when its Clear was chosen.
#[derive(Clone)]
pub(super) struct ClearStart {
    revision: FrontRevision,
    picture: TapFrame,
    stream: Changes,
}

/// The row that a result belongs to.
pub(super) struct RowEnd {
    since: Option<FrontRevision>,
    expect: Expect,
    app_mark: u64,
    way: Option<Orientation>,
}

impl RowEnd {
    pub(super) fn of(end: &SequenceEnd) -> Self {
        Self {
            since: end.since.clone(),
            expect: end.expect.clone(),
            app_mark: end.app_mark,
            way: end.way,
        }
    }

    /// What came after the last tap began. Its points are spent, so only the
    /// app matters, not the layout. `None` if nobody listened all the time.
    fn broken_by(&self, now: Option<&FrontRevision>) -> Option<Option<(Break, bool)>> {
        let (old, now) = (self.since.as_ref()?, now?);
        let events = TapEvents::new(Some(old), true).from_now(Some(old));
        Some(events.broken_by(now, &self.expect))
    }
}

impl ClearStart {
    /// What the iPhone told since then, and whether it speaks against a tap.
    /// The keys may have moved with any layout that came in between.
    fn broken_by(&self, now: &FrontRevision, expect: &Expect) -> Option<(Break, bool)> {
        let old = &self.revision;
        let events = TapEvents::new(Some(old), true).from_now(Some(old));
        let layouts = |rev: &FrontRevision| rev.changes - rev.app_changes;
        let broken = events.broken_by(now, expect);
        if layouts(now) != layouts(old) && broken.is_none_or(|(_, is_clear)| !is_clear) {
            return Some((Break::Layout, true));
        }
        broken
    }
}

/// The still screen that the new reading began on.
pub(super) struct Again {
    picture: TapFrame,
    scene: Scene,
    stream: Changes,
    surface: Option<(Front, tree::Size)>,
}

impl<C: Connect> Worker<C> {
    /// The launch to go on with, if it may be read once more.
    pub(super) fn may_start_over(
        &mut self,
        since: &TapEvents,
        expect: &Expect,
    ) -> Option<TapEvents> {
        let revision = self.device.as_ref().and_then(Device::front_revision);
        let broken = revision
            .as_ref()
            .and_then(|rev| since.broken_by(rev, expect));
        let may = self.nothing_sent()
            && revision.is_some()
            && self.cold.as_ref().is_some_and(|cold| cold.pad.is_none())
            && broken.is_none_or(|(_, is_clear)| !is_clear);
        self.skip(CalculatorSkip::Again(broken.map(|(why, _)| why), may));
        may.then(|| since.from_now(revision.as_ref()))
    }

    fn nothing_sent(&self) -> bool {
        !self.touched
            && self.held.is_empty()
            && !self.protected_seen
            && self.switcher.is_none()
            && self.reached.is_none()
            && self.go_on().is_ok()
    }

    // Permission, the direction and every picture or reading from before.
    fn forget_evidence(&mut self) {
        self.interruption = None;
        self.discard_view();
        self.reader.state.layouts.forget(PadGone::ReadAgain);
        self.prepared_view = None;
        self.prepared_direction = None;
        self.reading_view = None;
        self.pending_tap = None;
        self.keypad_contact = None;
        self.just_seen = None;
        self.answered = None;
        self.checking = None;
        self.told = None;
    }

    /// Ask for the app again before anything is read. Afterwards the launch
    /// is where it was when its animation ended.
    pub(super) async fn start_over(
        &mut self,
        mut events: TapEvents,
        expect: &Expect,
    ) -> Result<(), Reason> {
        self.forget_evidence();
        if let Some(cold) = &mut self.cold {
            cold.start_over();
        }
        Box::pin(self.close_launch(&mut events, expect, Instant::now())).await?;
        // One lost beat shows twice, late itself and as a hole before the next
        // one. Nothing was read yet, so this answer is the new beginning.
        let revision = self.device.as_ref().and_then(Device::front_revision);
        let rev = revision.as_ref().ok_or(Reason::Interrupted)?;
        match events.broken_by(rev, expect) {
            Some((_, true)) => return Err(Reason::Interrupted),
            Some(_) => events = events.from_now(Some(rev)),
            None => {}
        }
        self.opened = Some(events);
        Ok(())
    }

    /// Where the first try begins. `None` if the screen is not the prepared one
    /// any more, and then there is no second try.
    pub(super) fn clear_start(&mut self) -> Option<ClearStart> {
        let (_, stream) = self.watched_still()?;
        let device = self.device.as_ref()?;
        let start = ClearStart {
            revision: device.front_revision()?,
            picture: device.tap_frame(),
            stream,
        };
        // Everything up to here has to belong to the prepared view.
        let is_same = self.prepared_view.is_some() && self.monitored() == self.prepared_view;
        is_same.then_some(start)
    }

    /// Only for a comparison that failed without news: the detector saw
    /// something, single pixels differ, or the last picture was not finished in
    /// time, but the result still looks the same. Without a picture, the new
    /// reading has to find out.
    pub(super) fn may_look_again(&mut self, start: &ClearStart, expect: &Expect) -> bool {
        let why = self.repeat_why.take();
        let Some(device) = &mut self.device else {
            return false;
        };
        let now = device.front_revision();
        let broken = now.as_ref().and_then(|now| start.broken_by(now, expect));
        let is_live = device
            .changes()
            .is_some_and(|live| start.stream.same_channel(&live) && live.has_changed().is_ok());
        let picture = device.tap_frame();
        let looks_same = match picture {
            TapFrame::Missing => why == Some(RepeatWhy::NoPicture),
            _ => seen::looks_same(&start.picture, &picture),
        };
        let may = self.nothing_sent()
            && now.is_some()
            && matches!(
                why,
                Some(
                    RepeatWhy::View
                        | RepeatWhy::Picture
                        | RepeatWhy::NoPicture
                        | RepeatWhy::Unproven
                        | RepeatWhy::Scene
                        | RepeatWhy::Age
                )
            )
            && is_live
            && looks_same
            && broken.is_none_or(|(_, is_clear)| !is_clear);
        self.skip(CalculatorSkip::Again(broken.map(|(why, _)| why), may));
        may
    }

    /// Like for a Clear without any result before it, but with the same
    /// checks after permission as for a launch. The reading comes after this.
    /// The view that everything goes by from here on is newer than `start`,
    /// so what came before it has to be accounted for first.
    pub(super) async fn look_again(
        &mut self,
        start: &ClearStart,
        expect: &Expect,
    ) -> Result<snapshot::View, Reason> {
        self.forget_evidence();
        let until = self.deadline.min(Instant::now() + self.limits.fresh);
        self.ask_for(expect).await?;
        loop {
            if let Some(view) = self.monitored()
                && let Some((scene, stream)) = self.watched_still()
                && scene
                    .last_moved()
                    .is_none_or(|at| at.elapsed() >= seen::PAD_QUIET)
                && let Some(picture) = self.picture_now()
            {
                let now = self.device.as_ref().and_then(Device::front_revision);
                let broken = start.broken_by(&now.ok_or(Reason::Interrupted)?, expect);
                if let Some((why, true)) = broken {
                    self.skip(CalculatorSkip::Again(Some(why), false));
                    return Err(Reason::Interrupted);
                }
                if !seen::looks_same(&start.picture, &picture) {
                    self.skip(CalculatorSkip::Repeat(RepeatWhy::Picture));
                    return Err(Reason::ScreenMoved);
                }
                self.judge(view.front.clone(), expect)?;
                self.prepare(Input::Touch).await?;
                self.prepared_view = Some(view.clone());
                self.check_prepared_view()?;
                self.again = Some(Again {
                    picture,
                    scene,
                    stream,
                    surface: self.device.as_ref().and_then(Device::input_surface),
                });
                self.verify_launch = true;
                return Ok(view);
            }
            if Instant::now() >= until {
                return Err(Reason::Interrupted);
            }
            self.keypad_beat(until).await?;
        }
    }

    /// The listener lost track after the last tap, but nothing that it told
    /// speaks against the result. Nothing is ever tapped again for that.
    pub(super) fn may_read_result_again(&mut self, row: &RowEnd, why: &Unread) -> bool {
        if !matches!(why, Unread::Refused(Reason::ScreenMoved))
            || self.result_issue != Some(ResultIssue::Monitor)
        {
            return false;
        }
        let now = self.device.as_ref().and_then(Device::front_revision);
        let broken = row.broken_by(now.as_ref());
        let may = matches!(broken, Some(None | Some((_, false))))
            && !self.protected_seen
            && self.held.is_empty()
            && self.go_on().is_ok();
        let broken = broken.flatten().map(|(why, _)| why);
        self.skip(CalculatorSkip::ResultAgain(broken, may));
        may
    }

    /// A reading of its own, closed by a direct question about the app. It
    /// has to be the same Calculator, and everything since the last tap still
    /// counts. Otherwise nothing of it is used.
    pub(super) async fn read_result_again(
        &mut self,
        how: Read,
        row: &RowEnd,
        why: Unread,
    ) -> Result<(Tree, Option<Front>), Unread> {
        self.reading_view = None;
        self.prepared_view = None;
        let (tree, front) = self.read(how, None).await?;
        let now = self.device.as_ref().and_then(Device::front_revision);
        let broken = row.broken_by(now.as_ref());
        let is_same = tree.has_ended()
            && front.as_ref().is_some_and(|f| is_expected(f, &row.expect))
            && tree.app_mark() == row.app_mark
            && row.way.is_some()
            && tree.screen.orientation == row.way
            && matches!(broken, Some(None | Some((_, false))));
        if !is_same {
            let broken = broken.flatten().map(|(why, _)| why);
            self.skip(CalculatorSkip::ResultAgain(broken, true));
            return Err(why);
        }
        self.result_issue = None;
        Ok((tree, front))
    }

    /// After permission: the direction, the app and the lock. The picture
    /// comes last, and once more right before the finger goes down.
    pub(super) async fn verify_again(&mut self, expect: &Expect) -> Result<(), Reason> {
        let way = self.orientation_now().await;
        self.pin_direction(way)?;
        self.ask_for(expect).await?;
        let until = Instant::now() + PICTURE_AFTER;
        while self.picture_now().is_none() && Instant::now() < until {
            self.check_prepared_view()?;
            self.hold(NOTICE).await?;
        }
        Ok(())
    }

    pub(super) fn check_again(&mut self) -> Result<(), Reason> {
        if self.again.is_none() {
            return Ok(());
        }
        let now = self.picture_now();
        let live = self.device.as_mut().and_then(Device::changes);
        let surface = self.device.as_ref().and_then(Device::input_surface);
        let is_same = self.again.as_ref().is_some_and(|again| {
            live.is_some_and(|live| {
                again.stream.same_channel(&live)
                    && live.has_changed().is_ok()
                    && *live.borrow() == again.scene
            }) && now.is_some_and(|now| seen::looks_same(&again.picture, &now))
                && surface == again.surface
        });
        is_same.then_some(()).ok_or(Reason::ScreenMoved)
    }
}
