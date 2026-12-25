//! Never asks a slow iPhone for the same thing twice at once, and asks less often
//! while it does not answer.

use std::{
    pin::Pin,
    sync::{Arc, PoisonError},
    time::Duration,
};

use tokio::{
    sync::{Mutex, OwnedMutexGuard},
    task::AbortHandle,
    time::{Instant, timeout},
};

use super::Fault;

/// An answer within this time shows that the phone is as fast as usual. On a phone, the
/// list of processes took 0.6 seconds and the list of apps less than one.
const QUICK: Duration = Duration::from_secs(2);
/// After this long, whoever asked has most likely given up.
const SLOW: Duration = Duration::from_secs(5);
/// A question is only cut off after this long, because the phone may go on working on an
/// answer that nobody takes.
const LONGEST: Duration = Duration::from_secs(30);

/// How long to wait before the phone is asked again.
#[derive(Debug, Clone)]
pub(super) struct Pace {
    first: Duration,
    most: Duration,
    given_up: u32,
    rests_until: Option<Instant>,
}

impl Pace {
    /// The first wait after a question that was given up. It doubles up to `most`.
    pub fn new(first: Duration, most: Duration) -> Self {
        Self {
            first,
            most,
            given_up: 0,
            rests_until: None,
        }
    }

    pub fn gave_up(&mut self) {
        let doubled = self
            .first
            .saturating_mul(2_u32.saturating_pow(self.given_up));
        self.given_up = self.given_up.saturating_add(1);
        self.rests_until = Some(Instant::now() + doubled.min(self.most));
    }

    /// Only a quick answer ends the waiting. A slow one says that the phone still has
    /// a lot to do.
    pub fn answered(&mut self, took: Duration) {
        if took <= QUICK {
            (self.given_up, self.rests_until) = (0, None);
        }
    }

    pub fn is_resting(&self) -> bool {
        self.rests_until.is_some_and(|until| Instant::now() < until)
    }
}

type Asked<'a, R> = Pin<Box<dyn Future<Output = Result<R, Fault>> + Send + 'a>>;

/// Something of the phone that is asked one question at a time. A question goes on when
/// nobody waits for it any more, and the next one waits for its end.
pub(super) struct OneByOne<T> {
    service: Arc<Mutex<T>>,
    running: Arc<std::sync::Mutex<Option<AbortHandle>>>,
    pace: Arc<std::sync::Mutex<Pace>>,
}

impl<T> Clone for OneByOne<T> {
    fn clone(&self) -> Self {
        Self {
            service: self.service.clone(),
            running: self.running.clone(),
            pace: self.pace.clone(),
        }
    }
}

impl<T: Send + 'static> OneByOne<T> {
    pub fn new(service: T, pace: Pace) -> Self {
        Self {
            service: Arc::new(Mutex::new(service)),
            running: Arc::default(),
            pace: Arc::new(std::sync::Mutex::new(pace)),
        }
    }

    /// Whoever stops waiting before the turn comes has not asked anything.
    pub async fn ask<R, F>(&self, question: F) -> Result<R, Fault>
    where
        R: Send + 'static,
        F: for<'a> FnOnce(&'a mut T) -> Asked<'a, R> + Send + 'static,
    {
        let mut service = self.service.clone().lock_owned().await;
        let pace = self.pace.clone();
        let asking = tokio::spawn(async move {
            let began = Instant::now();
            let answer = timeout(LONGEST, question(&mut service)).await;
            let answer = answer.unwrap_or(Err(Fault::Slow));
            let (took, mut pace) = (began.elapsed(), locked(&pace));
            if took >= SLOW {
                pace.gave_up();
            } else if answer.is_ok() {
                pace.answered(took);
            }
            answer
        });
        *locked(&self.running) = Some(asking.abort_handle());
        asking.await.unwrap_or(Err(Fault::Slow))
    }

    /// Cuts off a question that is still running, to end what it uses.
    pub async fn end(&self) -> OwnedMutexGuard<T> {
        if let Some(running) = locked(&self.running).take() {
            running.abort();
        }
        self.service.clone().lock_owned().await
    }

    pub fn is_busy(&self) -> bool {
        self.service.try_lock().is_err()
    }

    /// Nobody should ask now who does not need the answer for an input.
    pub fn is_resting(&self) -> bool {
        locked(&self.pace).is_resting()
    }
}

fn locked<T>(it: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::time::sleep;

    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    /// Counts the questions that the phone works on, and those that it ever got.
    #[derive(Clone, Default)]
    struct Phone {
        open: Arc<AtomicUsize>,
        asked: Arc<AtomicUsize>,
    }

    struct Open(Arc<AtomicUsize>);

    impl Drop for Open {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl Phone {
        async fn list(&self, takes: Duration) -> Result<usize, Fault> {
            let others = self.open.fetch_add(1, Ordering::SeqCst);
            let _open = Open(self.open.clone());
            assert_eq!(others, 0, "two at once");
            let number = self.asked.fetch_add(1, Ordering::SeqCst) + 1;
            sleep(takes).await;
            Ok(number)
        }
    }

    fn lists() -> (Phone, OneByOne<Phone>) {
        let phone = Phone::default();
        let pace = Pace::new(5 * SECOND, 60 * SECOND);
        (phone.clone(), OneByOne::new(phone, pace))
    }

    async fn ask(lists: &OneByOne<Phone>, takes: Duration, wait: Duration) -> Option<usize> {
        let asked = lists.ask(move |phone| Box::pin(phone.list(takes)));
        timeout(wait, asked).await.ok()?.ok()
    }

    #[tokio::test(start_paused = true)]
    async fn a_question_that_nobody_waits_for_ends_before_the_next() {
        let (phone, lists) = lists();
        assert_eq!(ask(&lists, 8 * SECOND, SECOND).await, None);
        assert!(lists.is_busy());
        // Those who give up before their turn ask nothing.
        assert_eq!(ask(&lists, SECOND, SECOND).await, None);
        assert_eq!(ask(&lists, SECOND, SECOND).await, None);
        // The answer is to its own question, and not to the one from before.
        assert_eq!(ask(&lists, SECOND, 10 * SECOND).await, Some(2));
        assert_eq!(phone.asked.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_question_without_an_answer_is_cut_off_in_the_end() {
        let (phone, lists) = lists();
        assert_eq!(ask(&lists, 3600 * SECOND, SECOND).await, None);
        assert_eq!(ask(&lists, SECOND, 40 * SECOND).await, Some(2));
        assert_eq!(phone.open.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn ending_cuts_a_question_off_at_once() {
        let (phone, lists) = lists();
        assert_eq!(ask(&lists, 3600 * SECOND, SECOND).await, None);
        let began = Instant::now();
        drop(lists.end().await);
        assert!(began.elapsed() < SECOND);
        assert_eq!(phone.open.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn the_phone_rests_longer_each_time_until_it_answers_quickly() {
        let (_, lists) = lists();
        let mut rests = Vec::new();
        for _ in 0..6 {
            ask(&lists, 6 * SECOND, 10 * SECOND).await;
            let began = Instant::now();
            while lists.is_resting() {
                sleep(SECOND).await;
            }
            rests.push(began.elapsed().as_secs());
        }
        assert_eq!(rests, [5, 10, 20, 40, 60, 60]);
        // An answer that is only a little late changes nothing.
        ask(&lists, 3 * SECOND, 10 * SECOND).await;
        ask(&lists, 6 * SECOND, 10 * SECOND).await;
        sleep(50 * SECOND).await;
        assert!(lists.is_resting());
        // Whoever needs an answer for an input still gets one meanwhile.
        assert!(ask(&lists, SECOND, 10 * SECOND).await.is_some());
        assert!(!lists.is_resting());
        ask(&lists, 6 * SECOND, 10 * SECOND).await;
        sleep(6 * SECOND).await;
        assert!(!lists.is_resting());
    }
}
