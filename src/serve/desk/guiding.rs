//! When an agent may leave Settings, which it may open for the owner and see only a part
//! of. The owner may be typing there, so in every other case it is refused.

use std::{cell::RefCell, time::Duration};

use tokio::{
    sync::watch,
    time::{Instant, timeout},
};

use super::super::{access::Access, state::SETTINGS};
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
pub(super) struct Grants {
    opened: Option<Opened>,
    /// The owner gave control back, and whether that was in Settings.
    given: Option<(Instant, watch::Receiver<Option<bool>>)>,
}

struct Opened {
    by: String,
    at: Instant,
    /// When it last showed that Settings was in front and nobody typed.
    known: Instant,
}

impl Opened {
    fn counts(&self, by: &str, now: Instant) -> bool {
        self.by == by && now - self.known <= OPENED && now - self.at <= READ
    }
}

#[derive(Default)]
pub(super) struct Guiding(RefCell<Grants>);

fn is_settings(front: &Front) -> bool {
    matches!(front, Front::App(id) if id.eq_ignore_ascii_case(SETTINGS))
}

/// Whether agents may open Settings and do nothing else in it.
fn is_on(access: &dyn Access) -> bool {
    access.is_protected(SETTINGS) == Ok(true) && access.may_open(SETTINGS) == Ok(true)
}

impl Guiding {
    pub fn saw(&self, front: &Front) {
        if !is_settings(front) {
            self.end();
        }
    }

    /// From now on nobody may leave it.
    pub fn end(&self) -> Grants {
        self.0.take()
    }

    /// When what [`Self::end`] was for did not happen.
    pub fn go_on(&self, grants: Grants) {
        self.0.replace(grants);
    }

    /// Settings was not in front before.
    pub fn opened(&self, connection: &str) {
        let now = Instant::now();
        self.0.replace(Grants {
            opened: Some(Opened {
                by: connection.to_owned(),
                at: now,
                known: now,
            }),
            given: None,
        });
    }

    /// Somebody types there, so an agent may no longer leave because it opened it.
    pub fn typing(&self) {
        self.0.borrow_mut().opened = None;
    }

    /// This connection asked for the screen at that time, and got this one of Settings.
    pub fn read(&self, connection: &str, asked: Instant, tree: &Tree) {
        if guide::is_typing(tree) {
            return self.typing();
        }
        // What is missing could be the keyboard.
        if !tree.has_everything() {
            return;
        }
        let mut grants = self.0.borrow_mut();
        let opened = grants.opened.as_mut();
        if let Some(opened) = opened.filter(|opened| opened.counts(connection, asked)) {
            opened.known = asked;
        }
    }

    /// This connection opens another screen of Settings.
    pub fn tapped(&self, connection: &str) {
        let opened = &mut self.0.borrow_mut().opened;
        opened.take_if(|opened| opened.by != connection);
    }

    /// The owner gave control back. Asks what is in front, without waiting for the answer.
    pub fn given(&self, access: &dyn Access, control: &Control) {
        if !is_on(access) {
            return;
        }
        let (tx, answer) = watch::channel(None);
        let control = control.clone();
        tokio::spawn(async move {
            let front = timeout(ANSWER, control.front()).await;
            tx.send_replace(Some(matches!(front, Ok(Ok(front)) if is_settings(&front))));
        });
        self.0.replace(Grants {
            opened: None,
            given: Some((Instant::now(), answer)),
        });
    }

    /// For when Settings is in front.
    pub async fn may_leave(&self, connection: &str) -> bool {
        let given = {
            let grants = self.0.borrow();
            let opened = grants.opened.as_ref();
            if opened.is_some_and(|opened| opened.counts(connection, Instant::now())) {
                return true;
            }
            let given = grants.given.as_ref();
            given.filter(|(at, _)| at.elapsed() <= GIVEN).cloned()
        };
        let Some((_, mut answer)) = given else {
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

    #[tokio::test(start_paused = true)]
    async fn nobody_may_leave_settings_after_a_while() {
        let guiding = Guiding::default();
        assert!(!guiding.may_leave("one").await);
        guiding.opened("one");
        advance(OPENED).await;
        assert!(guiding.may_leave("one").await && !guiding.may_leave("other").await);
        advance(Duration::from_secs(1)).await;
        assert!(!guiding.may_leave("one").await);

        let (_tx, answer) = watch::channel(Some(true));
        guiding.0.borrow_mut().given = Some((Instant::now(), answer));
        advance(GIVEN).await;
        assert!(guiding.may_leave("other").await);
        guiding.saw(&Front::App("com.apple.preferences".into()));
        assert!(guiding.may_leave("other").await);
        advance(Duration::from_secs(1)).await;
        assert!(!guiding.may_leave("other").await);

        guiding.opened("one");
        guiding.saw(&Front::Home);
        assert!(!guiding.may_leave("one").await);
    }

    #[tokio::test(start_paused = true)]
    async fn reading_settings_makes_it_longer_but_not_forever() {
        let row = (1, "com.apple.settings.general");
        let calm = screen(&[row]).await;
        let guiding = Guiding::default();
        guiding.opened("one");
        for _ in 0..10 {
            advance(OPENED).await;
            guiding.read("one", Instant::now(), &calm);
        }
        assert!(guiding.may_leave("one").await);
        advance(Duration::from_secs(1)).await;
        guiding.read("one", Instant::now(), &calm);
        assert!(!guiding.may_leave("one").await);

        // Too late, by another one, and after something else was in front.
        guiding.opened("one");
        advance(OPENED).await;
        guiding.read("other", Instant::now(), &calm);
        advance(Duration::from_secs(1)).await;
        guiding.read("one", Instant::now(), &calm);
        assert!(!guiding.may_leave("one").await);
        guiding.opened("one");
        guiding.saw(&Front::Home);
        guiding.read("one", Instant::now(), &calm);
        assert!(!guiding.may_leave("one").await);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reading_with_parts_left_out_does_not_make_it_longer() {
        let mut part = screen(&[(1, "com.apple.settings.general")]).await;
        part.warnings.push(LEFT_OUT);
        let guiding = Guiding::default();
        guiding.opened("one");
        advance(OPENED).await;
        guiding.read("one", Instant::now(), &part);
        assert!(guiding.may_leave("one").await);
        advance(Duration::from_secs(1)).await;
        assert!(!guiding.may_leave("one").await);
    }

    #[tokio::test(start_paused = true)]
    async fn typing_ends_the_time_of_an_agent_but_not_what_the_owner_gave() {
        let typing = screen(&[(1, "com.apple.settings.general"), (1 << 5, "a")]).await;
        let guiding = Guiding::default();
        for reader in ["one", "other"] {
            guiding.opened("one");
            guiding.read(reader, Instant::now(), &typing);
            assert!(!guiding.may_leave("one").await);
        }
        let (_tx, answer) = watch::channel(Some(true));
        guiding.0.borrow_mut().given = Some((Instant::now(), answer));
        guiding.read("one", Instant::now(), &typing);
        assert!(guiding.may_leave("one").await);
    }

    #[tokio::test(start_paused = true)]
    async fn only_its_own_taps_keep_settings_for_an_agent() {
        let guiding = Guiding::default();
        guiding.opened("one");
        guiding.tapped("one");
        assert!(guiding.may_leave("one").await);
        guiding.tapped("other");
        assert!(!guiding.may_leave("one").await && !guiding.may_leave("other").await);
    }
}
