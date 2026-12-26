//! When an agent may read, tap and leave Settings, which it may open for the owner and see
//! only a part of. The owner may be busy there, so in every other case it is refused. The
//! server and the commands of this computer share one of these.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use tokio::{
    sync::watch,
    time::{Instant, timeout},
};

use super::state::SETTINGS;
use crate::{
    control::{Control, Front, tree::Tree},
    guide,
};

/// The iPhone does not say later what was in front meanwhile. So opening it only counts
/// for this long, which is too short to go away and come back to type something.
const OPENED: Duration = Duration::from_secs(30);
/// Reading it again and again does not make that longer than this.
const READ: Duration = Duration::from_secs(5 * 60);
/// How long it counts that the owner gave control back in Settings.
const GIVEN: Duration = Duration::from_secs(5 * 60);
/// For the question about what is in front when the owner gives control back.
const ANSWER: Duration = Duration::from_secs(10);

/// Nothing else has been seen in front since any of these.
#[derive(Default)]
pub(crate) struct Grants {
    opened: Option<Opened>,
    /// The owner gave control back, and whether that was in Settings.
    given: Option<Given>,
}

#[derive(Clone)]
struct Given {
    at: Instant,
    takes: u64,
    was_there: watch::Receiver<Option<bool>>,
}

struct Opened {
    by: String,
    /// How often the owner had taken control then. After another take it is worth nothing.
    takes: u64,
    at: Instant,
    /// When it last showed that Settings was in front and nobody typed.
    known: Instant,
}

impl Opened {
    fn counts(&self, by: &str, takes: u64, now: Instant) -> bool {
        (&*self.by, self.takes) == (by, takes)
            && now - self.known <= OPENED
            && now - self.at <= READ
    }
}

#[derive(Clone, Default)]
pub(crate) struct Guiding(Arc<Mutex<Grants>>);

/// An input that could leave Settings. This also counts when it is dropped halfway.
pub(crate) struct Leaving(Option<Guiding>);

impl Leaving {
    pub fn stayed(mut self) {
        self.0 = None;
    }
}

impl Drop for Leaving {
    fn drop(&mut self) {
        if let Some(guiding) = &self.0 {
            guiding.end();
        }
    }
}

pub(crate) fn is_settings(front: &Front) -> bool {
    matches!(front, Front::App(id) if id.eq_ignore_ascii_case(SETTINGS))
}

impl Guiding {
    fn grants(&self) -> MutexGuard<'_, Grants> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn saw(&self, front: &Front) {
        if !is_settings(front) {
            self.end();
        }
    }

    /// From now on nobody may leave it.
    pub fn end(&self) -> Grants {
        std::mem::take(&mut *self.grants())
    }

    /// When what [`Self::end`] was for did not happen.
    pub fn go_on(&self, grants: Grants) {
        *self.grants() = grants;
    }

    /// From now on nobody may, unless it turns out that nothing was sent.
    pub fn leaving(&self) -> Leaving {
        Leaving(Some(self.clone()))
    }

    /// Settings was not in front before.
    pub fn opened(&self, connection: &str, takes: u64) {
        let now = Instant::now();
        *self.grants() = Grants {
            opened: Some(Opened {
                by: connection.to_owned(),
                takes,
                at: now,
                known: now,
            }),
            given: None,
        };
    }

    /// Somebody types there, so an agent may no longer leave because it opened it.
    pub fn typing(&self) {
        self.grants().opened = None;
    }

    /// This connection asked for the screen at that time, and got this one of Settings.
    pub fn read(&self, connection: &str, takes: u64, asked: Instant, tree: &Tree) {
        if guide::is_typing(tree) {
            return self.typing();
        }
        // What is missing could be the keyboard.
        if !tree.has_everything() {
            return;
        }
        let mut grants = self.grants();
        let opened = grants.opened.as_mut();
        if let Some(opened) = opened.filter(|opened| opened.counts(connection, takes, asked)) {
            opened.known = asked;
        }
    }

    /// This connection opens another screen of Settings.
    pub fn tapped(&self, connection: &str) {
        let opened = &mut self.grants().opened;
        opened.take_if(|opened| opened.by != connection);
    }

    /// The owner gave control back after so many takes, and agents may open Settings. Asks
    /// what is in front, without waiting for the answer.
    pub fn given(&self, takes: u64, control: &Control) {
        let (tx, answer) = watch::channel(None);
        let control = control.clone();
        tokio::spawn(async move {
            let front = timeout(ANSWER, control.front()).await;
            tx.send_replace(Some(matches!(front, Ok(Ok(front)) if is_settings(&front))));
        });
        *self.grants() = Grants {
            opened: None,
            given: Some(Given {
                at: Instant::now(),
                takes,
                was_there: answer,
            }),
        };
    }

    /// Whether this connection may read, tap and leave Settings, which is in front.
    pub async fn may_act(&self, connection: &str, takes: u64) -> bool {
        let given = {
            let grants = self.grants();
            let opened = grants.opened.as_ref();
            if opened.is_some_and(|opened| opened.counts(connection, takes, Instant::now())) {
                return true;
            }
            let given = grants.given.as_ref();
            given
                .filter(|given| given.takes == takes && given.at.elapsed() <= GIVEN)
                .cloned()
        };
        let Some(Given {
            was_there: mut answer,
            ..
        }) = given
        else {
            return false;
        };
        let answer = timeout(ANSWER, answer.wait_for(Option::is_some)).await;
        matches!(answer, Ok(Ok(was_there)) if *was_there == Some(true))
    }
}

#[cfg(test)]
mod tests {
    use tokio::time::advance;

    use super::*;
    use crate::{control::tree::LEFT_OUT, guide::tests::screen};

    fn given(was_there: watch::Receiver<Option<bool>>) -> Given {
        let (at, takes) = (Instant::now(), 0);
        Given {
            at,
            takes,
            was_there,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_take_ends_all_of_it() {
        let guiding = Guiding::default();
        guiding.opened("one", 1);
        assert!(guiding.may_act("one", 1).await && !guiding.may_act("one", 2).await);
        let (_tx, answer) = watch::channel(Some(true));
        guiding.grants().given = Some(given(answer));
        assert!(guiding.may_act("one", 0).await && !guiding.may_act("one", 2).await);
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_may_leave_settings_after_a_while() {
        let guiding = Guiding::default();
        assert!(!guiding.may_act("one", 0).await);
        guiding.opened("one", 0);
        advance(OPENED).await;
        assert!(guiding.may_act("one", 0).await && !guiding.may_act("other", 0).await);
        advance(Duration::from_secs(1)).await;
        assert!(!guiding.may_act("one", 0).await);

        let (_tx, answer) = watch::channel(Some(true));
        guiding.grants().given = Some(given(answer));
        advance(GIVEN).await;
        assert!(guiding.may_act("other", 0).await);
        guiding.saw(&Front::App("com.apple.preferences".into()));
        assert!(guiding.may_act("other", 0).await);
        advance(Duration::from_secs(1)).await;
        assert!(!guiding.may_act("other", 0).await);

        guiding.opened("one", 0);
        guiding.saw(&Front::Home);
        assert!(!guiding.may_act("one", 0).await);
    }

    #[tokio::test(start_paused = true)]
    async fn reading_settings_makes_it_longer_but_not_forever() {
        let row = (1, "com.apple.settings.general");
        let calm = screen(&[row]).await;
        let guiding = Guiding::default();
        guiding.opened("one", 0);
        for _ in 0..10 {
            advance(OPENED).await;
            guiding.read("one", 0, Instant::now(), &calm);
        }
        assert!(guiding.may_act("one", 0).await);
        advance(Duration::from_secs(1)).await;
        guiding.read("one", 0, Instant::now(), &calm);
        assert!(!guiding.may_act("one", 0).await);

        // Too late, by another one, and after something else was in front.
        guiding.opened("one", 0);
        advance(OPENED).await;
        guiding.read("other", 0, Instant::now(), &calm);
        advance(Duration::from_secs(1)).await;
        guiding.read("one", 0, Instant::now(), &calm);
        assert!(!guiding.may_act("one", 0).await);
        guiding.opened("one", 0);
        guiding.saw(&Front::Home);
        guiding.read("one", 0, Instant::now(), &calm);
        assert!(!guiding.may_act("one", 0).await);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reading_with_parts_left_out_does_not_make_it_longer() {
        let mut part = screen(&[(1, "com.apple.settings.general")]).await;
        part.warnings.push(LEFT_OUT);
        let guiding = Guiding::default();
        guiding.opened("one", 0);
        advance(OPENED).await;
        guiding.read("one", 0, Instant::now(), &part);
        assert!(guiding.may_act("one", 0).await);
        advance(Duration::from_secs(1)).await;
        assert!(!guiding.may_act("one", 0).await);
    }

    #[tokio::test(start_paused = true)]
    async fn typing_ends_the_time_of_an_agent_but_not_what_the_owner_gave() {
        let typing = screen(&[(1, "com.apple.settings.general"), (1 << 5, "a")]).await;
        let guiding = Guiding::default();
        for reader in ["one", "other"] {
            guiding.opened("one", 0);
            guiding.read(reader, 0, Instant::now(), &typing);
            assert!(!guiding.may_act("one", 0).await);
        }
        let (_tx, answer) = watch::channel(Some(true));
        guiding.grants().given = Some(given(answer));
        guiding.read("one", 0, Instant::now(), &typing);
        assert!(guiding.may_act("one", 0).await);
    }

    #[tokio::test(start_paused = true)]
    async fn only_its_own_taps_keep_settings_for_an_agent() {
        let guiding = Guiding::default();
        guiding.opened("one", 0);
        guiding.tapped("one");
        assert!(guiding.may_act("one", 0).await);
        guiding.tapped("other");
        assert!(!guiding.may_act("one", 0).await && !guiding.may_act("other", 0).await);
    }
}
