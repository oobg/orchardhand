//! One foreground authority per connection. A reconciled listener supplies
//! ordinary observations. Direct checks must sample after the caller's
//! security boundary, even if an earlier answer is still on the wire.

use super::*;
use futures_util::{FutureExt, future::WeakShared};

pub(super) struct FrontState {
    pub(super) listener: Option<Listener>,
    pub(super) questions: OneByOne<Questions>,
    pub(super) last_list: LastList,
    pending: Option<Flight>,
    recent: Arc<std::sync::Mutex<Option<Verified>>>,
}

struct Verified {
    asked: Instant,
    source: u64,
    layout: u64,
    front: Front,
}

struct Flight {
    answer: WeakShared<Asking>,
    sent: Arc<AtomicBool>,
    revision: Option<(u64, u64)>,
}

impl FrontState {
    pub(super) fn new(questions: Questions) -> Self {
        Self {
            listener: None,
            last_list: questions.last_list.clone(),
            questions: OneByOne::new(questions, Pace::new(LIST_AGAIN, LIST_AGAIN_MOST)),
            pending: None,
            recent: Arc::default(),
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.pending = None;
        self.recent = Arc::default();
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
        let revision = self.listener.as_ref().map(|l| {
            let r = l.revision();
            (r.source, r.changes)
        });
        if let Some(flight) = &self.pending
            && flight.revision == revision
            && let Some(answer) = flight.answer.upgrade()
            && !flight.sent.load(Ordering::Acquire)
        {
            return Box::pin(answer);
        }

        let questions = self.questions.clone();
        // Supersede the previous result immediately. An older task can
        // finish late but can no longer populate this slot.
        self.recent = Arc::default();
        let recent = self.recent.clone();
        let log = self.listener.as_ref().map(|l| l.log.clone());
        let after_end = self
            .listener
            .as_mut()
            .and_then(Listener::question_after_end);
        let sent = Arc::new(AtomicBool::new(false));
        let dispatch = sent.clone();
        let query: Asking = Box::pin(async move {
            // Coalesce callers in the same turn and while waiting for the
            // previous DTX request. Never lend a pre-scan sample to a
            // post-scan check, or a pre-contact sample to delivery.
            tokio::task::yield_now().await;
            let asked = Instant::now();
            let answer = questions
                .ask(move |q| {
                    dispatch.store(true, Ordering::Release);
                    Box::pin(q.front())
                })
                .await;
            if let Some(log) = log {
                log.answered(answer.as_ref().ok());
                let now = log.revision();
                if let Ok(front @ (Front::App(_) | Front::Home)) = &answer
                    && let Some(layout) = now.screen
                    && revision == Some((now.source, layout))
                    && !now.unclear
                    && !now.provisional
                    && now.last.as_deref() == Some(front)
                {
                    *recent.lock().unwrap_or_else(PoisonError::into_inner) = Some(Verified {
                        asked,
                        source: now.source,
                        layout,
                        front: front.clone(),
                    });
                }
            }
            if let (Some(slot), Ok(front)) = (after_end, &answer) {
                let _ = slot.set((asked, front.clone()));
            }
            answer
        });
        let answer = query.shared();
        self.pending = answer.downgrade().map(|answer| Flight {
            answer,
            sent,
            revision,
        });
        Box::pin(answer)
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
        let log = self.listener.as_ref().unwrap().log.clone();
        let questions = self.questions.clone();
        Box::pin(async move {
            if let Some(front) = check.await {
                return Ok(front);
            }
            // Never keep a screen across a missed beat, even if a direct
            // question later finds the same app.
            log.interrupted(crate::control::Interruption::Listener);
            questions.ask(|q| Box::pin(q.front())).await
        })
    }
}
