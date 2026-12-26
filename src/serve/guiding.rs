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

use tokio_util::task::AbortOnDropHandle;

use super::state::SETTINGS;
use crate::{
    cli::switcher::Memory,
    control::{Control, Front, Fronts, Heard, tree::Tree},
    guide,
};

/// The iPhone does not say later what was in front meanwhile. So for a tap, opening it only
/// counts for this long, which is too short to go away and come back to type something.
const OPENED: Duration = Duration::from_secs(30);
/// It can be read for this long, and each reading makes the time for a tap begin again.
const READ: Duration = Duration::from_secs(5 * 60);
/// How long it counts that the owner gave control back in Settings.
const GIVEN: Duration = Duration::from_secs(5 * 60);
/// What the iPhone tells on its own can be this late, see [`crate::control::Limits::news`].
const LATE: Duration = Duration::from_secs(2);
/// For the question about what is in front when the owner gives control back.
const ANSWER: Duration = Duration::from_secs(10);

/// Nothing else has been seen in front since any of these.
#[derive(Default)]
pub(crate) struct Grants {
    /// A wait must not span a departure and a fresh grant, even for the same reader.
    id: [u8; 16],
    opened: Option<Opened>,
    /// The owner gave control back, and whether that was in Settings.
    given: Option<Given>,
    /// How often the iPhone had told by then that something else came.
    departures: u64,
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
    fn is_for(&self, by: &str, takes: u64, now: Instant) -> bool {
        (&*self.by, self.takes) == (by, takes) && now - self.at <= READ
    }

    /// Whether nobody typed there a moment ago either.
    fn is_calm(&self, now: Instant) -> bool {
        now - self.known <= OPENED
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

/// What one connection to the iPhone tells about what is in front.
struct Teller {
    fronts: Fronts,
    /// The last that was clear.
    last: Option<Heard>,
}

impl Teller {
    /// Goes on with the one from before while it is the same.
    fn next(before: Option<Self>, now: Option<Fronts>) -> Option<Self> {
        let now = now?;
        match before {
            Some(before) if before.fronts.same_channel(&now) => Some(before),
            _ => Some(Self {
                fronts: now,
                last: None,
            }),
        }
    }

    /// While Settings opens, the iPhone can still tell of the app before it or of the Home
    /// Screen. So that only counts once it had told of Settings, or later than any late news.
    fn pass_on(&mut self, guiding: &Guiding) {
        let Some(heard) = self.fronts.borrow_and_update().clone() else {
            return;
        };
        // Two apps at once say nothing yet. What comes next does.
        if matches!(heard.front, Front::Hidden | Front::Unclear(_)) {
            return;
        }
        let was_there = self.last.as_ref().filter(|last| is_settings(&last.front));
        let has_left = if is_settings(&heard.front) {
            // Only the latest news is kept, so this may be all that shows it.
            was_there.is_some_and(|last| last.since != heard.since)
        } else {
            was_there.is_some() || guiding.is_newer(heard.asked)
        };
        if has_left {
            guiding.departed();
        }
        self.last = Some(heard);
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
        let mut grants = self.grants();
        let departures = grants.departures;
        std::mem::replace(
            &mut *grants,
            Grants {
                departures,
                ..Grants::default()
            },
        )
    }

    /// When what [`Self::end`] was for did not happen.
    pub fn go_on(&self, before: Grants) {
        let mut grants = self.grants();
        if grants.departures == before.departures {
            *grants = before;
        }
    }

    /// Hears what the iPhone tells on its own, also while nobody asks. It ends with what
    /// this returns.
    pub fn follow(&self, screen: &Memory) -> AbortOnDropHandle<()> {
        let (guiding, shown) = (self.clone(), screen.shown().clone());
        AbortOnDropHandle::new(tokio::spawn(async move {
            let mut news = shown.news();
            let mut teller: Option<Teller> = None;
            loop {
                news.borrow_and_update();
                // Also the last word of one that has ended.
                if let Some(teller) = &mut teller {
                    teller.pass_on(&guiding);
                }
                let now = shown.signs().fronts;
                teller = Teller::next(teller, now);
                if let Some(teller) = &mut teller {
                    teller.pass_on(&guiding);
                }
                let tells = async {
                    match &mut teller {
                        Some(teller) => drop(teller.fronts.changed().await),
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    () = tells => {}
                    _ = news.changed() => {}
                }
            }
        }))
    }

    /// The iPhone told that something else is in front, or was since Settings came.
    fn departed(&self) {
        let mut grants = self.grants();
        *grants = Grants {
            departures: grants.departures + 1,
            ..Grants::default()
        };
    }

    /// Whether what was asked for at this time is surely from after the last grant.
    fn is_newer(&self, asked: Instant) -> bool {
        let grants = self.grants();
        let opened = grants.opened.as_ref().map(|opened| opened.at);
        let given = grants.given.as_ref().map(|given| given.at);
        opened.max(given).is_some_and(|at| at + LATE < asked)
    }

    /// From now on nobody may, unless it turns out that nothing was sent.
    pub fn leaving(&self) -> Leaving {
        Leaving(Some(self.clone()))
    }

    /// Only for comparing two permitted observations. This does not grant access.
    pub fn grant_id(&self) -> [u8; 16] {
        self.grants().id
    }

    /// Settings was not in front before.
    pub fn opened(&self, connection: &str, takes: u64) {
        let now = Instant::now();
        let mut grants = self.grants();
        grants.id = *uuid::Uuid::new_v4().as_bytes();
        grants.given = None;
        grants.opened = Some(Opened {
            by: connection.to_owned(),
            takes,
            at: now,
            known: now,
        });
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
        if let Some(opened) = opened.filter(|opened| opened.is_for(connection, takes, asked)) {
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
        let mut grants = self.grants();
        grants.id = *uuid::Uuid::new_v4().as_bytes();
        grants.opened = None;
        grants.given = Some(Given {
            at: Instant::now(),
            takes,
            was_there: answer,
        });
    }

    /// Whether this connection may read Settings, which is in front. The owner may need a
    /// minute there before it is read again.
    pub async fn may_read(&self, connection: &str, takes: u64) -> bool {
        self.may(connection, takes, |_| true).await
    }

    /// Whether it may also tap there and leave it. That takes a reading from a moment ago.
    pub async fn may_act(&self, connection: &str, takes: u64) -> bool {
        let now = Instant::now();
        self.may(connection, takes, |opened| opened.is_calm(now))
            .await
    }

    async fn may(&self, connection: &str, takes: u64, also: impl Fn(&Opened) -> bool) -> bool {
        let given = {
            let grants = self.grants();
            let opened = grants.opened.as_ref();
            let is_for = |opened: &Opened| opened.is_for(connection, takes, Instant::now());
            if opened.is_some_and(|opened| is_for(opened) && also(opened)) {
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

        assert!(!guiding.may_read("one", 0).await);

        // By another one, and after something else was in front.
        guiding.opened("one", 0);
        advance(OPENED).await;
        guiding.read("other", 0, Instant::now(), &calm);
        advance(Duration::from_secs(1)).await;
        assert!(!guiding.may_act("one", 0).await && !guiding.may_read("other", 0).await);
        guiding.opened("one", 0);
        guiding.saw(&Front::Home);
        guiding.read("one", 0, Instant::now(), &calm);
        assert!(!guiding.may_act("one", 0).await);
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_minute_it_has_to_be_read_again_before_a_tap() {
        let calm = screen(&[(1, "com.apple.settings.general")]).await;
        let guiding = Guiding::default();
        guiding.opened("one", 0);
        advance(Duration::from_secs(60)).await;
        assert!(guiding.may_read("one", 0).await && !guiding.may_act("one", 0).await);
        assert!(!guiding.may_read("one", 1).await && !guiding.may_read("other", 0).await);
        guiding.read("one", 0, Instant::now(), &calm);
        assert!(guiding.may_act("one", 0).await);
        guiding.typing();
        assert!(!guiding.may_read("one", 0).await);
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
    async fn what_the_iphone_tells_on_its_own_ends_it() {
        let settings = || Front::App(SETTINGS.into());
        let notes = || Front::App("com.example.notes".into());
        let unclear = || Front::Unclear("two".into());
        let heard = |front, since, is_moving: bool| {
            Some(Heard {
                front,
                since,
                asked: Instant::now(),
                moving_since: is_moving.then_some(since),
            })
        };
        // What it tells after the agent opened Settings, and whether that ends it.
        let cases = [
            (
                "it opens",
                vec![notes(), Front::Home, unclear(), settings()],
                false,
            ),
            ("it stays", vec![settings(), unclear()], false),
            ("Home", vec![settings(), Front::Home], true),
            ("the lock", vec![settings(), Front::Locked], true),
            ("another app", vec![settings(), unclear(), notes()], true),
            (
                "away and back",
                vec![settings(), Front::Home, settings()],
                true,
            ),
        ];
        for (name, fronts, ends) in cases {
            let guiding = Guiding::default();
            guiding.opened("one", 0);
            let (tx, told) = watch::channel(None);
            let mut teller = Teller::next(None, Some(told)).unwrap();
            for front in fronts {
                advance(Duration::from_millis(100)).await;
                tx.send_replace(heard(front, Instant::now(), true));
                teller.pass_on(&guiding);
            }
            assert_eq!(guiding.may_read("one", 0).await, !ends, "{name}");
        }

        // Nobody looked while something else was there.
        let guiding = Guiding::default();
        guiding.opened("one", 0);
        let (tx, told) = watch::channel(heard(settings(), Instant::now(), false));
        let mut teller = Teller::next(None, Some(told)).unwrap();
        teller.pass_on(&guiding);
        assert!(guiding.may_read("one", 0).await);
        advance(Duration::from_secs(1)).await;
        tx.send_replace(heard(settings(), Instant::now(), false));
        teller.pass_on(&guiding);
        assert!(!guiding.may_read("one", 0).await);

        // Too late to be from before it was opened.
        guiding.opened("one", 0);
        advance(LATE + Duration::from_secs(1)).await;
        let (_tx, told) = watch::channel(heard(Front::Home, Instant::now(), false));
        let mut teller = Teller::next(None, Some(told)).unwrap();
        teller.pass_on(&guiding);
        assert!(!guiding.may_read("one", 0).await);
    }

    #[tokio::test(start_paused = true)]
    async fn an_input_that_was_not_sent_does_not_bring_back_what_ended_meanwhile() {
        let guiding = Guiding::default();
        guiding.opened("one", 0);
        let grants = guiding.end();
        assert!(!guiding.may_act("one", 0).await);
        guiding.go_on(grants);
        assert!(guiding.may_act("one", 0).await);
        let grants = guiding.end();
        guiding.departed();
        guiding.go_on(grants);
        assert!(!guiding.may_act("one", 0).await);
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
