//! `ohand state`: what is known about the screen, from what was read for something else.
//!
//! It is only a hint. Nothing here asks the iPhone, and no input relies on it.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::{
    sync::watch,
    time::{Instant, timeout},
};

use super::{
    answer::Why,
    rules::{Policy, Rules},
};
use crate::control::{
    Changes, Front, Fronts, Scene,
    keys::Layout,
    tree::{Keys, Orientation, Overlay, Surface},
};

/// It changes when a field changes its meaning.
const VERSION: u32 = 1;
const UNKNOWN: &str = "unknown";
/// In the place of an app that the owner protects, or that could be such a one.
pub(crate) const HIDDEN: &str = "hidden";
/// Two presses of the Home button that are nearer than this can open the app switcher.
const HOME_TWICE: Duration = Duration::from_secs(1);
/// A reading that began this soon after an input may still show the screen from before.
const DRAWS: Duration = Duration::from_secs(1);

/// What nobody knows is `unknown`. `null` means that there is none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenState {
    pub v: u32,
    /// When the oldest part of this was asked for. `unknown` when `app` is `hidden`.
    pub at: String,
    pub age_ms: Age,
    pub place: Place,
    /// The bundle ID, `hidden` or `unknown`. `None` where no app is in front.
    pub app: Option<String>,
    pub covered_by: Option<Cover>,
    pub keyboard: Option<Keyboard>,
    /// Which way the screen was turned.
    pub orientation: Turned,
    /// The screen was watched ever since, did not change, and nothing was sent.
    pub sure: bool,
    /// Why nothing is said.
    pub reason: Option<Why>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Age {
    Known(u64),
    Unknown(Unknown),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unknown {
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    App,
    Home,
    AppSwitcher,
    Locked,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cover {
    ControlCenter,
    NotificationCenter,
    Alert,
    Siri,
    /// Something of iOS, without enough evidence to say which.
    System,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keyboard {
    Korean,
    English,
    /// Such as one for numbers.
    Other,
    Unknown,
}

/// The same as [`Orientation`], for everyone who does not send inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Turned {
    Portrait,
    LandscapeLeft,
    LandscapeRight,
    UpsideDown,
    Unknown,
}

impl From<Option<Orientation>> for Turned {
    fn from(orientation: Option<Orientation>) -> Self {
        match orientation {
            Some(Orientation::Portrait) => Self::Portrait,
            Some(Orientation::LandscapeLeft) => Self::LandscapeLeft,
            Some(Orientation::LandscapeRight) => Self::LandscapeRight,
            Some(Orientation::UpsideDown) => Self::UpsideDown,
            None => Self::Unknown,
        }
    }
}

impl ScreenState {
    pub fn nothing(reason: Option<Why>) -> Self {
        Self {
            v: VERSION,
            at: UNKNOWN.into(),
            age_ms: Age::Unknown(Unknown::Unknown),
            place: Place::Unknown,
            app: Some(UNKNOWN.into()),
            covered_by: Some(Cover::Unknown),
            keyboard: Some(Keyboard::Unknown),
            orientation: Turned::Unknown,
            sure: false,
            reason,
        }
    }

    /// The bundle ID of the app that it names.
    pub fn names(&self) -> Option<&str> {
        let app = self.app.as_deref();
        app.filter(|app| ![HIDDEN, UNKNOWN].contains(app))
    }

    /// Whether it says anything about the screen.
    pub fn says_something(&self) -> bool {
        *self != Self::nothing(self.reason.clone())
    }

    /// Whether both say the same about the screen, however old each is.
    pub fn is_like(&self, other: &Self) -> bool {
        let says = |state: &Self| Self {
            at: String::new(),
            age_ms: Age::Unknown(Unknown::Unknown),
            sure: false,
            ..state.clone()
        };
        says(self) == says(other)
    }

    /// Whether `now` says something that was not known. What is unknown now stays as it
    /// was known last.
    pub(crate) fn learns(&mut self, now: &Self) -> bool {
        let before = self.clone();
        if now.place != Place::Unknown {
            (self.place, self.app) = (now.place, now.app.clone());
        }
        if now.covered_by != Some(Cover::Unknown) {
            self.covered_by = now.covered_by;
        }
        if now.keyboard != Some(Keyboard::Unknown) {
            self.keyboard = now.keyboard;
        }
        if now.orientation != Turned::Unknown {
            self.orientation = now.orientation;
        }
        *self != before
    }

    /// The same for an agent that may not see some apps because of a login. It says no more
    /// about them than about a protected one.
    pub(crate) fn without(self, is_closed: impl Fn(&str) -> bool) -> Self {
        let nothing = Self::nothing(self.reason.clone());
        match self.place {
            Place::Home | Place::Locked => self,
            Place::App if self.names().is_some_and(|app| !is_closed(app)) => self,
            Place::App => Self {
                place: Place::App,
                app: Some(HIDDEN.into()),
                ..nothing
            },
            Place::AppSwitcher | Place::Unknown => nothing,
        }
    }

    /// For a person who watches.
    pub fn line(&self) -> String {
        match &self.reason {
            Some(why) => format!("Not shown: {}", why.message),
            None => {
                let text = self.text();
                let lines = text.lines().filter(|line| !line.contains(" old"));
                lines.collect::<Vec<_>>().join(", ")
            }
        }
    }

    /// For a person.
    pub fn text(&self) -> String {
        if self.place == Place::Unknown && self.age_ms == Age::Unknown(Unknown::Unknown) {
            return "Nothing is known about the screen. Read it with `ohand screen`.".into();
        }
        let place = match (self.place, self.app.as_deref()) {
            (Place::App, Some(HIDDEN)) => "an app that is not shown here",
            (Place::App, app) => app.unwrap_or(UNKNOWN),
            (Place::Home, _) => "Home Screen",
            (Place::AppSwitcher, _) => "app switcher",
            (Place::Locked, _) => "locked",
            (Place::Unknown, _) => UNKNOWN,
        };
        let cover = match self.covered_by {
            None => "no",
            Some(Cover::ControlCenter) => "yes, by Control Center",
            Some(Cover::NotificationCenter) => "yes, by Notification Center",
            Some(Cover::Alert) => "yes, by an alert",
            Some(Cover::Siri) => "yes, by Siri",
            Some(Cover::System) => "yes, by something of iOS",
            Some(Cover::Unknown) => UNKNOWN,
        };
        let keyboard = match self.keyboard {
            None => "none",
            Some(Keyboard::Korean) => "Korean",
            Some(Keyboard::English) => "English",
            Some(Keyboard::Other) => "another one",
            Some(Keyboard::Unknown) => UNKNOWN,
        };
        let turned = match self.orientation {
            Turned::Portrait => "portrait",
            Turned::LandscapeLeft => "landscape, left",
            Turned::LandscapeRight => "landscape, right",
            Turned::UpsideDown => "upside down",
            Turned::Unknown => UNKNOWN,
        };
        let since = match self.sure {
            true => "Nothing has changed since.",
            false => "It may have changed since.",
        };
        let age = match self.age_ms {
            Age::Known(age) => format!("{} s old. {since}", age / 1000),
            Age::Unknown(_) => "How old this is is not shown either.".into(),
        };
        format!(
            "In front: {place}\nCovered: {cover}\nKeyboard: {keyboard}\nOrientation: {turned}\n{age}"
        )
    }
}

/// When the iPhone was asked. Whatever it answers was so at that time or later.
#[derive(Debug, Clone, Copy)]
pub(crate) struct When {
    at: Instant,
    clock: SystemTime,
    /// See [`Policy::stamp`]. `None` also when nobody could read the rules.
    rules: Option<u64>,
    /// No app is protected, so every reading may be kept. Otherwise only one that was
    /// good enough for an answer.
    pub(crate) is_open: bool,
}

impl When {
    /// Some clocks stand still while the computer sleeps.
    fn age(self) -> Duration {
        let by_clock = self.clock.elapsed().unwrap_or_default();
        self.at.elapsed().max(by_clock)
    }
}

/// Keeps what passes by on the connection.
#[derive(Clone, Default)]
pub(crate) struct Shown {
    inner: Arc<Mutex<Inner>>,
    news: Arc<watch::Sender<()>>,
    /// Without any, it keeps nothing.
    rules: Option<Rules>,
}

#[derive(Default)]
struct Inner {
    front: Option<(Front, When)>,
    /// Since the last answer that named something else in front.
    read: Option<(Surface, When)>,
    /// Also observed without a text reading, for pictures and video.
    turned: Option<(Orientation, When)>,
    /// When the last input went out.
    sent: Option<Instant>,
    /// When the keyboard on the screen last hid or came back because of ours.
    keyboard_changed: Option<Instant>,
    /// Tells when the screen changes, and since when.
    watching: Option<(Changes, Instant)>,
    /// Where the iPhone tells on its own what is in front.
    fronts: Option<Fronts>,
    // Only for arrivals. This cannot authorize input or screen access.
    waiting: Option<Fronts>,
    source: u64,
    /// When a change could last go unnoticed, because something small always moved.
    flickered: Option<Instant>,
    home_went_down: Option<Instant>,
    switcher: Option<Switcher>,
}

/// It may be on the screen.
#[derive(Default)]
struct Switcher {
    /// The app that counts as in front meanwhile.
    under: Option<String>,
    /// `None` when an earlier process opened it.
    opened: Option<Instant>,
}

/// What somebody needs who tells others about changes.
pub(crate) struct Signs {
    /// `None` while the iPhone does not tell on its own.
    pub fronts: Option<Fronts>,
    /// For app notices alone, never for showing a screen or guiding input.
    pub waiting: Option<Fronts>,
    /// Local identity of the current service. Zero before the first service.
    pub source: u64,
    /// The last answer about what is in front, and when it was asked for.
    pub answer: Option<(Front, Instant)>,
    /// When the last input went out.
    pub sent: Option<Instant>,
    /// What the screen does. `None` while nobody watches it.
    pub scene: Option<Scene>,
    /// When a change of the screen could last go unnoticed.
    pub flickered: Option<Instant>,
}

impl Shown {
    pub(crate) fn under(rules: Option<Rules>) -> Self {
        Self {
            rules,
            ..Self::default()
        }
    }

    fn policy(&self) -> Option<Policy> {
        self.rules.as_ref()?.read().ok()
    }

    /// Right before the iPhone is asked for something.
    pub(crate) fn asks(&self) -> When {
        let policy = self.policy();
        When {
            rules: policy.as_ref().and_then(Policy::stamp),
            is_open: policy.is_some_and(|policy| policy.protected().is_empty()),
            at: Instant::now(),
            clock: SystemTime::now(),
        }
    }

    /// Whether the same rules held all the time since. If not, nothing is kept.
    fn may_keep(&self, asked: When) -> bool {
        let now = self.policy().and_then(|policy| policy.stamp());
        let may_keep = asked.rules.is_some() && asked.rules == now;
        if !may_keep {
            let mut inner = self.changing();
            (inner.front, inner.read, inner.turned) = (None, None, None);
        }
        may_keep
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whoever waits for news looks again, once this is done.
    fn changing(&self) -> MutexGuard<'_, Inner> {
        let inner = self.inner();
        self.news.send_replace(());
        inner
    }

    /// Whoever waits for news looks again.
    pub(crate) fn has_news(&self) {
        self.news.send_replace(());
    }

    /// Tells when something was noted, which may say the same as before.
    pub(crate) fn news(&self) -> watch::Receiver<()> {
        self.news.subscribe()
    }

    /// Comes back when the screen moved after `since` and is still again, or goes on moving
    /// for a while. Never while nothing tells when it moves.
    pub(crate) async fn moved(&self, since: Instant) {
        let mut news = self.news();
        loop {
            let changes = self.inner().watching.as_ref().map(|(c, _)| c.clone());
            let moved = async {
                let has_moved = |scene: &Scene| scene.last_moved().is_some_and(|at| at > since);
                if let Some(mut changes) = changes
                    && changes.wait_for(has_moved).await.is_ok()
                {
                    let _ = timeout(DRAWS, changes.wait_for(|scene| scene.is_still)).await;
                } else {
                    std::future::pending().await
                }
            };
            tokio::select! {
                () = moved => return,
                // It may be watched only now, or again.
                _ = news.changed() => {}
            }
        }
    }

    pub(crate) fn is_in_front(&self, front: &Front, asked: When) {
        if !self.may_keep(asked) {
            return;
        }
        let mut inner = self.changing();
        let before = inner.front.as_ref();
        if before.is_some_and(|(_, at)| at.at > asked.at) {
            return;
        }
        if before.is_none_or(|(before, _)| before != front) {
            inner.read = None;
            inner.turned = None;
        }
        if let (Some(switcher), Front::App(id)) = (&mut inner.switcher, front)
            && switcher.opened.is_none_or(|opened| opened < asked.at)
        {
            // The one from before goes on being named while it is open.
            let under = switcher.under.get_or_insert_with(|| id.clone());
            if under != id {
                inner.switcher = None;
            }
        }
        inner.front = Some((front.clone(), asked));
    }

    pub(crate) fn was_read(&self, surface: Surface, turned: Option<Orientation>, asked: When) {
        if !self.may_keep(asked) {
            return;
        }
        let mut inner = self.changing();
        let has_drawn = inner.sent.is_none_or(|sent| sent + DRAWS <= asked.at);
        if surface.overlay.is_none() && has_drawn {
            inner.switcher = None;
        }
        if inner.read.is_none_or(|(_, at)| at.at <= asked.at) {
            inner.read = Some((surface, asked));
            if inner.turned.is_none_or(|(_, at)| at.at <= asked.at) {
                inner.turned = turned.map(|way| (way, asked));
            }
        }
    }

    /// A refused list discloses just its reason. Never keep any part of the
    /// reading itself, even the keyboard or orientation.
    pub(crate) fn saw_app_switcher(&self, asked: When) {
        let cards = Surface {
            overlay: Some(Overlay::AppSwitcher),
            keyboard: None,
        };
        self.was_read(cards, None, asked);
    }

    /// A direction alone says nothing about the keyboard or system overlays.
    /// As for a reading, wait for a matching foreground answer before use.
    pub(crate) fn was_turned(&self, way: Orientation, asked: When) {
        if !self.may_keep(asked) {
            return;
        }
        let mut inner = self.changing();
        // A reply to an earlier query cannot belong to a newly observed app.
        if inner
            .front
            .as_ref()
            .is_some_and(|(_, at)| at.at <= asked.at)
            && inner.turned.is_none_or(|(_, at)| at.at <= asked.at)
        {
            if inner.turned.is_some_and(|(old, _)| old != way) {
                inner.read = None;
            }
            inner.turned = Some((way, asked));
        }
    }

    /// Right before and after an input, because it may arrive at any time in between.
    pub(crate) fn sending(&self) {
        self.changing().sent = Some(Instant::now());
    }

    pub(crate) fn home_goes_down(&self) {
        let mut inner = self.changing();
        let now = Instant::now();
        let last = inner.home_went_down.replace(now);
        if last.is_some_and(|last| now < last + HOME_TWICE) {
            inner.switcher = Some(Switcher {
                under: match &inner.front {
                    Some((Front::App(id), _)) => Some(id.clone()),
                    _ => None,
                },
                opened: Some(now),
            });
        }
    }

    /// Left open by an earlier process.
    pub(crate) fn switcher_may_be_open(&self) {
        self.changing().switcher = Some(Switcher::default());
    }

    pub(crate) fn switcher_is_gone(&self) {
        self.changing().switcher = None;
    }

    pub(crate) fn keyboard_changes(&self) {
        self.changing().keyboard_changed = Some(Instant::now());
    }

    pub(crate) fn is_watched(&self, changes: Option<Changes>) {
        let mut inner = self.changing();
        let ended = |(changes, _): &(Changes, _)| changes.has_changed().is_err();
        if inner.watching.as_ref().is_none_or(ended) {
            inner.watching = changes.map(|changes| (changes, Instant::now()));
        }
    }

    /// The iPhone tells there from now on, or not any more.
    pub(crate) fn hears(&self, fronts: Option<Fronts>) {
        let mut inner = self.changing();
        if let Some(rx) = &fronts {
            if inner
                .fronts
                .as_ref()
                .is_none_or(|old| !old.same_channel(rx))
            {
                inner.source += 1;
            }
            inner.waiting = None;
        }
        inner.fronts = fronts;
    }

    // A late registration on a closed service cannot displace its successor.
    // Zero never identifies a live service.
    pub(crate) fn wait_on(&self, fronts: Fronts) -> u64 {
        let mut inner = self.changing();
        if fronts.has_changed().is_err()
            || inner
                .fronts
                .as_ref()
                .is_some_and(|f| f.has_changed().is_ok())
        {
            return 0;
        }
        if inner
            .waiting
            .as_ref()
            .is_none_or(|old| !old.same_channel(&fronts))
        {
            inner.source += 1;
            inner.waiting = Some(fronts);
        }
        inner.source
    }

    pub(crate) fn signs(&self) -> Signs {
        let inner = self.inner();
        let watching = inner.watching.as_ref().map(|(changes, _)| changes);
        let is_on = |changes: &&Changes| changes.has_changed().is_ok();
        Signs {
            fronts: inner.fronts.clone().filter(|f| f.has_changed().is_ok()),
            waiting: inner.waiting.clone().filter(|f| f.has_changed().is_ok()),
            source: inner.source,
            answer: inner.front.as_ref().map(|(f, asked)| (f.clone(), asked.at)),
            sent: inner.sent,
            scene: watching.filter(is_on).map(|changes| *changes.borrow()),
            flickered: inner.flickered,
        }
    }

    pub(crate) fn flickers(&self) {
        self.changing().flickered = Some(Instant::now());
    }

    pub(crate) fn is_unwatched(&self) {
        self.changing().watching = None;
    }

    /// When the iPhone was asked for what counts as in front now.
    pub(crate) fn front_since(&self) -> Option<Instant> {
        self.inner().front.as_ref().map(|(_, asked)| asked.at)
    }

    /// `may_be_open`: what the inputs believe about the app switcher, which counts for
    /// protected apps. `has_left`: it had left the screen at [`Shown::front_since`].
    pub(crate) fn state(&self, policy: &Policy, may_be_open: bool, has_left: bool) -> ScreenState {
        self.inner().state(policy, may_be_open, has_left)
    }
}

impl Inner {
    fn state(&self, policy: &Policy, may_be_open: bool, has_left: bool) -> ScreenState {
        let mut state = ScreenState::nothing(None);
        let is_after = |change: Option<Instant>, at: When| change.is_none_or(|c| c <= at.at);
        // What was seen under other rules may be the owner's own business.
        let holds = |at: When| at.rules.is_some() && at.rules == policy.stamp();
        let known = self.front.as_ref().filter(|(_, at)| holds(*at));
        let read = self
            .read
            .filter(|(_, at)| holds(*at) && is_after(self.sent, *at));
        // The same was in front before and after it. Otherwise it may be of another app.
        let read = read.filter(|(_, at)| known.is_some_and(|(_, asked)| at.at <= asked.at));
        let mut oldest: Option<When> = None;
        let mut uses = |at: When| {
            if oldest.is_none_or(|oldest| at.at < oldest.at) {
                oldest = Some(at);
            }
        };
        if let Some((front, asked)) = known {
            let overlay = read.and_then(|(surface, _)| surface.overlay);
            let switcher = self.switcher.as_ref().filter(|_| !has_left);
            let is_opened = switcher.is_some_and(|s| {
                let opened = s.opened;
                opened.is_some_and(|opened| read.is_some_and(|(_, at)| at.at > opened))
            });
            state.place = match front {
                Front::Locked => Place::Locked,
                Front::Hidden | Front::Unclear(_) => Place::Unknown,
                Front::App(_) | Front::Home if overlay == Some(Overlay::AppSwitcher) => {
                    Place::AppSwitcher
                }
                Front::App(_) if overlay == Some(Overlay::System) && is_opened => {
                    Place::AppSwitcher
                }
                Front::App(_) | Front::Home if switcher.is_some() => Place::Unknown,
                Front::App(_) => Place::App,
                Front::Home => Place::Home,
            };
            if state.place != Place::Unknown {
                uses(*asked);
                state.app = None;
            }
            if let (Place::App, Front::App(id)) = (state.place, front) {
                state.app = Some(id.clone());
            }
            if let Some((surface, at)) = read
                && matches!(front, Front::App(_) | Front::Home)
            {
                state.covered_by = match surface.overlay {
                    Some(Overlay::ControlCenter) => Some(Cover::ControlCenter),
                    Some(Overlay::NotificationCenter) => Some(Cover::NotificationCenter),
                    Some(Overlay::Alert) => Some(Cover::Alert),
                    Some(Overlay::Siri) => Some(Cover::Siri),
                    Some(Overlay::System) if state.place == Place::App => Some(Cover::System),
                    None if state.place == Place::App => None,
                    _ => Some(Cover::Unknown),
                };
                if state.covered_by != Some(Cover::Unknown) || state.place == Place::AppSwitcher {
                    uses(at);
                }
            }
            // Some permission prompts have their own foreground process.
            // It identifies the question without identifying the app below.
            if front.asks().is_some()
                && is_after(self.sent, *asked)
                && policy.protected().is_empty()
            {
                state.covered_by = match overlay {
                    None | Some(Overlay::System | Overlay::Alert) => Some(Cover::Alert),
                    _ => Some(Cover::System),
                };
                uses(*asked);
            }
        }
        let is_hidden = match known {
            Some((Front::App(id), _)) if policy.protects(id) => true,
            // Any app can be on the screen then.
            Some((Front::Hidden | Front::Unclear(_), _)) => !policy.protected().is_empty(),
            Some((Front::Locked, _)) | None => true,
            _ => may_be_open && !policy.protected().is_empty(),
        };
        if is_hidden {
            state.covered_by = Some(Cover::Unknown);
            if state.place == Place::App {
                state.app = Some(HIDDEN.into());
                // When the owner used it is not said either.
                return state;
            }
        } else {
            if let Some((way, at)) = self.turned
                && holds(at)
                && is_after(self.sent, at)
                && known.is_some_and(|(_, asked)| at.at <= asked.at)
            {
                uses(at);
                state.orientation = Some(way).into();
            }
            if let Some((surface, at)) = read
                && is_after(self.keyboard_changed, at)
                && let Some(keyboard) = surface.keyboard
            {
                uses(at);
                state.keyboard = match keyboard {
                    Keys::None => None,
                    Keys::Known(Layout::Korean) => Some(Keyboard::Korean),
                    Keys::Known(Layout::English) => Some(Keyboard::English),
                    Keys::Other => Some(Keyboard::Other),
                };
            }
        }
        if let Some(oldest) = oldest {
            state.at = OffsetDateTime::from(oldest.clock)
                .format(&Rfc3339)
                .unwrap_or_else(|_| UNKNOWN.into());
            let age = oldest.age().as_millis();
            state.age_ms = Age::Known(u64::try_from(age).unwrap_or(u64::MAX));
            state.sure = is_after(self.sent, oldest) && self.is_unchanged_since(oldest.at);
        }
        state
    }

    fn is_unchanged_since(&self, at: Instant) -> bool {
        self.watching.as_ref().is_some_and(|(changes, since)| {
            let scene = *changes.borrow();
            let is_on = changes.has_changed().is_ok();
            let is_before = |change: Option<Instant>| change.is_none_or(|c| c < at);
            is_on
                && *since <= at
                && scene.is_still
                && is_before(scene.last_moved())
                && is_before(self.flickered)
        })
    }
}

#[cfg(test)]
mod tests {
    use tokio::time::sleep;

    use super::*;
    use crate::{control::Scene, serve::state::State};

    const NOTES: &str = "com.example.notes";
    const BANK: &str = "com.example.bank";
    const APP: Surface = Surface {
        overlay: None,
        keyboard: Some(Keys::None),
    };
    const SYSTEM: Surface = Surface {
        overlay: Some(Overlay::System),
        ..APP
    };

    fn app(id: &str) -> Front {
        Front::App(id.into())
    }

    /// With a folder for the owner's rules, removed at the end.
    struct Owned(Shown);

    impl Owned {
        fn new(protected: &[&str]) -> Self {
            let dir = std::env::temp_dir().join(format!("oh-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&dir).unwrap();
            let shown = Self(Shown::under(Some(Rules::in_folder(dir))));
            shown.protects(protected);
            shown
        }

        fn rules(&self) -> &Rules {
            self.0.rules.as_ref().unwrap()
        }

        fn change<T>(&self, change: impl FnOnce(&mut State) -> T) {
            let file = self.rules().folder().join("state.json");
            let old = std::fs::read(&file).ok();
            let mut state =
                old.map_or_else(State::default, |old| serde_json::from_slice(&old).unwrap());
            change(&mut state);
            std::fs::write(file, serde_json::to_vec(&state).unwrap()).unwrap();
        }

        fn protects(&self, apps: &[&str]) {
            let apps = apps.iter().map(|id| (*id).to_owned()).collect();
            self.change(|state| state.protected = apps);
        }

        fn says(&self, may_be_open: bool, has_left: bool) -> ScreenState {
            let policy = self.rules().read().unwrap();
            self.0.state(&policy, may_be_open, has_left)
        }
    }

    impl std::ops::Deref for Owned {
        type Target = Shown;
        fn deref(&self) -> &Shown {
            &self.0
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.rules().folder());
        }
    }

    fn now(shown: &Owned) -> ScreenState {
        shown.says(false, false)
    }

    /// Something else is in front before, during and after the reading.
    fn look(shown: &Shown, front: &Front, surface: Surface) {
        shown.is_in_front(front, shown.asks());
        shown.was_read(surface, Some(Orientation::Portrait), shown.asks());
        shown.is_in_front(front, shown.asks());
    }

    async fn recents(shown: &Shown) {
        for _ in 0..2 {
            shown.sending();
            shown.home_goes_down();
            shown.sending();
            sleep(Duration::from_millis(200)).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn says_only_what_was_read() {
        let shown = Owned::new(&[]);
        assert_eq!(now(&shown), ScreenState::nothing(None));

        // The app in front does not say what is on top of it.
        shown.is_in_front(&app(NOTES), shown.asks());
        let state = now(&shown);
        assert_eq!(
            (state.place, state.app.as_deref()),
            (Place::App, Some(NOTES))
        );
        assert_eq!(state.covered_by, Some(Cover::Unknown));
        assert_eq!(state.keyboard, Some(Keyboard::Unknown));

        look(&shown, &app(NOTES), APP);
        let state = now(&shown);
        assert_eq!((state.covered_by, state.keyboard), (None, None));
        for (keys, keyboard) in [
            (Some(Keys::Known(Layout::Korean)), Keyboard::Korean),
            (Some(Keys::Known(Layout::English)), Keyboard::English),
            (Some(Keys::Other), Keyboard::Other),
            (None, Keyboard::Unknown),
        ] {
            let surface = Surface {
                keyboard: keys,
                ..APP
            };
            look(&shown, &app(NOTES), surface);
            assert_eq!(now(&shown).keyboard, Some(keyboard));
        }
        look(&shown, &app(NOTES), SYSTEM);
        let state = now(&shown);
        assert_eq!(state.place, Place::App);
        assert_eq!(state.covered_by, Some(Cover::System));

        // The reading looks the same with and without something on top.
        look(&shown, &Front::Home, SYSTEM);
        let state = now(&shown);
        assert_eq!((state.place, &state.app), (Place::Home, &None));
        assert_eq!(state.covered_by, Some(Cover::Unknown));

        for (front, place) in [
            (Front::Locked, Place::Locked),
            (Front::Hidden, Place::Unknown),
            (Front::Unclear("two".into()), Place::Unknown),
        ] {
            shown.is_in_front(&front, shown.asks());
            let state = now(&shown);
            assert_eq!(state.place, place);
            assert_eq!(state.app.is_some(), place == Place::Unknown);
            assert_eq!(state.covered_by, Some(Cover::Unknown));
            assert_eq!(state.keyboard, Some(Keyboard::Unknown));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_input_and_another_app_end_what_was_read_before() {
        let shown = Owned::new(&[]);
        look(&shown, &app(NOTES), APP);
        let before = shown.asks();
        sleep(Duration::from_secs(1)).await;
        shown.sending();
        let state = now(&shown);
        assert_eq!((state.place, state.sure), (Place::App, false));
        assert_eq!(state.covered_by, Some(Cover::Unknown));
        assert_eq!(state.keyboard, Some(Keyboard::Unknown));
        // What was asked for before it says nothing new.
        shown.was_read(SYSTEM, None, before);
        assert_eq!(now(&shown).covered_by, Some(Cover::Unknown));

        look(&shown, &app(NOTES), APP);
        shown.is_in_front(&app("com.example.other"), shown.asks());
        let state = now(&shown);
        assert_eq!(state.app.as_deref(), Some("com.example.other"));
        assert_eq!(state.keyboard, Some(Keyboard::Unknown));

        // An answer that comes late.
        shown.is_in_front(&app(NOTES), before);
        assert_eq!(now(&shown).app.as_deref(), Some("com.example.other"));

        // Another app may have come before the reading, until the next answer says no.
        sleep(Duration::from_millis(1)).await;
        for is_answered in [false, true] {
            let surface = Surface {
                keyboard: Some(Keys::Other),
                ..APP
            };
            shown.was_read(surface, None, shown.asks());
            sleep(Duration::from_millis(1)).await;
            if is_answered {
                shown.is_in_front(&app("com.example.other"), shown.asks());
            }
            let wanted = [Keyboard::Unknown, Keyboard::Other][usize::from(is_answered)];
            assert_eq!(now(&shown).keyboard, Some(wanted));
        }

        // Ours hides the keyboard on the screen.
        look(&shown, &app(NOTES), APP);
        sleep(Duration::from_millis(1)).await;
        shown.keyboard_changes();
        let state = now(&shown);
        assert_eq!(state.keyboard, Some(Keyboard::Unknown));
        assert_eq!(state.covered_by, None);
    }

    #[tokio::test(start_paused = true)]
    async fn says_which_way_the_last_reading_found_the_screen_turned() {
        let shown = Owned::new(&[BANK]);
        let turned = |front: &Front, turned| {
            shown.is_in_front(front, shown.asks());
            shown.was_read(APP, turned, shown.asks());
            shown.is_in_front(front, shown.asks());
            now(&shown).orientation
        };
        for (told, is) in [
            (Some(Orientation::Portrait), Turned::Portrait),
            (Some(Orientation::LandscapeLeft), Turned::LandscapeLeft),
            (Some(Orientation::LandscapeRight), Turned::LandscapeRight),
            (Some(Orientation::UpsideDown), Turned::UpsideDown),
            (None, Turned::Unknown),
        ] {
            assert_eq!(turned(&app(NOTES), told), is);
        }
        let sideways = Some(Orientation::LandscapeLeft);
        assert_eq!(turned(&Front::Home, sideways), Turned::LandscapeLeft);
        for front in [app(BANK), Front::Locked, Front::Hidden] {
            assert_eq!(turned(&front, sideways), Turned::Unknown, "{front:?}");
        }
        // Nothing of the reading holds in the next app, or after an input.
        turned(&app(NOTES), sideways);
        let is_closed = |app: &str| app == NOTES;
        assert_eq!(now(&shown).without(is_closed).orientation, Turned::Unknown);
        shown.is_in_front(&Front::Home, shown.asks());
        assert_eq!(now(&shown).orientation, Turned::Unknown);
        turned(&app(NOTES), sideways);
        sleep(Duration::from_millis(1)).await;
        shown.sending();
        assert_eq!(now(&shown).orientation, Turned::Unknown);
    }

    #[tokio::test(start_paused = true)]
    async fn a_direction_answer_from_a_hidden_app_cannot_follow_it_to_the_next_app() {
        let shown = Owned::new(&[BANK]);
        shown.is_in_front(&app(BANK), shown.asks());
        let asked = shown.asks();
        sleep(Duration::from_millis(1)).await;
        shown.is_in_front(&app(NOTES), shown.asks());
        shown.was_turned(Orientation::LandscapeRight, asked);
        shown.is_in_front(&app(NOTES), shown.asks());
        assert_eq!(now(&shown).orientation, Turned::Unknown);
    }

    #[tokio::test(start_paused = true)]
    async fn its_age_is_that_of_the_oldest_part() {
        let shown = Owned::new(&[]);
        look(&shown, &app(NOTES), APP);
        sleep(Duration::from_secs(3)).await;
        shown.is_in_front(&app(NOTES), shown.asks());
        assert_eq!(now(&shown).age_ms, Age::Known(3000));
        // Nothing of the reading is left.
        sleep(Duration::from_secs(1)).await;
        shown.sending();
        assert_eq!(now(&shown).age_ms, Age::Known(1000));
    }

    #[tokio::test(start_paused = true)]
    async fn it_is_sure_only_while_the_screen_is_watched_and_still() {
        let still = Scene {
            is_still: true,
            changed: None,
            ..Scene::default()
        };
        let shown = Owned::new(&[]);
        let (screen, changes) = watch::channel(still);
        shown.is_in_front(&app(NOTES), shown.asks());
        assert!(!now(&shown).sure);
        // Nobody watched right after the answer.
        sleep(Duration::from_millis(1)).await;
        shown.is_watched(Some(changes.clone()));
        assert!(!now(&shown).sure);

        shown.is_in_front(&app(NOTES), shown.asks());
        assert!(now(&shown).sure);
        sleep(Duration::from_secs(1)).await;
        shown.is_watched(Some(changes.clone()));
        assert!(now(&shown).sure, "it was watched all the time");

        screen.send_replace(Scene {
            is_still: true,
            changed: Some(Instant::now()),
            ..Scene::default()
        });
        assert!(!now(&shown).sure);
        sleep(Duration::from_millis(1)).await;
        shown.is_in_front(&app(NOTES), shown.asks());
        assert!(now(&shown).sure);
        screen.send_modify(|scene| scene.is_still = false);
        assert!(!now(&shown).sure);
        screen.send_modify(|scene| scene.is_still = true);
        assert!(now(&shown).sure);

        shown.flickers();
        assert!(!now(&shown).sure);
        sleep(Duration::from_millis(1)).await;
        shown.is_in_front(&app(NOTES), shown.asks());
        assert!(now(&shown).sure);

        sleep(Duration::from_millis(1)).await;
        shown.sending();
        assert!(!now(&shown).sure);
        shown.is_in_front(&app(NOTES), shown.asks());
        assert!(now(&shown).sure);
        drop(screen);
        assert!(!now(&shown).sure);
        shown.is_unwatched();
        assert!(!now(&shown).sure);
    }

    #[tokio::test(start_paused = true)]
    async fn a_prompt_process_can_identify_an_alert_without_naming_the_app() {
        let shown = Owned::new(&[]);
        let prompt = Front::asked(crate::control::Asks::Location);
        shown.is_in_front(&prompt, shown.asks());
        let state = now(&shown);
        assert_eq!(state.place, Place::Unknown);
        assert_eq!(state.covered_by, Some(Cover::Alert));
        assert!(state.text().contains("an alert"));
        sleep(Duration::from_secs(1)).await;
        shown.sending();
        assert_eq!(now(&shown).covered_by, Some(Cover::Unknown));
        shown.protects(&[BANK]);
        shown.is_in_front(&prompt, shown.asks());
        assert_eq!(now(&shown), ScreenState::nothing(None));
    }

    #[tokio::test(start_paused = true)]
    async fn cards_identify_the_switcher_over_an_app_or_home_without_a_button_press() {
        let shown = Owned::new(&[]);
        for front in [app(NOTES), Front::Home] {
            look(
                &shown,
                &front,
                Surface {
                    overlay: Some(Overlay::AppSwitcher),
                    ..SYSTEM
                },
            );
            let state = now(&shown);
            assert_eq!((state.place, state.app), (Place::AppSwitcher, None));
            assert_eq!(state.covered_by, Some(Cover::Unknown));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_blank_root_alone_only_identifies_a_switcher_we_opened() {
        let shown = Owned::new(&[]);
        look(&shown, &app(NOTES), SYSTEM);
        assert_eq!(now(&shown).place, Place::App);

        sleep(Duration::from_secs(1)).await;
        recents(&shown).await;
        shown.is_in_front(&app(NOTES), shown.asks());
        let state = now(&shown);
        assert_eq!(state.place, Place::Unknown);
        assert_eq!(state.app.as_deref(), Some(UNKNOWN));
        look(&shown, &app(NOTES), SYSTEM);
        let state = now(&shown);
        assert_eq!((state.place, &state.app), (Place::AppSwitcher, &None));
        assert_eq!(state.covered_by, Some(Cover::Unknown));

        // A reading right after the input may still show the app.
        recents(&shown).await;
        look(&shown, &app(NOTES), APP);
        assert_eq!(now(&shown).place, Place::Unknown);
        sleep(DRAWS).await;
        look(&shown, &app(NOTES), APP);
        assert_eq!(now(&shown).place, Place::App);

        // Whatever makes it leave.
        recents(&shown).await;
        look(&shown, &app(NOTES), SYSTEM);
        assert_eq!(shown.says(true, true).place, Place::App);
        shown.is_in_front(&app("com.example.other"), shown.asks());
        assert_eq!(now(&shown).place, Place::App);
        recents(&shown).await;
        shown.switcher_is_gone();
        assert_eq!(now(&shown).place, Place::App);

        // One press does not open it, and neither do two that are far apart.
        for _ in 0..2 {
            sleep(HOME_TWICE).await;
            shown.sending();
            shown.home_goes_down();
        }
        shown.is_in_front(&Front::Home, shown.asks());
        assert_eq!(now(&shown).place, Place::Home);
    }

    /// The first app that is named may be the one below it.
    #[tokio::test(start_paused = true)]
    async fn an_app_switcher_from_an_earlier_process_leaves_the_place_unknown() {
        let shown = Owned::new(&[]);
        shown.switcher_may_be_open();
        for front in [app(NOTES), Front::Home, app(NOTES)] {
            look(&shown, &front, SYSTEM);
            assert_eq!(now(&shown).place, Place::Unknown);
        }
        shown.is_in_front(&app("com.example.other"), shown.asks());
        assert_eq!(now(&shown).place, Place::App);
    }

    #[tokio::test(start_paused = true)]
    async fn a_protected_app_is_hidden() {
        let shown = Owned::new(&["com.example.Bank"]);
        let has_nothing_else = |state: &ScreenState| {
            assert_eq!(state.covered_by, Some(Cover::Unknown));
            assert_eq!(state.keyboard, Some(Keyboard::Unknown));
            assert_eq!(state.orientation, Turned::Unknown);
        };
        look(&shown, &app(BANK), SYSTEM);
        let state = shown.says(false, false);
        assert_eq!(
            (state.place, state.app.as_deref()),
            (Place::App, Some(HIDDEN))
        );
        has_nothing_else(&state);
        assert_eq!((state.at.as_str(), state.sure), (UNKNOWN, false));
        assert_eq!(state.age_ms, Age::Unknown(Unknown::Unknown));
        assert!(state.text().contains("not shown here"));
        assert!(!serde_json::to_string(&state).unwrap().contains("bank"));
        assert!(!state.text().contains("bank"));

        // It could be on the screen while another one counts as in front.
        look(&shown, &app(NOTES), APP);
        assert_eq!(shown.says(false, false).app.as_deref(), Some(NOTES));
        let state = shown.says(true, false);
        assert_eq!(state.app.as_deref(), Some(HIDDEN));
        has_nothing_else(&state);
        look(&shown, &Front::Hidden, APP);
        has_nothing_else(&shown.says(false, false));
    }

    #[tokio::test(start_paused = true)]
    async fn only_what_was_seen_under_the_rules_of_now_is_said() {
        let nothing = ScreenState::nothing(None);
        let changes: [fn(&Owned); 4] = [
            |shown| shown.change(State::take),
            |shown| {
                shown.change(State::take);
                shown.change(State::give);
            },
            |shown| shown.protects(&[]),
            |shown| shown.protects(&[BANK, NOTES]),
        ];
        for change in changes {
            // Before it, and begun before it.
            for is_late in [false, true] {
                let shown = Owned::new(&[BANK]);
                look(&shown, &app(NOTES), APP);
                assert_eq!(now(&shown).app.as_deref(), Some(NOTES));
                let asked = shown.asks();
                change(&shown);
                if is_late {
                    shown.was_read(APP, None, asked);
                    shown.is_in_front(&app(NOTES), asked);
                }
                assert_eq!(now(&shown), nothing);
            }
        }

        // Begun meanwhile.
        let shown = Owned::new(&[]);
        shown.change(State::take);
        look(&shown, &app(NOTES), APP);
        let asked = shown.asks();
        shown.change(State::give);
        shown.is_in_front(&app(NOTES), asked);
        assert_eq!(now(&shown), nothing);
        look(&shown, &app(NOTES), APP);
        assert_eq!(now(&shown).app.as_deref(), Some(NOTES));

        // An answer that came under other rules, and those from before again.
        let asked = shown.asks();
        shown.protects(&[NOTES]);
        shown.is_in_front(&app(NOTES), asked);
        shown.protects(&[]);
        assert_eq!(now(&shown), nothing);
    }

    #[test]
    fn what_nobody_knows_is_not_null() {
        let state = serde_json::to_value(ScreenState::nothing(None)).unwrap();
        let wanted = serde_json::json!({"v": 1, "at": "unknown", "age_ms": "unknown",
            "place": "unknown", "app": "unknown", "covered_by": "unknown",
            "keyboard": "unknown", "orientation": "unknown", "sure": false, "reason": null});
        assert_eq!(state, wanted);
        let back: ScreenState = serde_json::from_value(state).unwrap();
        assert_eq!(back, ScreenState::nothing(None));
    }

    #[test]
    fn only_something_new_is_news() {
        let state = |place, app: Option<&str>, keyboard| ScreenState {
            place,
            app: app.map(Into::into),
            keyboard,
            ..ScreenState::nothing(None)
        };
        let typing = state(Place::App, Some(NOTES), Some(Keyboard::Korean));
        let after = state(Place::App, Some(NOTES), Some(Keyboard::Unknown));
        let mut known = ScreenState::nothing(None);
        assert!(!known.learns(&ScreenState::nothing(None)));
        assert!(known.learns(&typing));
        // Right after an input, and then as before.
        assert!(!known.learns(&after) && !known.learns(&typing));
        assert!(known.learns(&state(Place::App, Some(NOTES), None)));
        assert!(known.learns(&state(Place::Home, None, None)));

        let older = ScreenState {
            age_ms: Age::Known(5),
            sure: true,
            ..typing.clone()
        };
        assert!(typing.is_like(&older) && !typing.is_like(&after));
        assert_eq!(
            older.line(),
            format!("In front: {NOTES}, Covered: unknown, Keyboard: Korean, Orientation: unknown")
        );
    }
}
