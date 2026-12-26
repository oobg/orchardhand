//! What an `ohand login` means for everybody else: it can be ended from outside, and the
//! owner's page shows no picture from while it runs.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use crate::cli::switcher::{Memory, Still};

/// A picture is older than it seems, so this long afterwards one can still be from before.
const LATE: Duration = Duration::from_secs(2);
const LOOK: Duration = Duration::from_millis(50);

/// The logins that wait, and the one that runs.
#[derive(Clone, Default)]
pub struct Logins(Arc<Mutex<Now>>);

#[derive(Default)]
struct Now {
    /// Each with what ends it, from when it came until it has its answer.
    coming: BTreeMap<u64, CancellationToken>,
    next: u64,
    is_running: bool,
    ended: Option<Instant>,
    #[cfg(test)]
    for_tests: ForTests,
}

#[cfg(test)]
#[derive(Default)]
struct ForTests {
    /// Runs once, while the next login still counts as running and nobody else has a turn.
    at_end: Option<Box<dyn FnOnce() + Send>>,
    /// Instead of [`LATE`].
    late: Option<Duration>,
}

/// A login that waits or runs, until this is dropped.
pub(crate) struct Login {
    logins: Logins,
    number: u64,
    ends: CancellationToken,
}

impl Login {
    /// Cancelled when the login is to end. That is for good.
    pub(crate) fn ends(&self) -> CancellationToken {
        self.ends.clone()
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.logins.now().coming.remove(&self.number);
    }
}

/// A login runs until this is dropped.
pub(crate) struct Running {
    logins: Logins,
    /// What is said about the screen stands still too.
    screen: Option<Still>,
}

impl Drop for Running {
    fn drop(&mut self) {
        #[cfg(test)]
        {
            let at_end = self.logins.now().for_tests.at_end.take();
            at_end.into_iter().for_each(|at_end| at_end());
        }
        // Whoever waits for the end hears of the screen as it is then.
        drop(self.screen.take());
        let mut now = self.logins.now();
        now.is_running = false;
        now.ended = Some(Instant::now());
    }
}

impl Now {
    #[cfg(not(test))]
    fn late(&self) -> Duration {
        LATE
    }

    #[cfg(test)]
    fn late(&self) -> Duration {
        self.for_tests.late.unwrap_or(LATE)
    }
}

#[cfg(test)]
impl Logins {
    pub(crate) fn at_end(&self, then: impl FnOnce() + Send + 'static) {
        self.now().for_tests.at_end = Some(Box::new(then));
    }

    pub(crate) fn hides_for(&self, late: Duration) {
        self.now().for_tests.late = Some(late);
    }

    pub(crate) fn ended(&self) -> Option<Instant> {
        self.now().ended
    }
}

impl Logins {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn comes(&self) -> Login {
        let ends = CancellationToken::new();
        let mut now = self.now();
        let number = now.next;
        now.next += 1;
        now.coming.insert(number, ends.clone());
        Login {
            logins: self.clone(),
            number,
            ends,
        }
    }

    pub(crate) fn begin(&self, screen: &Memory) -> Running {
        let screen = Some(screen.stands_still());
        self.now().is_running = true;
        Running {
            logins: self.clone(),
            screen,
        }
    }

    /// Ends every login that is there now, also one that waits. `false` when there is none.
    pub(crate) fn end(&self) -> bool {
        let now = self.now();
        now.coming.values().for_each(CancellationToken::cancel);
        !now.coming.is_empty()
    }

    pub fn is_running(&self) -> bool {
        self.now().is_running
    }

    /// Ends once no login runs.
    pub(crate) async fn over(&self) {
        while self.is_running() {
            sleep(LOOK).await;
        }
    }

    /// Whether pictures without a time are left out, see [`Self::may_show`].
    pub fn needs_times(&self) -> bool {
        self.now().ended.is_some()
    }

    /// Whether a picture may be shown that came then, and was made at that time as far as
    /// its timestamp tells. After a login, one that has none may always be from before.
    pub fn may_show(&self, made: Option<Instant>, came: Instant) -> bool {
        let now = self.now();
        let late = now.late();
        let is_later = |ended| made.is_some_and(|made| made.min(came) >= ended + late);
        !now.is_running && now.ended.is_none_or(is_later)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_picture_from_while_a_login_runs_is_shown() {
        let (logins, start) = (Logins::default(), Instant::now());
        assert!(logins.may_show(None, start));
        let running = logins.begin(&Memory::new(None));
        assert!(!logins.may_show(None, start), "not even one from before");
        assert!(!logins.may_show(Some(start), Instant::now()));
        drop(running);
        let ended = Instant::now();
        let later = ended + 2 * LATE;
        assert!(!logins.may_show(Some(ended), later), "it came late");
        assert!(!logins.may_show(Some(later), ended));
        assert!(
            !logins.may_show(None, later),
            "nobody knows when it was made"
        );
        assert!(logins.may_show(Some(later), later));
    }

    #[test]
    fn every_login_that_is_there_ends_and_none_that_comes_later() {
        let logins = Logins::default();
        assert!(!logins.end());
        let (runs, waits) = (logins.comes(), logins.comes());
        assert!(logins.end());
        assert!(runs.ends().is_cancelled() && waits.ends().is_cancelled());
        assert!(!logins.comes().ends().is_cancelled());
        drop((runs, waits));
        assert!(!logins.end());
    }
}
