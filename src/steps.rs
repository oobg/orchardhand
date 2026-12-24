//! What happens on the way to the iPhone, one step at a time, so that a failure
//! says how far it got. Steps never name the iPhone's address, a key or
//! what was sent.

use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use tokio::time::timeout;

use crate::phone::{Error, Result};

pub struct Steps<'a> {
    say: &'a (dyn Fn(&str) + Sync),
    now: Mutex<Option<(String, Instant)>>,
}

impl<'a> Steps<'a> {
    /// `say` gets one line for every step that ended.
    pub fn new(say: &'a (dyn Fn(&str) + Sync)) -> Self {
        Self {
            say,
            now: Mutex::new(None),
        }
    }

    pub(crate) async fn take<T>(
        &self,
        name: impl Into<String>,
        work: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        // These futures are large, and each one inside another adds up.
        let work = Box::pin(work);
        *self.now() = Some((name.into(), Instant::now()));
        match work.await {
            Ok(done) => {
                if let Some((name, began)) = self.now().take() {
                    (self.say)(&format!("Done: {name}, {}", seconds(began)));
                }
                Ok(done)
            }
            Err(e) => Err(self.failed(e)),
        }
    }

    /// Give up on all steps together.
    pub(crate) async fn within<T>(
        &self,
        limit: Duration,
        work: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        match timeout(limit, Box::pin(work)).await {
            Ok(result) => result,
            Err(_) => Err(self.failed(Error::Connect("it did not answer in time".into()))),
        }
    }

    fn failed(&self, e: Error) -> Error {
        let Some((name, began)) = self.now().take() else {
            return e;
        };
        let (why, e) = match e {
            Error::Connect(why) => (why.clone(), Error::Connect(format!("{name}: {why}"))),
            e => (e.to_string(), e),
        };
        (self.say)(&format!("Failed: {name}, {}: {why}", seconds(began)));
        e
    }

    fn now(&self) -> std::sync::MutexGuard<'_, Option<(String, Instant)>> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn seconds(began: Instant) -> String {
    format!("{:.2} s", began.elapsed().as_secs_f64())
}
