//! What the phone tells on its own about the app in front, and how far to trust it.
//!
//! News that another app came is always good enough to stop. No news only says
//! something about the time before [`Limits::news`], because news may be that late.

use super::*;
use crate::control::Heard;

/// How long after the answer at the end of a reading a tap may still go by it. A new
/// question would hardly go out sooner.
pub(super) const IN_HAND: Duration = Duration::from_millis(100);

/// What the phone answered when it was asked, not what it told by itself.
pub(super) struct Answer {
    front: Front,
    /// When the question went out. The answer may be about any time since then.
    sent: Instant,
    came: Instant,
}

/// The answer at the end of a reading, and the screen from before that question on.
pub(super) struct Said {
    pub(super) source: Option<u64>,
    answer: Answer,
    scene: Scene,
    changes: Changes,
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
    /// The AX listener can veto immediately, but a beat only proves that
    /// the socket is alive. A lost event can leave its app unchanged.
    pub(super) fn requires_direct(&self) -> bool {
        self.device
            .as_ref()
            .and_then(Device::front_revision)
            .is_some_and(|revision| revision.tracks_app)
    }

    /// Revision and layout of a continuously monitored, unlocked app. An
    /// ordinary watch cannot attest to layout events or a process baseline.
    pub(super) fn monitored(&mut self) -> Option<snapshot::View> {
        self.monitored_screen()
            .filter(|view| matches!(view.front, Front::App(_)))
    }

    /// Home can supply text, but never an app baseline for input.
    pub(super) fn monitored_screen(&mut self) -> Option<snapshot::View> {
        let heard = self.news()?;
        let revision = self.device.as_ref()?.front_revision()?;
        if heard.moving_since.is_some()
            || !matches!(heard.front, Front::App(_) | Front::Home)
            || revision.unclear
            || revision.provisional
            || revision.last.as_deref() != Some(&heard.front)
            || self.allowed(&heard.front).is_err()
        {
            return None;
        }
        Some(snapshot::View {
            source: revision.source,
            app_changes: revision.app_changes,
            layout: revision.screen?,
            front: heard.front,
        })
    }

    // Wake on the next publication instead of sleeping past it. The
    // caller rechecks the original launch history before using the news.
    pub(super) async fn keypad_beat(&mut self, until: Instant) -> Result<(), Reason> {
        let wait = NOTICE.min(until.saturating_duration_since(Instant::now()));
        if let Some(mut fronts) = self.device.as_mut().and_then(Device::fronts) {
            fronts.borrow_and_update();
            if matches!(timeout(wait, fronts.changed()).await, Ok(Err(_))) {
                return Err(Reason::Interrupted);
            }
            self.still_wanted()
        } else {
            self.hold(wait).await
        }
    }

    // A direct closing answer can only corroborate the original
    // publication. Require the listener itself to have reconciled the
    // same epoch, including the layout and all foreground events.
    pub(super) async fn settled_pad(
        &mut self,
        start: &crate::control::FrontRevision,
        before: &Front,
    ) -> Result<Option<snapshot::View>, Unread> {
        let until = self.deadline.min(Instant::now() + PICTURE_AFTER);
        loop {
            self.check_news()?;
            let now = self.device.as_ref().and_then(Device::front_revision);
            if now.is_none_or(|rev| rev.epoch() != start.epoch() || rev.gaps != start.gaps) {
                return Ok(None);
            }
            if let Some(view) = self.monitored() {
                return Ok((view.source == start.source
                    && view.app_changes == start.app_changes
                    && view.layout == start.changes
                    && view.front == *before)
                    .then_some(view));
            }
            if Instant::now() >= until {
                return Ok(None);
            }
            self.keypad_beat(until).await.map_err(Unread::Refused)?;
        }
    }

    /// Hear about other apps while an input goes out. Only for right after the
    /// right one was in front.
    pub(super) fn stay_in(&mut self, expect: &Expect) {
        let fronts = self.device.as_mut().and_then(Device::fronts);
        // Right after getting ready, the phone may not have told anything yet.
        self.guard = fronts.map(|fronts| Guard {
            fronts,
            expect: expect.clone(),
            tripped: AtomicBool::new(false),
        });
        self.notice_first_news();
    }

    /// The initial process list can arrive after the first key. Start the warm-up
    /// clock only on a live publication from this guard's own channel.
    pub(super) fn notice_first_news(&mut self) {
        let Some(guard) = &self.guard else {
            self.told_from = None;
            return;
        };
        let fronts = &guard.fronts;
        if self
            .told_from
            .as_ref()
            .is_some_and(|(old, _)| old.same_channel(fronts))
        {
            return;
        }
        self.told_from = self.is_guarded().then(|| (fronts.clone(), Instant::now()));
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

    /// Whether the phone listens, but has not told anything yet.
    pub(super) fn awaits_first_news(&mut self) -> bool {
        let fronts = self.device.as_mut().and_then(Device::fronts);
        fronts.is_some_and(|fronts| fronts.has_changed().is_ok() && fronts.borrow().is_none())
    }

    /// After launch or Home, allow one short interval for the origin to
    /// leave. Return true on a verified target. Otherwise let the burst
    /// finish while beats stay fresh. This never authorizes the next input.
    pub(super) async fn wait_for_transition(
        &mut self,
        origin: Option<&Front>,
        until: Instant,
        target: Option<(&batch::TapEvents, &Expect, Instant)>,
    ) -> Result<bool, Reason> {
        let Some(mut channel) = self.device.as_mut().and_then(Device::fronts) else {
            return Ok(false);
        };
        let until = until.min(self.deadline);
        let grace = until.min(Instant::now() + APP_KNOWN);
        let baseline = until.min(Instant::now() + self.limits.fresh);
        loop {
            let latest = channel.borrow_and_update().clone();
            // Start AX on a verified arrival, without treating the moving
            // publication as a baseline for input. Home also needs a fresh
            // lock heartbeat after the change, since a lock can look like Home.
            if let (Some((events, expect, began)), Some(h)) = (target, &latest)
                && channel.has_changed().is_ok()
                && h.asked.elapsed() <= self.limits.unseen
                && is_expected(&h.front, expect)
                && (h.since >= began || origin == Some(&Front::Home) && h.front == Front::Home)
                && (h.front != Front::Home || h.asked > h.since.max(began))
                && self
                    .device
                    .as_ref()
                    .and_then(Device::front_revision)
                    .is_some_and(|rev| events.saw_arrival(&rev, expect))
            {
                self.still_wanted()?;
                return Ok(true);
            }
            let stop = match latest {
                Some(h) if h.front == Front::Locked => break,
                Some(h) if h.moving_since.is_some() => until.min(h.asked + self.limits.unseen),
                Some(h) if Some(&h.front) == origin => grace.min(h.asked + self.limits.unseen),
                // An active AX channel may still be getting its first list
                // over the same serialized service a direct check would use.
                None if self.requires_direct() => baseline,
                _ => break,
            };
            if Instant::now() >= stop {
                break;
            }
            tokio::select! {
                () = over(self.turn.clone(), self.closing.clone()) => break,
                () = sleep_until(stop) => break,
                next = channel.changed() => if next.is_err() { break },
            }
        }
        self.still_wanted()?;
        Ok(false)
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
        let since = scene.last_moved().map_or(from, |at| at.max(from));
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

    /// What was just said to be in front, if nothing went out since. Only to begin a reading,
    /// because the phone is asked again after it.
    pub(super) fn front_in_hand(&self) -> Option<(Front, Instant)> {
        let both = [&self.told, &self.front].into_iter().flatten();
        let (front, asked) = both.max_by_key(|(_, asked)| *asked)?;
        let is_after = self
            .last_input
            .is_none_or(|at| at + self.limits.news <= *asked);
        let is_clear = matches!(front, Front::App(_) | Front::Home);
        (is_after && is_clear && asked.elapsed() <= WHILE_OPENING).then(|| (front.clone(), *asked))
    }

    fn was_answered(&mut self, front: &Front) {
        self.answered = self.question_sent.get().map(|sent| Answer {
            front: front.clone(),
            sent: *sent,
            came: Instant::now(),
        });
    }

    /// The screen right before a question, if it is watched and still.
    pub(super) fn watched_still(&mut self) -> Option<(Scene, Changes)> {
        let changes = self.device.as_mut().and_then(Device::changes)?;
        changes.has_changed().ok()?;
        let scene = *changes.borrow();
        scene.is_still.then_some((scene, changes))
    }

    /// The answer to the only question since `before`, for a tap on what was just read.
    pub(super) fn said_since(
        &mut self,
        before: Option<(Scene, Changes)>,
        source: Option<u64>,
    ) -> Option<Said> {
        let answer = self.answered.take()?;
        let (scene, changes) = before?;
        Some(Said {
            source,
            answer,
            scene,
            changes,
        })
    }

    /// Whether the answer at the end of a reading is enough to tap on what was read. A new
    /// question would ask the same again with nothing in between.
    ///
    /// That needs a screen that was watched and did not move since before the question. A
    /// pulse that is always there does not count as moving, as everywhere. The phone must
    /// not have told of anything else, and the last input has to be so long ago that its
    /// answer cannot be about the time before it.
    pub(super) fn is_enough(&mut self, said: &Said, expect: &Expect) -> bool {
        let Answer { front, sent, came } = &said.answer;
        let is_young = came.elapsed() <= IN_HAND && sent.elapsed() <= WHILE_OPENING;
        let now = self.watched_still();
        let is_same = now.is_some_and(|(scene, changes)| {
            scene == said.scene && changes.same_channel(&said.changes)
        });
        let fronts = self.device.as_mut().and_then(Device::fronts);
        let is_doubtful = fronts.is_some_and(|fronts| {
            let heard = fronts.borrow();
            let heard = heard.as_ref();
            heard.is_some_and(|heard| heard.front != *front || heard.moving_since.is_some())
        });
        let is_after = self
            .last_input
            .is_none_or(|at| at + self.limits.news <= *sent);
        is_young && is_same && !is_doubtful && is_after && is_expected(front, expect)
    }

    /// Only for observations. A new input, direct veto, change of
    /// policy or missing listener prevents reusing an earlier answer.
    pub(super) fn recent_observation(&self) -> Option<Front> {
        if self.reader.verify_front || self.reader.checking_picture() || self.protected_seen {
            return None;
        }
        let since = self
            .last_input
            .or_else(|| Instant::now().checked_sub(self.limits.news))?;
        let front = self.device.as_ref()?.recent_front(since)?;
        self.allowed(&front).ok()?;
        Some(front)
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
                self.was_answered(&front);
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
            // A stale monitor must never overrule a direct lock or protected
            // app answer, even if the next list would show the previous app.
            if answer == Front::Locked
                || matches!(answer, Front::Unclear(_)) && !answer.retry_observation()
                || self.allowed(&answer).is_err()
            {
                return Ok(answer);
            }
            // The answer may be behind for a moment after a change, so ask again then.
            let sent = self.question_sent.get().copied();
            let is_behind = self.news().is_some_and(|heard| {
                heard.front != answer
                    && sent.is_some_and(|sent| heard.since + self.limits.news > sent)
            });
            if !is_behind {
                self.was_answered(&answer);
                return Ok(answer);
            }
            if Instant::now() >= until {
                let why = "the iPhone tells of another app than it lists";
                if let Some(device) = &self.device {
                    device.unclear(crate::control::UnclearKind::ListenerConflict);
                }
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

#[cfg(test)]
use crate::control::iphone::synthetic::{CALC, Phone};

#[cfg(test)]
async fn monitored_input(mut phone: Phone) -> Worker<Phone> {
    let mut device = phone.connect(&|_| {}).await.unwrap();
    device.resume_screen_events();
    device
        .fronts()
        .unwrap()
        .wait_for(Option::is_some)
        .await
        .unwrap();
    let mut worker = Worker::new(
        phone,
        Limits::default(),
        watch::Sender::new(Link::Connecting),
        watch::channel(false).1,
        Arc::new(Mutex::new(true)),
        Arc::new(Hub::new()),
    );
    worker.device = Some(device);
    worker.deadline = Instant::now() + Duration::from_secs(10);
    sleep(Duration::from_millis(1)).await;
    worker.begin_input();
    worker
}

#[tokio::test(start_paused = true)]
async fn launch_samples_on_the_process_service_cannot_hide_a_detour() {
    use crate::control::iphone::synthetic::SECRET;
    let ms = Duration::from_millis;
    for case in ["lag", "home event", "other", "lock", "lost"] {
        let phone = Phone::new(None);
        let mut worker = monitored_input(phone.clone()).await;
        worker.keep_out.push(SECRET.into());
        let revision = worker.device.as_ref().unwrap().front_revision().unwrap();
        let events = batch::TapEvents::before_launch(Some(&revision), Some(Front::Home));
        phone.change(3, CALC, 8);
        sleep(ms(10)).await;
        let replied = Instant::now();
        worker.opened = Some(events.at(replied, replied + worker.limits.settle));
        let expect = Expect::App(CALC.into());
        let settle = async {
            sleep(ms(140)).await;
            match case {
                "home event" => phone.change(1, "com.apple.springboard", 8),
                "other" => phone.change(4, SECRET, 8),
                "lock" => phone.locked(),
                "lost" => {
                    phone.drop_lists_after([ms(20), ms(20)]);
                    phone.disconnect();
                }
                _ => (),
            }
            phone.answer_calculator();
        };
        let (answer, ()) = tokio::join!(worker.reconcile_keypad(&expect), settle);
        let result = answer.and_then(|()| {
            let revision = worker.device.as_ref().unwrap().front_revision();
            worker
                .opened
                .take()
                .unwrap()
                .opening(revision.as_ref(), &expect)
        });
        assert_eq!(result.is_ok(), case == "lag", "{case}: {result:?}");
        if case == "lost" {
            assert!(matches!(result, Err(Reason::Phone(Fault::Lost(_)))));
        }
        assert_eq!(phone.counts().input, 0);
        if let Some(device) = &mut worker.device {
            device.release().await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_foreground_notification_cannot_hide_a_lost_tunnel_on_retry() {
    let ms = Duration::from_millis;
    let phone = Phone::new(None);
    let mut worker = monitored_input(phone.clone()).await;
    // Losing the reused socket and its replacement yields Slow. The worker's
    // retry then loses the entire tunnel just after the listener settles.
    phone.drop_lists_after([ms(100), ms(100), ms(2054)]);
    let began = Instant::now();
    let cut = async {
        sleep(ms(600)).await;
        assert_eq!(phone.counts().asks, 2);
        assert_eq!(phone.counts().lists, 4);
        phone.answer_calculator();
        phone.change(3, CALC, 8);
        tokio::time::sleep_until(began + ms(2250)).await;
        phone.disconnect();
    };
    let expect = Expect::App(CALC.into());
    let (result, ()) = tokio::join!(worker.aftermath(&expect, None, After::Front), cut);
    let report = worker.conclude(result);
    assert_eq!(
        report.outcome,
        Outcome::Unknown,
        "{:?} {report:?}",
        began.elapsed()
    );
    assert!(
        matches!(report.reason, Some(Reason::Phone(Fault::Lost(_)))),
        "{report:?}"
    );
    assert_eq!(began.elapsed(), ms(2254));
    assert_eq!(phone.counts().input, 0);
    assert_eq!(phone.counts().asks, 2);
    assert!(worker.device.is_none());
}

#[tokio::test(start_paused = true)]
async fn slow_questions_cross_successive_foreground_notifications() {
    let ms = Duration::from_millis;
    for home in [false, true] {
        // The last case keeps moving past the settling deadline.
        for count in [2, 3, 4, 6] {
            let phone = Phone::new(home.then_some(CALC));
            let mut worker = monitored_input(phone.clone()).await;
            phone.delay_lists(ms(1030));
            let events = async {
                sleep(ms(300)).await;
                assert_eq!(phone.counts().asks, 1);
                for i in 0..count {
                    if home {
                        phone.answer_home();
                        phone.change(3, CALC, 4);
                    } else {
                        phone.answer_calculator();
                        phone.change(3, CALC, 8);
                    }
                    if i + 1 < count {
                        sleep(ms(1000)).await;
                    }
                }
            };
            let began = Instant::now();
            let observe = async { (worker.confirm().await, began.elapsed()) };
            let ((answer, elapsed), ()) = tokio::join!(observe, events);
            let expected = if count == 6 {
                assert_eq!(elapsed, worker.limits.settle);
                Err(Reason::Interrupted)
            } else if home {
                Ok(Front::Home)
            } else {
                Ok(Front::App(CALC.into()))
            };
            assert_eq!(answer, expected, "home={home}, count={count}");
            assert_eq!(
                phone.counts().asks,
                1,
                "no list during the rest of the burst"
            );
            worker.device.as_mut().unwrap().release().await;
        }
    }
}
