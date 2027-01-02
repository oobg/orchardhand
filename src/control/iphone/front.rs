//! One foreground authority per connection. A reconciled listener supplies
//! ordinary observations. Direct checks must sample after the caller's
//! security boundary, even if an earlier answer is still on the wire.

use super::*;
use crate::control::FrontLog;
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared, WeakShared},
};
use std::sync::atomic::AtomicU64;

pub(super) struct FrontState {
    pub(super) listener: Option<Listener>,
    pub(super) questions: OneByOne<Questions>,
    pub(super) last_list: LastList,
    pending: Option<Flight>,
    generation: Arc<AtomicU64>,
    recent: Arc<std::sync::Mutex<Option<Verified>>>,
}

struct Verified {
    asked: Instant,
    source: u64,
    layout: u64,
    front: Front,
}

type Query = BoxFuture<'static, Result<(Front, Epoch), Fault>>;

struct Flight {
    answer: WeakShared<Query>,
    sent: Arc<AtomicBool>,
    revision: Option<Revision>,
}

// The connection can be reset without a running listener. While it is
// live, also pin its monotonic change and foreground event counters.
// A return to the original app cannot restore an earlier epoch.
type Revision = (u64, u64, u64);

fn revision(log: &FrontLog) -> Revision {
    log.revision().epoch()
}

#[derive(Clone)]
pub(super) struct Epoch {
    generation: Arc<AtomicU64>,
    started: u64,
    log: Option<FrontLog>,
    revision: Option<Revision>,
    live: Option<Fronts>,
}

// Either caller can drive the shared query to completion. Validate every
// consumer, including the original caller if it resumes last.
fn receive(query: Shared<Query>) -> Asking {
    Box::pin(async move {
        let (front, epoch) = query.await?;
        epoch.check()?;
        Ok(front)
    })
}

impl Epoch {
    fn new(generation: Arc<AtomicU64>, log: Option<FrontLog>, live: Option<Fronts>) -> Self {
        Self {
            started: generation.load(Ordering::Acquire),
            generation,
            revision: log.as_ref().map(revision),
            log,
            live,
        }
    }

    pub(super) fn check(&self) -> Result<(), Fault> {
        if self.started != self.generation.load(Ordering::Acquire)
            || self.revision != self.log.as_ref().map(revision)
            || self
                .live
                .as_ref()
                .is_some_and(|rx| rx.has_changed().is_err())
        {
            return Err(Fault::ForegroundChanged);
        }
        Ok(())
    }
}

impl FrontState {
    pub(super) fn new(questions: Questions) -> Self {
        Self {
            listener: None,
            last_list: questions.last_list.clone(),
            questions: OneByOne::new(questions, Pace::new(LIST_AGAIN, LIST_AGAIN_MOST)),
            pending: None,
            generation: Arc::default(),
            recent: Arc::default(),
        }
    }

    pub(super) fn new_generation(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.pending = None;
        self.recent = Arc::default();
    }

    pub(super) fn invalidate(&mut self) {
        self.new_generation();
        *self
            .last_list
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    // Heartbeats do not refresh the timestamp. The log invalidates
    // even a visit to another app and back between two observations.
    pub(super) fn recent(&self, since: Instant) -> Option<Front> {
        let listener = self.listener.as_ref()?;
        let heard = listener.heard()?;
        let now = heard.borrow().clone()?;
        let rev = listener.revision();
        let cache = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        let old = cache.as_ref()?;
        (old.asked >= since
            && old.asked.elapsed() <= NEXT_QUESTION
            && now.asked.elapsed() <= listen::BEAT * 3
            && now.moving_since.is_none()
            && now.front == old.front
            && rev.last.as_deref() == Some(&old.front)
            && !rev.unclear
            && !rev.provisional
            && rev.source == old.source
            && rev.screen == Some(old.layout))
        .then(|| old.front.clone())
    }

    pub(super) fn direct(&mut self) -> Asking {
        let mut epoch = Epoch::new(
            self.generation.clone(),
            self.listener.as_ref().map(|l| l.log.clone()),
            self.listener.as_ref().and_then(Listener::heard),
        );
        let revision = epoch.revision;
        if let Some(flight) = &self.pending
            && flight.revision == revision
            && let Some(answer) = flight.answer.upgrade()
            && !flight.sent.load(Ordering::Acquire)
        {
            return receive(answer);
        }

        let questions = self.questions.clone();
        // Supersede the previous result immediately. An older task can
        // finish late but can no longer populate this slot.
        self.recent = Arc::default();
        let recent = self.recent.clone();
        let sample = epoch.clone();
        let after_end = self
            .listener
            .as_mut()
            .and_then(Listener::question_after_end);
        let sent = Arc::new(AtomicBool::new(false));
        let dispatch = sent.clone();
        let query: Query = Box::pin(async move {
            // Coalesce callers in the same turn and while waiting for the
            // previous DTX request. Never lend a pre-scan sample to a
            // post-scan check, or a pre-contact sample to delivery.
            tokio::task::yield_now().await;
            epoch.check()?;
            let asked = Instant::now();
            let front = questions
                .ask(move |q| {
                    dispatch.store(true, Ordering::Release);
                    Box::pin(async move { q.front(&sample).await })
                })
                .await
                .inspect_err(|_| {
                    // A failed question can invalidate its own revision. A
                    // newer notification cannot turn a lost link into a retry.
                    if epoch.check().is_ok()
                        && let (Some(log), Some(start)) = (&epoch.log, revision)
                    {
                        log.answer_at(None, start);
                    }
                })?;
            // The service runs on a separate task. Check again when
            // publishing to callers and the listener after that handoff.
            epoch.check()?;
            if let (Some(log), Some(start)) = (&epoch.log, revision) {
                let now = log
                    .answer_at(Some(&front), start)
                    .ok_or(Fault::ForegroundChanged)?;
                epoch.revision = Some(now.epoch());
                if matches!(front, Front::App(_) | Front::Home)
                    && let Some(layout) = now.screen
                    && revision == Some((now.source, layout, now.foreground_events))
                    && !now.unclear
                    && !now.provisional
                    && now.last.as_deref() == Some(&front)
                {
                    *recent.lock().unwrap_or_else(PoisonError::into_inner) = Some(Verified {
                        asked,
                        source: now.source,
                        layout,
                        front: front.clone(),
                    });
                }
            }
            if let Some(slot) = after_end {
                let _ = slot.set((asked, front.clone()));
            }
            Ok((front, epoch))
        });
        let answer = query.shared();
        self.pending = answer.downgrade().map(|answer| Flight {
            answer,
            sent,
            revision,
        });
        receive(answer)
    }

    pub(super) async fn locked(&mut self) -> Result<bool, Fault> {
        let answer = self
            .questions
            .ask(|q| {
                Box::pin(async {
                    retried!(try_locked, &q.adapter, &q.rsd, &mut q.settings)?.ok_or_else(|| {
                        Fault::Failed("the iPhone did not say if it is locked".into())
                    })
                })
            })
            .await;
        if answer != Ok(false) {
            self.invalidate();
            if let Some(listener) = &self.listener {
                listener.log.interrupted(crate::control::Interruption::Lock);
            }
        }
        answer
    }

    pub(super) fn confirm(&mut self) -> Asking {
        let Some(check) = self.listener.as_ref().and_then(Listener::check) else {
            return self.direct();
        };
        let listener = self.listener.as_ref().unwrap();
        let log = listener.log.clone();
        let live = listener.heard();
        let generation = self.generation.clone();
        let questions = self.questions.clone();
        Box::pin(async move {
            if let Some(front) = check.await {
                return Ok(front);
            }
            // Never keep a screen across a missed beat, even if a direct
            // question later finds the same app.
            log.interrupted(crate::control::Interruption::Listener);
            let epoch = Epoch::new(generation, Some(log), live);
            questions
                .ask(move |q| Box::pin(async move { q.front(&epoch).await }))
                .await
        })
    }
}
