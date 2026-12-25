//! When an agent may leave Settings, which it may open for the owner and neither see nor
//! use. The owner may be typing there, so in every other case it is refused.

use std::{cell::RefCell, time::Duration};

use tokio::{
    sync::watch,
    time::{Instant, timeout},
};

use super::super::{access::Access, state::SETTINGS};
use crate::control::{Control, Front};

/// The iPhone does not say later what was in front meanwhile. So opening it only counts
/// for this long, which is too short to go away and come back to type something.
const OPENED: Duration = Duration::from_secs(30);
/// How long it counts that the owner gave control back in Settings.
const GIVEN: Duration = Duration::from_secs(5 * 60);
/// For the question about what is in front when the owner gives control back.
const ANSWER: Duration = Duration::from_secs(10);

/// Nothing else has been seen in front since any of these.
#[derive(Default)]
pub(super) struct Grants {
    /// The connection that opened Settings.
    opened: Option<(String, Instant)>,
    /// The owner gave control back, and whether that was in Settings.
    given: Option<(Instant, watch::Receiver<Option<bool>>)>,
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
        self.0.replace(Grants {
            opened: Some((connection.to_owned(), Instant::now())),
            given: None,
        });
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
            if opened.is_some_and(|(by, at)| by == connection && at.elapsed() <= OPENED) {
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
}
