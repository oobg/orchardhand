//! What the phone tells on its own about the app in front, and how far to trust it.
//!
//! News that another app came is always good enough to stop. No news only says
//! something about the time before [`Limits::news`], because news may be that late.

use super::*;
use crate::control::Heard;

/// Input stops as soon as the phone tells that something else is in front.
pub(super) struct Guard {
    pub fronts: Fronts,
    pub expect: Expect,
    /// Something else came to the front, and the event about it is out.
    pub tripped: AtomicBool,
}

impl Guard {
    /// What came to the front instead. Something unclear does not count: that may
    /// only be a keyboard, and [`Worker::is_due`] has the phone asked about it.
    pub fn other(&self) -> Option<Front> {
        let heard = self.fronts.borrow();
        let front = &heard.as_ref()?.front;
        let is_other = !matches!(front, Front::Unclear(_)) && !is_expected(front, &self.expect);
        is_other.then(|| front.clone())
    }

    /// The last sign that the phone would tell of anything else, if it still does.
    pub fn heard_at(&self) -> Option<Instant> {
        self.fronts.has_changed().ok()?;
        let heard = self.fronts.borrow();
        let heard = heard.as_ref()?;
        is_expected(&heard.front, &self.expect).then_some(heard.asked)
    }
}

impl<C: Connect> Worker<C> {
    /// Hear about other apps while an input goes out. Only for right after the
    /// right one was in front.
    pub(super) fn stay_in(&mut self, expect: &Expect) {
        let fronts = self.device.as_mut().and_then(Device::fronts);
        self.guard = fronts
            .filter(|fronts| fronts.borrow().is_some())
            .map(|fronts| Guard {
                fronts,
                expect: expect.clone(),
                tripped: AtomicBool::new(false),
            });
    }

    /// Whether the phone still tells of other apps during this input.
    pub(super) fn is_guarded(&self) -> bool {
        let at = self.guard.as_ref().and_then(Guard::heard_at);
        at.is_some_and(|at| at.elapsed() <= self.limits.unseen)
    }

    /// Everything until then went to the right app, as far as the phone told.
    pub(super) fn sure_until(&self) -> Option<Instant> {
        self.guard
            .as_ref()?
            .heard_at()?
            .checked_sub(self.limits.news)
    }

    /// Whether to ask again before more keys.
    pub(super) fn is_due(&self, checked: Instant) -> bool {
        let is_old = checked.elapsed() >= self.limits.recheck;
        let Some(guard) = &self.guard else {
            return is_old;
        };
        if self.is_guarded() {
            let is_sure = |at: Instant| at.elapsed() <= self.limits.unseen;
            return is_old && !self.sure_until().is_some_and(is_sure);
        }
        // Nobody listens any more, or something unclear is in front.
        let is_live = guard.fronts.has_changed().is_ok();
        let since = guard.fronts.borrow().as_ref().map(|heard| heard.since);
        is_old || !is_live || since.is_none_or(|since| since > checked)
    }

    /// The last news, if the phone still tells and it was clear.
    pub(super) fn news(&mut self) -> Option<Heard> {
        let fronts = self.device.as_mut()?.fronts()?;
        fronts.has_changed().ok()?;
        let heard = fronts.borrow().clone()?;
        let is_live = heard.asked.elapsed() <= self.limits.unseen;
        (is_live && !matches!(heard.front, Front::Unclear(_))).then_some(heard)
    }

    /// Since when nothing on the screen has moved. `None` while it moves, and when
    /// nobody can tell.
    fn still_since(&mut self) -> Option<Instant> {
        let changes = self.device.as_mut().and_then(Device::changes);
        let Some(changes) = changes.filter(|c| c.has_changed().is_ok()) else {
            self.seen_from = None;
            return None;
        };
        let scene = *changes.borrow();
        let from = match &self.seen_from {
            Some((known, from)) if known.same_channel(&changes) => *from,
            _ => {
                let now = Instant::now();
                self.seen_from = Some((changes, now));
                now
            }
        };
        let since = scene.changed.map_or(from, |at| at.max(from));
        scene.is_still.then_some(since)
    }

    /// Whether the last news is still true. News of a change may be on its way, but
    /// another app cannot come without the screen moving.
    pub(super) fn is_proven(&mut self) -> bool {
        let still_since = self.still_since();
        let heard = self.news();
        let (Some(since), Some(heard)) = (still_since, heard) else {
            return false;
        };
        since.max(self.last_input.unwrap_or(since)) + self.limits.news <= heard.asked
    }

    /// What is in front after the last input, and whether the phone told it by itself.
    /// Right after an input, this waits for as long as news about it may take.
    pub(super) async fn front_now(&mut self) -> Result<(Front, bool), Fault> {
        while let Some(heard) = self.news() {
            let is_after = self
                .last_input
                .is_none_or(|at| heard.since >= at || heard.asked >= at + self.limits.news);
            if is_after {
                return Ok((heard.front, true));
            }
            if self.unwanted().is_some() {
                return Err(Fault::Slow);
            }
            sleep(NOTICE).await;
        }
        let front = ask!(self, self.limits.call, ask_front())?;
        Ok((front, false))
    }

    /// After news that the right app is in front, make sure that it is not old.
    pub(super) async fn prove(&mut self, expect: &Expect) -> Result<(), Reason> {
        if self.is_proven() {
            return Ok(());
        }
        let mut question = self.question()?;
        let until = Instant::now() + self.limits.fresh;
        while !self.is_proven() {
            match self.answer(&mut question, NOTICE).await? {
                Some(Ok(front)) => return self.judge(front, expect),
                Some(Err(Fault::Slow)) => return Err(Reason::TooSlow),
                Some(Err(fault)) => return Err(Reason::Phone(fault)),
                None if Instant::now() >= until => return Err(Reason::TooSlow),
                None => {}
            }
        }
        Ok(())
    }
}
