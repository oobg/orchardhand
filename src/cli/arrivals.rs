//! Tells others when another app comes to the front, when the iPhone is locked and when
//! something on the screen changes or the screen turns.
//!
//! This loop asks the iPhone nothing. A separate subscription can report the app while
//! input is ready or an agent waits for an app. The rest comes from answers obtained for
//! something else. So it also says when it could not hear anything, and then silence is no
//! answer. See [`Source`].

use std::{pin::Pin, time::Duration};

use tokio::time::{Instant, sleep};

use super::{
    logins::screens,
    rules::{Policy, Rules},
    screen_state::{Place, ScreenState, Signs, Turned, Unknown},
    switcher::Memory,
};
use crate::{
    control::{Front, Fronts},
    notices::{AfterInput, Feed, Kind, Side, Sight, Source},
    serve::desk::Logins,
};

/// How often to look at the owner's rules, which can change without any other news.
const RULES: Duration = Duration::from_millis(200);
/// Between two notices about the screen. Some screens move all the time.
const PAUSE: Duration = Duration::from_secs(1);
/// An input this long before a change may be what caused it. The iPhone tells up to 2
/// seconds late, see [`crate::control::Limits::news`].
const SOON: Duration = Duration::from_secs(3);

/// Something that the iPhone said about what is in front.
struct Word {
    front: Front,
    /// It was so at this time.
    at: Instant,
    /// When it became so. `None` when it may have been so before.
    since: Option<Instant>,
    /// Something is still coming or going.
    is_moving: bool,
}

/// What is known so far. It holds no name of a protected app.
struct Known {
    /// Of the owner's rules. Under other ones, everything begins again.
    stamp: Option<u64>,
    side: Option<Side>,
    is_locked: Option<bool>,
    /// Nothing from before this time counts any more.
    at: Instant,
}

impl Known {
    fn nothing(stamp: Option<u64>) -> Self {
        Self {
            stamp,
            side: None,
            is_locked: None,
            at: Instant::now(),
        }
    }

    /// The first that is known is no news. `sent`: when the last input went out.
    fn learns(
        &mut self,
        word: Word,
        policy: &Policy,
        sent: Option<Instant>,
    ) -> Option<(Kind, Sight)> {
        if word.at < self.at {
            return None;
        }
        let side = match word.front {
            // It says so on the way to another app too.
            Front::Home if word.is_moving => return None,
            Front::Home => Some(Side::Home),
            Front::App(id) if policy.protects(&id) => Some(Side::Hidden),
            Front::App(id) => Some(Side::App(id)),
            Front::Locked => None,
            Front::Hidden | Front::Unclear(_) => return None,
        };
        let after_input = match (word.since, sent) {
            (Some(since), sent) => AfterInput::Known(sent.is_some_and(|at| at + SOON >= since)),
            // Before or after the change, or how long before it, nobody can tell.
            (None, Some(sent)) if sent + SOON >= self.at => AfterInput::Unknown(Unknown::Unknown),
            (None, _) => AfterInput::Known(false),
        };
        self.at = word.at;
        let was_locked = self.is_locked.replace(side.is_none());
        let Some(to) = side else {
            let side = self.side.clone().unwrap_or(Side::Hidden);
            let seen = Sight {
                from: side.clone(),
                to: side,
                after_input,
            };
            return (was_locked == Some(false)).then_some((Kind::Locked, seen));
        };
        let from = self.side.replace(to.clone())?;
        let seen = Sight {
            from,
            to,
            after_input,
        };
        (seen.from != seen.to).then_some((Kind::AppChanged, seen))
    }

    /// The app whose screen may be spoken of. Not one that the owner protects.
    fn open_side(&self) -> Option<&Side> {
        let side = self.side.as_ref().filter(|side| **side != Side::Hidden);
        side.filter(|_| self.is_locked == Some(false))
    }
}

/// Which way the screen was turned when it was last seen in an app that everybody may hear
/// about.
#[derive(Default)]
struct Last {
    /// Of the owner's rules. It stays the same while a login runs.
    stamp: Option<u64>,
    turned: Option<Turned>,
}

impl Last {
    /// What is in front, and which way the screen was turned before and is now. What was so
    /// in a protected app or in one that somebody logged in to is not even remembered.
    fn turns(&mut self, state: &ScreenState, rules: &Rules) -> Option<(Side, Turned, Turned)> {
        let to = state.orientation;
        if to == Turned::Unknown || self.turned == Some(to) {
            return None;
        }
        let side = match (state.place, state.names()) {
            (Place::Home, _) => Side::Home,
            (Place::App, Some(app)) if !screens::is_unnamed(rules, app) => Side::App(app.into()),
            _ => return None,
        };
        let from = self.turned.replace(to)?;
        Some((side, from, to))
    }
}

/// What the iPhone tells on its own, from one connection to it.
struct Teller {
    fronts: Fronts,
    has_app: bool,
    /// Since when the first thing that it told is so, as far as it says. It may have been so
    /// for long.
    first: Option<Instant>,
}

impl Teller {
    /// Goes on with the one from before while it is the same.
    fn next(before: Option<Self>, now: Option<Fronts>) -> Option<Self> {
        let now = now?;
        match before {
            Some(before) if before.fronts.same_channel(&now) => Some(before),
            _ => Some(Self {
                fronts: now,
                has_app: false,
                first: None,
            }),
        }
    }

    /// `None` before it has told anything.
    fn says(&mut self) -> Option<Word> {
        let heard = self.fronts.borrow_and_update().clone()?;
        let first = *self.first.get_or_insert(heard.since);
        let began = heard
            .moving_since
            .map_or(heard.since, |at| at.min(heard.since));
        Some(Word {
            at: heard.asked.max(heard.since),
            since: (heard.since != first).then_some(began),
            is_moving: heard.moving_since.is_some(),
            front: heard.front,
        })
    }
}

/// Never ends. While a login runs, it tells nothing. Otherwise others could count what
/// happens there.
pub(crate) async fn follow(screen: Memory, rules: Rules, logins: Logins, feed: Feed) {
    let shown = screen.shown();
    let mut news = shown.news();
    let mut known = Known::nothing(None);
    let mut last = Last::default();
    let mut teller: Option<Teller> = None;
    let mut flickered = None;
    let mut moved: Pin<Box<dyn Future<Output = ()> + Send + '_>> =
        Box::pin(shown.moved(Instant::now()));
    let mut has_moved = false;
    loop {
        news.borrow_and_update();
        let signs = shown.signs();
        let waiting = signs.waiting.is_some();
        let fronts = signs.fronts.clone().or_else(|| signs.waiting.clone());
        if let (Some(previous), Some(next)) = (&teller, &fronts)
            && !previous.fronts.same_channel(next)
        {
            feed.missed(Source::Fronts);
        }
        teller = Teller::next(teller, fronts);
        let first = teller.as_ref().is_some_and(|t| t.first.is_none());
        let baseline = waiting && first;
        let told = teller.as_mut().and_then(Teller::says);
        let source = (told.is_some() && !first).then_some(signs.source);
        // Read last, so that nothing is told by rules that are over.
        let permitted = rules.permit().ok();
        let now = permitted.as_ref().and_then(Policy::stamp);
        if now.is_none() || now != last.stamp {
            last = Last {
                stamp: now,
                turned: None,
            };
        }
        let policy = permitted.filter(|_| !logins.is_running());
        let stamp = policy.as_ref().and_then(Policy::stamp);
        if stamp.is_none() || stamp != known.stamp {
            known = Known::nothing(stamp);
            feed.hears(Source::Fronts, false);
            feed.hears(Source::Screen, false);
        }
        let is_clear = |word: &Word| !matches!(word.front, Front::Hidden | Front::Unclear(_));
        // Both begin with the same rules as `known`.
        let is_heard = told
            .as_ref()
            .is_some_and(|word| is_clear(word) && word.at >= known.at);
        if let Some(policy) = &policy {
            // The initial process list is a baseline, never a transition.
            // Do not substitute an unrelated query during this subscription.
            let word = if waiting {
                told
            } else {
                told.or_else(|| answered(&signs))
            };
            if baseline && word.is_some() {
                known.side = None;
                known.is_locked = None;
            }
            // Only a usable foreground can synchronize the first stream
            // with an earlier command. An unclear list is still pending.
            let initial_stream = !waiting
                && signs.source == 1
                && is_heard
                && word.as_ref().is_some_and(|w| match w.front {
                    Front::App(_) => true,
                    Front::Home => !w.is_moving,
                    _ => false,
                })
                && teller
                    .as_mut()
                    .is_some_and(|t| !std::mem::replace(&mut t.has_app, true));
            if let Some((kind, seen)) = word.and_then(|w| known.learns(w, policy, signs.sent))
                && !(initial_stream && kind == Kind::AppChanged)
            {
                feed.is_locked(kind == Kind::Locked);
                feed.tell_from(kind, seen, source);
            }
            if let Some((side, from, to)) = last.turns(&screen.state(&rules), &rules) {
                feed.tell_turned(side, from, to);
            }
        }
        feed.is_locked(known.is_locked == Some(true));
        feed.shows(known.side.clone());
        #[cfg(test)]
        if policy.is_some() {
            *feed.observed_channel.lock().unwrap() = Some(if is_heard { signs.source } else { 0 });
        }
        // Passive notifications do not guarantee complete coverage of locks
        // or missed changes. Never turn their silence into a definite timeout.
        feed.hears(Source::Fronts, is_heard && !waiting);

        let side = known
            .open_side()
            .filter(|_| is_heard && !waiting && !screen.is_open());
        feed.hears(Source::Screen, side.is_some() && signs.scene.is_some());
        if signs.flickered != flickered {
            flickered = signs.flickered;
            feed.missed(Source::Screen);
        }
        if std::mem::take(&mut has_moved)
            && let Some(side) = side
        {
            let began = signs.scene.and_then(|scene| scene.changed);
            let is_after = |began| signs.sent.is_some_and(|at| at + SOON >= began);
            let after_input = began.map_or(AfterInput::Unknown(Unknown::Unknown), |began| {
                AfterInput::Known(is_after(began))
            });
            let (from, to) = (side.clone(), side.clone());
            let seen = Sight {
                from,
                to,
                after_input,
            };
            feed.tell_seen(Kind::ScreenChanged, seen);
        }

        let tells = async {
            match &mut teller {
                // Once it has ended, the next look finds none.
                Some(teller) => drop(teller.fronts.changed().await),
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = &mut moved => {
                has_moved = true;
                let since = Instant::now();
                moved = Box::pin(async move {
                    sleep(PAUSE).await;
                    shown.moved(since).await;
                });
            }
            () = tells => {}
            _ = news.changed() => {}
            () = sleep(RULES) => {}
        }
    }
}

/// What the iPhone said when it was asked for something else.
fn answered(signs: &Signs) -> Option<Word> {
    let (front, at) = signs.answer.clone()?;
    Some(Word {
        front,
        at,
        since: None,
        is_moving: false,
    })
}

#[cfg(test)]
mod tests {
    use tokio::{sync::broadcast::Receiver, time::timeout};
    use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

    use super::*;
    use crate::{
        cli::switcher::Watched,
        control::{
            Connect, Device, Input, Touch,
            tree::{Orientation, Surface},
        },
        fake::Fake,
        notices::{Notice, Waited},
        phone::Point,
        serve::state::{Store, temporary},
    };

    const NOTES: &str = "com.example.notes";
    const SHOP: &str = "com.example.shop";
    const BANK: &str = "com.example.bank";
    const CARD: &str = "com.example.card";
    /// Longer than it takes to notice anything here.
    const WHILE: Duration = Duration::from_millis(600);

    fn app(id: &str) -> Front {
        Front::App(id.into())
    }

    struct Desk {
        phone: Fake,
        /// As the control module has it.
        device: Watched<Fake>,
        store: Store,
        screen: Memory,
        logins: Logins,
        feed: Feed,
        heard: Receiver<Notice>,
        _following: AbortOnDropHandle<()>,
    }

    impl Desk {
        /// An iPhone with Notes in front, which the owner uses for a bank and a card too.
        async fn new(tells: bool) -> Self {
            let store = temporary();
            store
                .update(|state| {
                    state.protect(BANK.into());
                    state.protect(CARD.into());
                })
                .unwrap();
            let screen = Memory::new(Some(store.dir().to_owned()));
            let phone = Fake::default();
            phone.show(app(NOTES));
            if tells {
                phone.tells();
            }
            let logins = Logins::default();
            let feed = Feed::new(store.dir(), CancellationToken::new()).with_the_connection();
            let heard = feed.listen();
            let rules = Rules::in_folder(store.dir().to_owned());
            let following = follow(screen.clone(), rules, logins.clone(), feed.clone());
            let mut connect = Watched::new(phone.clone(), screen.watch.clone());
            Self {
                device: connect.connect(&|_| {}).await.unwrap(),
                _following: AbortOnDropHandle::new(tokio::spawn(following)),
                phone,
                store,
                screen,
                logins,
                feed,
                heard,
            }
        }

        /// It is ready for input, and what is in front is known.
        async fn ready(tells: bool) -> Self {
            let mut desk = Self::new(tells).await;
            desk.device.arm(Input::Touch).await.unwrap();
            assert_eq!(desk.asks().await, [""; 0]);
            desk
        }

        /// What is told in the next moment, in short.
        async fn told(&mut self) -> Vec<String> {
            sleep(WHILE).await;
            let mut all = Vec::new();
            while let Ok(notice) = self.heard.try_recv() {
                let told = serde_json::to_value(&notice).unwrap();
                let app = told["app"].as_str().or(told["place"].as_str());
                let after = &told["after_input"];
                all.push(format!(
                    "{} {} {after}",
                    notice.kind.name(),
                    app.unwrap_or("-")
                ));
            }
            all
        }

        async fn shows(&mut self, front: Front) -> Vec<String> {
            self.phone.show(front);
            self.told().await
        }

        /// Somebody asks what is in front for a reason of their own.
        async fn asks(&mut self) -> Vec<String> {
            self.device.ask_front().await.unwrap();
            self.told().await
        }

        /// Somebody reads the screen, which is turned like this.
        async fn reads(&mut self, turned: Orientation) -> Vec<String> {
            let surface = Surface {
                is_of_an_app: true,
                keyboard: None,
            };
            self.device.ask_front().await.unwrap();
            let shown = self.screen.shown();
            shown.was_read(surface, Some(turned), shown.asks());
            self.device.ask_front().await.unwrap();
            sleep(WHILE).await;
            let mut all = Vec::new();
            while let Ok(notice) = self.heard.try_recv() {
                let told = serde_json::to_value(&notice).unwrap();
                if notice.kind == Kind::OrientationChanged {
                    let mut fields: Vec<_> = told.as_object().unwrap().keys().collect();
                    fields.sort_unstable();
                    assert_eq!(fields, ["at", "from", "seq", "to", "type", "v"]);
                    let way = |name: &str| told[name].as_str().unwrap().to_owned();
                    all.push(format!("{} {}", way("from"), way("to")));
                }
            }
            all
        }

        async fn taps(&mut self) {
            let at = Point::new(0.5, 0.5).unwrap();
            self.device.touch(Touch::Down(at)).await.unwrap();
            self.device.touch(Touch::Up(at)).await.unwrap();
        }

        async fn waits(&self, kind: Kind) -> &'static str {
            match self.feed.wait(kind, WHILE).await {
                Waited::Came(_) => "came",
                Waited::Already => "already",
                Waited::TimedOut => "timed_out",
                Waited::Unknown(_) => "unknown",
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_clear_stream_value_is_not_a_change_from_a_query() {
        for first in [Front::Home, Front::Unclear("two apps".into())] {
            let mut desk = Desk::new(false).await;
            assert_eq!(desk.told().await, [""; 0]);
            assert_eq!(desk.asks().await, [""; 0]);
            assert_eq!(desk.feed.observed_side(), Some(Side::App(NOTES.into())));
            desk.phone.show(first);
            desk.phone.tells();
            desk.device.arm(Input::Touch).await.unwrap();
            assert_eq!(desk.told().await, [""; 0]);
            assert_eq!(desk.shows(Front::Home).await, [""; 0]);
            assert_eq!(desk.feed.observed_side(), Some(Side::Home));
            assert_eq!(desk.shows(app(BANK)).await, ["app.changed hidden false"]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn tells_of_each_app_that_the_iphone_names_but_not_of_a_protected_one() {
        let mut desk = Desk::ready(true).await;
        assert_eq!(
            desk.shows(app(SHOP)).await,
            ["app.changed com.example.shop false"]
        );
        assert_eq!(desk.shows(Front::Home).await, ["app.changed home false"]);
        assert_eq!(desk.shows(app(BANK)).await, ["app.changed hidden false"]);
        // That one closed and another opened is the owner's business.
        assert_eq!(desk.shows(app(CARD)).await, [""; 0]);
        // Nobody knows what this is, so it is no news, and silence is no answer.
        assert_eq!(desk.shows(Front::Unclear("two".into())).await, [""; 0]);
        assert_eq!(desk.waits(Kind::AppChanged).await, "unknown");
        assert_eq!(
            desk.shows(app(NOTES)).await,
            ["app.changed com.example.notes false"]
        );
        assert_eq!(desk.waits(Kind::AppChanged).await, "timed_out");
    }

    #[tokio::test(start_paused = true)]
    async fn the_lock_is_an_event_and_the_same_app_after_it_is_none() {
        let mut desk = Desk::ready(true).await;
        assert_eq!(desk.waits(Kind::Locked).await, "timed_out");
        assert_eq!(desk.shows(Front::Locked).await, ["phone.locked - false"]);
        assert_eq!(desk.waits(Kind::Locked).await, "already");
        assert_eq!(desk.shows(app(NOTES)).await, [""; 0]);
        assert_eq!(desk.waits(Kind::Locked).await, "timed_out");
        desk.shows(Front::Locked).await;
        assert_eq!(
            desk.shows(app(SHOP)).await,
            ["app.changed com.example.shop false"]
        );
        // Somebody may unlock it, and nobody would hear that.
        desk.shows(Front::Locked).await;
        desk.device.release().await;
        desk.told().await;
        assert_eq!(desk.waits(Kind::Locked).await, "unknown");
    }

    #[tokio::test(start_paused = true)]
    async fn says_whether_an_input_went_out_shortly_before() {
        let mut desk = Desk::ready(true).await;
        desk.taps().await;
        assert_eq!(
            desk.shows(app(SHOP)).await,
            ["app.changed com.example.shop true"]
        );
        sleep(SOON).await;
        desk.told().await;
        assert_eq!(
            desk.shows(app(NOTES)).await,
            ["app.changed com.example.notes false"]
        );
    }

    /// Then only the answers to other questions show it.
    #[tokio::test(start_paused = true)]
    async fn tells_late_and_admits_it_while_the_iphone_does_not_tell() {
        let mut desk = Desk::ready(false).await;
        assert_eq!(desk.shows(app(SHOP)).await, [""; 0]);
        assert_eq!(desk.waits(Kind::AppChanged).await, "unknown");
        assert_eq!(desk.asks().await, ["app.changed com.example.shop false"]);
        // It may have been there before the tap or come after it.
        desk.taps().await;
        desk.phone.show(app(NOTES));
        assert_eq!(
            desk.asks().await,
            ["app.changed com.example.notes \"unknown\""]
        );
        // It was still the same right after the tap. That is no proof either.
        desk.phone.show(app(SHOP));
        assert_eq!(
            desk.asks().await,
            ["app.changed com.example.shop \"unknown\""]
        );
        sleep(SOON).await;
        desk.asks().await;
        desk.phone.show(Front::Locked);
        assert_eq!(desk.asks().await, ["phone.locked - false"]);
        assert_eq!(desk.waits(Kind::Locked).await, "unknown");
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_so_before_it_listened_has_no_time() {
        let mut desk = Desk::ready(true).await;
        desk.device.release().await;
        desk.taps().await;
        assert_eq!(desk.shows(app(SHOP)).await, [""; 0]);
        assert_eq!(desk.waits(Kind::AppChanged).await, "unknown");
        // A new connection tells from the start.
        desk.phone.tells();
        desk.device.arm(Input::Touch).await.unwrap();
        assert_eq!(
            desk.told().await,
            ["app.changed com.example.shop \"unknown\""]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn tells_nothing_while_the_owner_has_control_or_a_login_runs() {
        let mut desk = Desk::ready(true).await;
        desk.store.update(|state| state.take()).unwrap();
        assert_eq!(desk.told().await, [""; 0]);
        for front in [app(SHOP), Front::Locked, app(NOTES)] {
            assert_eq!(desk.shows(front).await, [""; 0]);
        }
        assert_eq!(desk.waits(Kind::AppChanged).await, "unknown");
        desk.phone.show(app(SHOP));
        desk.store.update(|state| state.give()).unwrap();
        // What the owner did meanwhile is no news either.
        assert_eq!(desk.told().await, [""; 0]);
        assert_eq!(
            desk.shows(app(NOTES)).await,
            ["app.changed com.example.notes false"]
        );

        let login = desk.logins.begin(&desk.screen);
        assert_eq!(desk.shows(app(SHOP)).await, [""; 0]);
        desk.phone.stops_moving();
        assert_eq!(desk.told().await, [""; 0]);
        assert_eq!(desk.waits(Kind::ScreenChanged).await, "unknown");
        drop(login);
        assert_eq!(desk.told().await, [""; 0]);
        // An app that is protected from now on has no name any more.
        let protect = |state: &mut crate::serve::state::State| state.protect(SHOP.into());
        desk.store.update(protect).unwrap();
        assert_eq!(desk.told().await, [""; 0]);
        desk.shows(app(NOTES)).await;
        assert_eq!(desk.shows(app(SHOP)).await, ["app.changed hidden false"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_of_the_screen_is_told_without_what_it_shows() {
        let mut desk = Desk::ready(true).await;
        assert_eq!(desk.waits(Kind::ScreenChanged).await, "timed_out");
        desk.phone.stops_moving();
        assert_eq!(desk.told().await, ["screen.changed - false"]);
        // One that moves all the time does not fill the feed.
        for _ in 0..40 {
            desk.phone.stops_moving();
            sleep(Duration::from_millis(100)).await;
        }
        let told = desk.told().await.len();
        assert!((3..=5).contains(&told), "{told}");
        // Not of a protected app, nor of the lock screen.
        for front in [app(BANK), Front::Locked] {
            desk.shows(front).await;
            sleep(2 * PAUSE).await;
            desk.phone.stops_moving();
            assert_eq!(desk.told().await, [""; 0]);
            assert_eq!(desk.waits(Kind::ScreenChanged).await, "unknown");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_turn_is_told_once_something_read_the_screen() {
        use Orientation::{LandscapeLeft, LandscapeRight, Portrait};
        let mut desk = Desk::ready(true).await;
        // The first is no news.
        assert_eq!(desk.reads(Portrait).await, [""; 0]);
        assert_eq!(desk.reads(LandscapeLeft).await, ["portrait landscape_left"]);
        assert_eq!(desk.reads(LandscapeLeft).await, [""; 0]);
        assert_eq!(
            desk.reads(LandscapeRight).await,
            ["landscape_left landscape_right"]
        );
        // The next app says it too.
        desk.shows(Front::Home).await;
        assert_eq!(desk.reads(Portrait).await, ["landscape_right portrait"]);
        assert_eq!(desk.waits(Kind::OrientationChanged).await, "unknown");

        // What the owner did meanwhile is no news.
        desk.store.update(|state| state.take()).unwrap();
        assert_eq!(desk.reads(LandscapeLeft).await, [""; 0]);
        desk.store.update(|state| state.give()).unwrap();
        assert_eq!(desk.reads(LandscapeRight).await, [""; 0]);

        // A login tells nothing, and what was told before it still counts after it.
        let login = desk.logins.begin(&desk.screen);
        assert_eq!(desk.reads(Portrait).await, [""; 0]);
        drop(login);
        assert_eq!(desk.reads(Portrait).await, ["landscape_right portrait"]);
    }

    #[tokio::test(start_paused = true)]
    async fn how_the_screen_was_turned_in_a_hidden_app_is_told_to_nobody() {
        use Orientation::{LandscapeLeft, LandscapeRight, Portrait};
        let mut desk = Desk::ready(true).await;
        screens::close(desk.store.dir(), SHOP, None).unwrap();
        desk.reads(Portrait).await;
        for hidden in [SHOP, BANK] {
            desk.shows(app(hidden)).await;
            assert_eq!(desk.reads(LandscapeLeft).await, [""; 0], "{hidden}");
            desk.shows(app(NOTES)).await;
            assert_eq!(desk.reads(Portrait).await, [""; 0], "{hidden}");
        }
        desk.shows(app(SHOP)).await;
        assert_eq!(desk.reads(LandscapeLeft).await, [""; 0]);
        desk.shows(app(NOTES)).await;
        assert_eq!(
            desk.reads(LandscapeRight).await,
            ["portrait landscape_right"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn settled_video_reports_a_turn_without_reading_or_revealing_a_hidden_app() {
        use crate::control::{Control, Limits, tree::RawTree};
        use Orientation::{LandscapeLeft, LandscapeRight, Portrait};
        let mut desk = Desk::ready(true).await;
        let control = Control::start(
            Watched::new(desk.phone.clone(), desk.screen.watch.clone()),
            Limits::default(),
        );
        let _watching = control.watch().unwrap();
        desk.reads(Portrait).await;
        let turn = |phone: &Fake, way| {
            phone.shows(RawTree {
                orientation: Some(way),
                ..RawTree::default()
            });
            phone.stops_moving();
        };
        turn(&desk.phone, LandscapeLeft);
        sleep(2 * WHILE).await;
        let mut told = desk.told().await;
        told.sort();
        assert_eq!(
            told,
            ["orientation.changed - null", "screen.changed - false"]
        );
        desk.shows(app(BANK)).await;
        turn(&desk.phone, LandscapeRight);
        sleep(2 * WHILE).await;
        assert_eq!(desk.told().await, [""; 0]);
        desk.shows(app(NOTES)).await;
        assert_eq!(desk.reads(LandscapeLeft).await, [""; 0]);
    }

    #[tokio::test(start_paused = true)]
    async fn it_rests_while_nothing_happens() {
        let desk = Desk::ready(true).await;
        let next = timeout(10 * SOON, desk.feed.wait(Kind::AppChanged, 9 * SOON));
        assert_eq!(next.await.unwrap(), Waited::TimedOut);
        assert_eq!(desk.phone.actions(), [""; 0]);
    }
}
