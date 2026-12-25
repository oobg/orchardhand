//! What the phone tells on its own about the app in front, and how far to trust it.
//!
//! News that another app came is always good enough to stop. No news only says
//! something about the time before [`Limits::news`], because news may be that late.

use super::*;
use crate::control::Heard;

/// How long after an answer about the app in front the next check may still use it. A new
/// question would hardly go out sooner.
const IN_HAND: Duration = Duration::from_millis(100);

/// The last answer of the phone about the app in front. News are none.
pub(super) struct Answer {
    front: Front,
    /// When the question went out. The answer may be about any time since then.
    sent: Instant,
    came: Instant,
}

fn fault(reason: Reason) -> Fault {
    match reason {
        Reason::Phone(fault) => fault,
        _ => Fault::Slow,
    }
}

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

    /// What the phone told last, if it still does and the right app is in front.
    fn heard(&self) -> Option<Heard> {
        self.fronts.has_changed().ok()?;
        let heard = self.fronts.borrow().clone()?;
        is_expected(&heard.front, &self.expect).then_some(heard)
    }
}

impl<C: Connect> Worker<C> {
    /// Hear about other apps while an input goes out. Only for right after the
    /// right one was in front.
    pub(super) fn stay_in(&mut self, expect: &Expect) {
        let fronts = self.device.as_mut().and_then(Device::fronts);
        let is_known = |now: &Fronts| {
            let known = self.told_from.as_ref();
            known.is_some_and(|(known, _)| known.same_channel(now))
        };
        if let Some(now) = fronts.as_ref().filter(|now| !is_known(now)) {
            let has_told = now.borrow().is_some();
            self.told_from = has_told.then(|| (now.clone(), Instant::now()));
        }
        // Right after getting ready, the phone may not have told anything yet.
        self.guard = fronts.map(|fronts| Guard {
            fronts,
            expect: expect.clone(),
            tripped: AtomicBool::new(false),
        });
    }

    /// Whether the phone would tell of another app during this input. While anything
    /// is coming or going, that is not certain enough.
    pub(super) fn is_guarded(&self) -> bool {
        let heard = self.guard.as_ref().and_then(Guard::heard);
        heard.is_some_and(|heard| {
            heard.moving_since.is_none() && heard.asked.elapsed() <= self.limits.unseen
        })
    }

    /// How late news may be while letters go out.
    pub(super) fn news_for_letters(&self) -> Duration {
        let from = self.told_from.as_ref().map(|(_, from)| *from);
        let is_warm = from.is_some_and(|from| from.elapsed() >= self.limits.news_warm);
        match is_warm {
            true => self.limits.news_for_letters.min(self.limits.news),
            false => self.limits.news,
        }
    }

    /// Everything until then went to the right app, as far as the phone told. News may
    /// be `late` by this much.
    pub(super) fn sure_until(&self, late: Duration) -> Option<Instant> {
        let heard = self.guard.as_ref()?.heard()?;
        let calm = heard
            .moving_since
            .map_or(heard.asked, |at| at.min(heard.asked));
        // Nothing is known about the time before this app came, or before the first news.
        let until = calm.checked_sub(late);
        until.filter(|until| *until >= heard.since)
    }

    /// Since when something unclear is in front, like two apps at once. That is how a
    /// change of app starts, but another keyboard looks the same.
    pub(super) fn unclear_since(&self) -> Option<Instant> {
        let fronts = &self.guard.as_ref()?.fronts;
        fronts.has_changed().ok()?;
        let heard = fronts.borrow();
        let heard = heard.as_ref()?;
        matches!(heard.front, Front::Unclear(_)).then_some(heard.since)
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
    /// another app cannot come without the screen moving. Where a small change may go
    /// unnoticed, the phone has to be asked.
    pub(super) fn is_proven(&mut self) -> bool {
        !self.is_flickering() && self.seems_proven()
    }

    pub(super) fn is_flickering(&mut self) -> bool {
        self.device.as_mut().is_some_and(Device::is_flickering)
    }

    /// The same, but a small change of the screen may have gone unnoticed.
    pub(super) fn seems_proven(&mut self) -> bool {
        let still_since = self.still_since();
        let heard = self.news();
        let (Some(since), Some(heard)) = (still_since, heard) else {
            return false;
        };
        heard.moving_since.is_none()
            && since.max(self.last_input.unwrap_or(since)) + self.limits.news <= heard.asked
    }

    fn keep_in_hand(&mut self, front: &Front) {
        self.in_hand = self.question_sent.get().map(|sent| Answer {
            front: front.clone(),
            sent: *sent,
            came: Instant::now(),
        });
    }

    /// The answer that came a moment ago, and when it was asked for. Only for a check that
    /// would ask the same again with nothing in between: not after a reading or an input,
    /// and not before a caller gets to see the screen.
    ///
    /// Any answer is as old as the way from the phone, and the check right after it goes by
    /// it all the same. This adds no more than [`IN_HAND`], and the question still has to be
    /// younger than [`WHILE_OPENING`]. If the screen moved since the question, or the phone
    /// told of anything else, there has to be a new one. A pulse that is always on the
    /// screen does not count as moving: a new question would not notice either what is too
    /// small to stand out from it.
    pub(super) fn just_answered(&mut self) -> Option<(Front, Instant)> {
        let Answer { front, sent, came } = self.in_hand.as_ref()?;
        let (front, sent, came) = (front.clone(), *sent, *came);
        let is_young = came.elapsed() <= IN_HAND && sent.elapsed() <= WHILE_OPENING;
        let has_moved = self
            .scene()
            .is_some_and(|scene| !scene.is_still || scene.changed.is_some_and(|at| at >= sent));
        let fronts = self.device.as_mut().and_then(Device::fronts);
        let is_doubtful = fronts.is_some_and(|fronts| {
            let heard = fronts.borrow();
            let heard = heard.as_ref();
            heard.is_some_and(|heard| heard.front != front || heard.moving_since.is_some())
        });
        let has_input = self.last_input.is_some_and(|at| at >= sent);
        (is_young && !has_moved && !is_doubtful && !has_input).then_some((front, sent))
    }

    /// What is in front after the last input, and whether the phone told it by itself.
    /// Right after an input, news about it may still be on its way. Then the phone is
    /// asked as well, and whichever says it first is enough.
    pub(super) async fn front_now(&mut self) -> Result<(Front, bool), Fault> {
        let mut question = None;
        loop {
            if let Some(heard) = self.news() {
                let is_after = self
                    .last_input
                    .is_none_or(|at| heard.since >= at || heard.asked >= at + self.limits.news);
                // While something is coming, it may still become another app.
                let is_clear = heard.moving_since.is_none() || heard.front == Front::Locked;
                if is_after && is_clear {
                    return Ok((heard.front, true));
                }
            }
            if self.unwanted().is_some() {
                return Err(Fault::Slow);
            }
            let asked = match &mut question {
                Some(asked) => asked,
                None => question.insert(self.question().map_err(fault)?),
            };
            if let Some(answer) = self.answer(asked, NOTICE).await.map_err(fault)? {
                let front = answer?;
                self.keep_in_hand(&front);
                return Ok((front, false));
            }
        }
    }

    /// What is in front, as the phone answers it now. News may be late, so silence is not
    /// enough for what the caller gets to see. News since a time that something other than
    /// `before` came is.
    pub(super) async fn ask_now(
        &mut self,
        before: Option<(&Front, Instant)>,
    ) -> Result<Front, Fault> {
        let until = Instant::now() + self.limits.news;
        loop {
            let mut question = self.question().map_err(fault)?;
            let answer = loop {
                if let Some((before, from)) = before
                    && let Some(heard) = self.news()
                    && heard.since >= from
                    && heard.front != *before
                {
                    return Ok(heard.front);
                }
                if self.unwanted().is_some() {
                    return Err(Fault::Slow);
                }
                if let Some(answer) = self.answer(&mut question, NOTICE).await.map_err(fault)? {
                    break answer?;
                }
            };
            // The answer may be behind for a moment after a change, so ask again then.
            let sent = self.question_sent.get().copied();
            let is_behind = self.news().is_some_and(|heard| {
                heard.front != answer
                    && sent.is_some_and(|sent| heard.since + self.limits.news > sent)
            });
            if !is_behind {
                self.keep_in_hand(&answer);
                return Ok(answer);
            }
            if Instant::now() >= until {
                let why = "the iPhone tells of another app than it lists";
                return Ok(Front::Unclear(why.into()));
            }
            sleep(NOTICE).await;
        }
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
