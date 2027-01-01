//! What the owner's hooks, `ohand wait` and waiting agents are told about.
//!
//! A notice holds no typed text and nothing that is written on the screen, because it
//! leaves the control of whoever makes it. Only the one about another app names an app,
//! and never one that the owner protects. That is why these are not the events of the
//! control module.
//!
//! Silence only counts as an answer when whoever tells could have told all the time. See
//! [`Source`].

use std::{
    borrow::Cow,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::{
    sync::broadcast::{self, error::RecvError},
    time::{Instant, sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::cli::{
    rules::Rules,
    screen_state::{HIDDEN, Place, ScreenState, Turned, Unknown},
    switcher::Memory,
};

/// How often to look who has control. Apart from the look that stops an input, so
/// that nothing here can delay that.
const LOOK: Duration = Duration::from_millis(200);
/// How often whoever waits looks for itself, and then how long the notice may still take.
/// A change just before the first look of [`Feed::follow`] would never be told.
const LOOK_AGAIN: Duration = Duration::from_secs(1);
/// How many notices wait for a slow listener.
const KEPT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
pub enum Kind {
    /// Another app came to the front
    #[serde(rename = "app.changed")]
    #[value(name = "app.changed")]
    AppChanged,
    /// Something changed on the screen of an unprotected app
    #[serde(rename = "screen.changed")]
    #[value(name = "screen.changed")]
    ScreenChanged,
    /// The screen turned, once it is read
    #[serde(rename = "orientation.changed")]
    #[value(name = "orientation.changed")]
    OrientationChanged,
    /// The iPhone was locked
    #[serde(rename = "phone.locked")]
    #[value(name = "phone.locked")]
    Locked,
    /// Something else is known about the screen, see `ohand state`
    #[serde(rename = "screen.state")]
    #[value(name = "screen.state")]
    ScreenState,
    /// The owner took control
    #[serde(rename = "control.taken")]
    #[value(name = "control.taken")]
    Taken,
    /// The owner returned control
    #[serde(rename = "control.returned")]
    #[value(name = "control.returned")]
    Returned,
    /// The connection to the iPhone was lost
    #[serde(rename = "control.lost")]
    #[value(name = "control.lost")]
    Lost,
    /// The owner asked for something by voice, and it waits for an agent
    #[serde(rename = "request.waiting")]
    #[value(name = "request.waiting")]
    Asked,
    /// An invitation was used. For hooks only
    #[serde(rename = "invitation.used")]
    #[value(name = "invitation.used")]
    Invited,
    /// A used invitation came again, and its agent was disconnected. For hooks only
    #[serde(rename = "invitation.reused")]
    #[value(name = "invitation.reused")]
    Reused,
}

impl Kind {
    pub const ALL: [Self; 11] = [
        Self::AppChanged,
        Self::ScreenChanged,
        Self::OrientationChanged,
        Self::Locked,
        Self::ScreenState,
        Self::Taken,
        Self::Returned,
        Self::Lost,
        Self::Asked,
        Self::Invited,
        Self::Reused,
    ];
    /// What anyone can find out without the iPhone, or tells with [`Feed::tell`].
    const KNOWN: &[Self] = &[Self::ScreenState, Self::Taken, Self::Returned, Self::Asked];

    pub fn name(self) -> &'static str {
        match self {
            Self::AppChanged => "app.changed",
            Self::ScreenChanged => "screen.changed",
            Self::OrientationChanged => "orientation.changed",
            Self::Locked => "phone.locked",
            Self::ScreenState => "screen.state",
            Self::Taken => "control.taken",
            Self::Returned => "control.returned",
            Self::Lost => "control.lost",
            Self::Asked => "request.waiting",
            Self::Invited => "invitation.used",
            Self::Reused => "invitation.reused",
        }
    }

    /// Whether it says something about the screen, which not every agent may see.
    pub fn is_about_the_screen(self) -> bool {
        match self {
            Self::AppChanged
            | Self::ScreenChanged
            | Self::OrientationChanged
            | Self::Locked
            | Self::ScreenState => true,
            Self::Taken
            | Self::Returned
            | Self::Lost
            | Self::Asked
            | Self::Invited
            | Self::Reused => false,
        }
    }

    /// It is about other agents, so no agent is told.
    pub fn is_for_hooks(self) -> bool {
        matches!(self, Self::Invited | Self::Reused)
    }

    /// Whether only the process with the connection can tell.
    pub fn needs_the_connection(self) -> bool {
        self.source().is_some()
    }

    /// Whether the iPhone has to tell and can miss a change.
    pub fn can_be_missed(self) -> bool {
        matches!(self.source(), Some(Source::Fronts | Source::Screen))
    }

    /// Who tells about it. `None` when the files of `ohand` do.
    fn source(self) -> Option<Source> {
        match self {
            Self::AppChanged | Self::Locked => Some(Source::Fronts),
            Self::ScreenChanged => Some(Source::Screen),
            Self::OrientationChanged => Some(Source::Readings),
            Self::Lost => Some(Source::Link),
            Self::ScreenState
            | Self::Taken
            | Self::Returned
            | Self::Asked
            | Self::Invited
            | Self::Reused => None,
        }
    }
}

/// Who tells about something, and may be silent for a while without anyone being told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// The iPhone, about what is in front.
    Fronts,
    /// The video of the screen.
    Screen,
    /// What is read of the screen for something else. So it can never tell all the time.
    Readings,
    /// The connection.
    Link,
}

/// Whether a source tells now, and how often it stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Hearing {
    is_live: bool,
    gaps: u64,
}

#[derive(Debug, Default)]
struct Senses {
    fronts: Hearing,
    screen: Hearing,
    readings: Hearing,
    link: Hearing,
    /// Short breaks matter to an ongoing voice session even before a public notice.
    down: bool,
    breaks: u64,
    /// Whether these are so now, as far as a live source told.
    is_locked: bool,
    is_lost: bool,
    is_held_up: bool,
    /// What is in front, as far as anybody knows.
    side: Option<Side>,
}

impl Senses {
    fn of(&mut self, source: Source) -> &mut Hearing {
        match source {
            Source::Fronts => &mut self.fronts,
            Source::Screen => &mut self.screen,
            Source::Readings => &mut self.readings,
            Source::Link => &mut self.link,
        }
    }
}

/// What is in front, for a notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Side {
    Home,
    App(String),
    /// An app that the owner protects. All of them look the same from here.
    Hidden,
}

impl Side {
    fn is_hidden(&self, hides: impl Fn(&str) -> bool) -> bool {
        match self {
            Self::Home => false,
            Self::App(app) => hides(app),
            Self::Hidden => true,
        }
    }

    fn without(self, hides: impl Fn(&str) -> bool) -> Self {
        match self {
            Self::App(app) if hides(&app) => Self::Hidden,
            side => side,
        }
    }
}

/// Whether an input of `ohand` went out shortly before. It need not be the cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum AfterInput {
    Known(bool),
    /// Nobody saw when it happened.
    Unknown(Unknown),
}

/// Something about the screen.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Sight {
    pub from: Side,
    pub to: Side,
    pub after_input: AfterInput,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    /// Changes when a field changes its meaning.
    pub v: u32,
    /// Grows by one, so a gap shows that some were missed. Only for who listens all the time,
    /// see [`Told`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    pub at: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// Where the iPhone is now. Only for another app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    place: Option<Place>,
    /// The bundle ID or `hidden`, and none on the Home Screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after_input: Option<AfterInput>,
    /// Which way the screen was turned when it was last told, and which way it is now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<Turned>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<Turned>,
    /// For [`Notice::without`]. No app that the owner protects is in here either.
    #[serde(skip)]
    sides: Option<(Side, Side)>,
    /// The number of the owner's latest take when it was noticed.
    #[serde(skip)]
    takes: Option<u64>,
    // Local to the current screen memory. Never put it on the wire.
    #[serde(skip)]
    subscription: Option<u64>,
}

impl Notice {
    /// Whether it was so before somebody who then saw this many takes. The notice of a
    /// short take can come late.
    fn is_older_than(&self, seen: u64) -> bool {
        self.takes.is_some_and(|takes| match self.kind {
            Kind::Taken => takes <= seen,
            _ => takes < seen,
        })
    }

    /// The same for somebody who may not know about these apps. `None` when it says
    /// something about nothing else.
    pub(crate) fn without(mut self, hides: impl Fn(&str) -> bool) -> Option<Self> {
        let Some((from, to)) = self.sides.take() else {
            return Some(self);
        };
        let (from, to) = (from.without(&hides), to.without(&hides));
        match self.kind {
            Kind::AppChanged if from == to => return None,
            Kind::AppChanged => self.goes_to(&to),
            Kind::ScreenChanged | Kind::OrientationChanged if to == Side::Hidden => return None,
            _ => {}
        }
        self.sides = Some((from, to));
        Some(self)
    }

    /// Another app came, and one of the two is hidden.
    fn goes_through(&self, hides: impl Fn(&str) -> bool) -> bool {
        let sides = self
            .sides
            .as_ref()
            .filter(|_| self.kind == Kind::AppChanged);
        sides.is_some_and(|(from, to)| from.is_hidden(&hides) || to.is_hidden(&hides))
    }

    fn goes_to(&mut self, to: &Side) {
        (self.place, self.app) = match to {
            Side::Home => (Some(Place::Home), None),
            Side::App(app) => (Some(Place::App), Some(app.clone())),
            Side::Hidden => (Some(Place::App), Some(HIDDEN.into())),
        };
    }
}

/// How waiting ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Waited {
    /// Without the notice when nobody told, and only a look shows that it is so now.
    Came(Option<Notice>),
    /// It was so before anyone waited.
    Already,
    /// It did not come while this could tell.
    TimedOut,
    /// It may have happened. The reason is for whoever waits.
    Unknown(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// It happened while you waited.
    Came,
    /// It was so already when you asked.
    Already,
    /// Nothing was noticed in this time.
    TimedOut,
    /// Nobody can tell. It may have happened.
    Unknown,
}

/// The same for programs and agents. The event has no number here, which is only for who
/// listens all the time.
#[derive(Debug, Serialize, Deserialize)]
pub struct Told {
    pub outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<Notice>,
    /// Why nobody can tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Cow<'static, str>>,
}

impl From<Waited> for Told {
    fn from(waited: Waited) -> Self {
        let (outcome, event, reason) = match waited {
            Waited::Came(notice) => {
                let unnumbered = notice.map(|notice| Notice {
                    seq: None,
                    ..notice
                });
                (Outcome::Came, unnumbered, None)
            }
            Waited::Already => (Outcome::Already, None, None),
            Waited::TimedOut => (Outcome::TimedOut, None, None),
            Waited::Unknown(why) => (Outcome::Unknown, None, Some(why.into())),
        };
        Self {
            outcome,
            event,
            reason,
        }
    }
}

const NO_SERVER: &str = "only agents and hooks of `ohand serve` are told about this";
const ONLY_CONNECTED: &str = "only the process with the connection to the iPhone can tell";
const FOR_HOOKS: &str = "only hooks are told about this";
const MISSED: &str = "some events were missed";
/// The owner can also take control twice, without returning it in between.
const TOO_QUICK: &str = "control may have changed hands for a moment";
const UNREADABLE: &str = "ohand cannot read who has control";
/// A wait can outlast the service or begin before the baseline.
const NOT_ALL_THE_TIME: &str = "ohand did not hear from the iPhone all the time";
const ONLY_READ: &str =
    "a turn between readings, pictures, input checks or changes in an open video can be missed";
pub(crate) const NOT_CONNECTED: &str = "the connection to the iPhone was not open all the time";
/// It is no loss, because the iPhone answers.
pub(crate) const HELD_UP: &str = "the iPhone answers, but there is no connection to it for more than 10 \
                                  seconds. It may be locked";
const STOPPING: &str = "ohand is stopping";

#[cfg(test)]
type BeforeApp = Box<dyn FnOnce() + Send>;

/// Passes notices on. Whoever listens too slowly loses some, and never holds up
/// anyone else.
#[derive(Clone)]
pub struct Feed {
    rules: Rules,
    known: &'static [Kind],
    senses: Arc<Mutex<Senses>>,
    last: Arc<Mutex<u64>>,
    /// Until when a request of the owner waits. `None` where nobody can know.
    requests: Arc<Mutex<Option<Option<Instant>>>>,
    #[cfg(test)]
    pub(crate) before_app: Arc<Mutex<Option<BeforeApp>>>,
    #[cfg(test)]
    pub(crate) observed_channel: Arc<Mutex<Option<u64>>>,
    out: broadcast::Sender<Notice>,
    /// The same for the hooks, in two parts. What often happens on the screen leaves the
    /// others their room.
    rare: broadcast::Sender<Notice>,
    often: broadcast::Sender<Notice>,
    stop: CancellationToken,
}

impl Feed {
    /// `stop` ends all waiting. Nothing comes by itself without [`Feed::follow`].
    pub fn new(dir: &Path, stop: CancellationToken) -> Self {
        Self {
            rules: Rules::in_folder(dir.to_owned()),
            known: Kind::KNOWN,
            senses: Arc::default(),
            last: Arc::default(),
            requests: Arc::default(),
            #[cfg(test)]
            before_app: Arc::default(),
            #[cfg(test)]
            observed_channel: Arc::default(),
            out: broadcast::Sender::new(KEPT),
            rare: broadcast::Sender::new(KEPT),
            often: broadcast::Sender::new(KEPT),
            stop,
        }
    }

    /// For the process with the connection. Its sources tell with [`Feed::tell`] and
    /// [`Feed::hears`].
    pub(crate) fn with_the_connection(self) -> Self {
        Self {
            known: &Kind::ALL,
            ..self
        }
    }

    /// As if every source told all the time.
    #[cfg(test)]
    pub(crate) fn that_knows_all(self) -> Self {
        for source in [
            Source::Fronts,
            Source::Screen,
            Source::Readings,
            Source::Link,
        ] {
            self.hears(source, true);
        }
        self.with_the_connection()
    }

    fn senses(&self) -> MutexGuard<'_, Senses> {
        self.senses.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether this source would tell from now on. If not, silence means nothing.
    pub(crate) fn hears(&self, source: Source, is_live: bool) {
        let mut senses = self.senses();
        let hearing = senses.of(source);
        if hearing.is_live && !is_live {
            hearing.gaps += 1;
        }
        hearing.is_live = is_live;
    }

    /// It may have missed something, but tells again.
    pub(crate) fn missed(&self, source: Source) {
        self.senses().of(source).gaps += 1;
    }

    /// There was a connection, and nobody was told that it is lost.
    pub(crate) fn may_be_lost(&self) -> bool {
        self.senses().link.is_live
    }

    pub(crate) fn is_locked(&self, is_locked: bool) {
        self.senses().is_locked = is_locked;
    }

    pub(crate) fn shows(&self, side: Option<Side>) {
        self.senses().side = side;
    }

    pub(crate) fn link_down(&self, down: bool) {
        let mut senses = self.senses();
        if down && !senses.down {
            senses.breaks += 1;
        }
        senses.down = down;
    }

    /// A break still counts when the phone has already reconnected.
    pub(crate) fn link_generation(&self) -> Option<u64> {
        let senses = self.senses();
        (!senses.down && !senses.is_lost && !senses.is_held_up).then_some(senses.breaks)
    }

    pub(crate) fn is_lost(&self, is_lost: bool) {
        self.senses().is_lost = is_lost;
    }

    /// The iPhone answers, but lets nobody in, such as while it is locked.
    pub(crate) fn is_held_up(&self, is_held_up: bool) {
        self.senses().is_held_up = is_held_up;
    }

    /// Whoever waits for the loss of the connection gets an answer now.
    pub(crate) fn is_gone(&self) -> bool {
        let senses = self.senses();
        senses.is_lost || senses.is_held_up
    }

    /// Whether nobody can tell for as long as that stays so.
    fn cannot_tell(&self, kind: Kind) -> bool {
        kind == Kind::Lost && self.senses().is_held_up
    }

    pub fn listen(&self) -> broadcast::Receiver<Notice> {
        self.out.subscribe()
    }

    /// What happens on the screen comes from the second one, and everything else from the
    /// first.
    pub(crate) fn listen_for_hooks(&self) -> [broadcast::Receiver<Notice>; 2] {
        [&self.rare, &self.often].map(broadcast::Sender::subscribe)
    }

    #[cfg(test)]
    pub(crate) fn observed_side(&self) -> Option<Side> {
        self.senses().side.clone()
    }

    #[cfg(test)]
    pub fn listeners(&self) -> usize {
        self.out.receiver_count()
    }

    /// Until when a request waits for an agent. After the first call, this can tell.
    pub(crate) fn requests_until(&self, until: Option<Instant>) {
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        *requests = Some(until);
    }

    fn has_request(&self) -> Option<bool> {
        let requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        requests.map(|until| until.is_some_and(|until| until > Instant::now()))
    }

    /// Never waits for a listener.
    pub fn tell(&self, kind: Kind) {
        self.send(kind, |_| {});
    }

    pub(crate) fn tell_seen(&self, kind: Kind, seen: Sight) {
        self.tell_from(kind, seen, None);
    }

    pub(crate) fn tell_from(&self, kind: Kind, seen: Sight, subscription: Option<u64>) {
        self.send(kind, |notice| {
            notice.subscription = subscription;
            notice.after_input = Some(seen.after_input);
            if kind == Kind::AppChanged {
                notice.goes_to(&seen.to);
            }
            notice.sides = Some((seen.from, seen.to));
        });
    }

    /// The screen turned while this was in front.
    pub(crate) fn tell_turned(&self, side: Side, from: Turned, to: Turned) {
        self.send(Kind::OrientationChanged, |notice| {
            (notice.from, notice.to) = (Some(from), Some(to));
            notice.sides = Some((side.clone(), side));
        });
    }

    fn send(&self, kind: Kind, fill: impl FnOnce(&mut Notice)) {
        // Held while sending, so that they come out in the order of their numbers.
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        *last += 1;
        let mut notice = Notice {
            v: 1,
            seq: Some(*last),
            at: OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .unwrap_or_default(),
            kind,
            place: None,
            app: None,
            after_input: None,
            from: None,
            to: None,
            sides: None,
            takes: None,
            subscription: None,
        };
        fill(&mut notice);
        let for_hooks = match kind.is_about_the_screen() {
            true => &self.often,
            false => &self.rare,
        };
        // Without listeners nobody needs it.
        let _ = for_hooks.send(notice.clone());
        #[cfg(test)]
        if kind == Kind::AppChanged
            && let Some(run) = self.before_app.lock().unwrap().take()
        {
            run();
        }
        let _ = self.out.send(notice);
    }

    /// Tells when control changes hands. Never ends.
    pub async fn follow(self) {
        let mut before = self.rules.takes().ok();
        loop {
            sleep(LOOK).await;
            // While nobody can read it, the last thing known still counts.
            let Ok(now) = self.rules.takes() else {
                continue;
            };
            if let Some(before) = before {
                changes(before, now)
                    .iter()
                    .for_each(|kind| self.send(*kind, |notice| notice.takes = Some(now.0)));
            }
            before = Some(now);
        }
    }

    /// Tells when something else is known about the screen. Never ends. What nobody knows
    /// for a moment, such as after an input, is no news.
    pub(crate) async fn follow_screen(self, screen: Memory) {
        let mut last = ScreenState::nothing(None);
        let mut known = last.clone();
        loop {
            last = screen.other_than(&last, &self.rules).await;
            if known.learns(&last) {
                self.tell(Kind::ScreenState);
            }
        }
    }

    /// Whether it is so now, and how often the owner took control. `None` for what is
    /// no lasting state.
    fn is_so(&self, kind: Kind) -> Result<Option<(bool, u64)>, &'static str> {
        let awaited = match kind {
            Kind::Taken => true,
            Kind::Returned => false,
            Kind::Asked => {
                let waits = self.has_request().ok_or(NO_SERVER)?;
                return Ok(Some((waits, 0)));
            }
            Kind::Locked => {
                let senses = self.senses();
                return Ok(Some((senses.fronts.is_live && senses.is_locked, 0)));
            }
            Kind::Lost => return Ok(Some((self.senses().is_lost, 0))),
            Kind::AppChanged
            | Kind::ScreenChanged
            | Kind::OrientationChanged
            | Kind::ScreenState
            | Kind::Invited
            | Kind::Reused => return Ok(None),
        };
        match self.rules.takes() {
            Ok((takes, taken)) => Ok(Some((taken == awaited, takes))),
            Err(_) => Err(UNREADABLE),
        }
    }

    /// What its source did so far. `None` when it has none that can be silent.
    fn hearing(&self, kind: Kind) -> Option<Hearing> {
        let source = kind.source()?;
        Some(*self.senses().of(source))
    }

    pub async fn wait(&self, kind: Kind, at_most: Duration) -> Waited {
        self.wait_for(kind, at_most, |_| false, || true).await
    }

    /// The same for somebody who may not know about these apps. What only says something
    /// about them does not end the wait. `may_hear` is asked about each [`Kind::ScreenState`],
    /// which does not say what it is about.
    pub(crate) async fn wait_for(
        &self,
        kind: Kind,
        at_most: Duration,
        hides: impl Fn(&str) -> bool,
        may_hear: impl FnMut() -> bool,
    ) -> Waited {
        self.wait_with(kind, at_most, hides, may_hear, || None::<((), u64)>)
            .await
    }

    pub(crate) async fn wait_with<T>(
        &self,
        kind: Kind,
        at_most: Duration,
        hides: impl Fn(&str) -> bool,
        mut may_hear: impl FnMut() -> bool,
        registered: impl FnOnce() -> Option<(T, u64)>,
    ) -> Waited {
        if kind.is_for_hooks() {
            return Waited::Unknown(FOR_HOOKS);
        }
        if !self.known.contains(&kind) {
            return Waited::Unknown(ONLY_CONNECTED);
        }
        // Before looking, so that nothing gets lost in between.
        let mut notices = self.listen();
        let lease = registered();
        let hearing = self.hearing(kind);
        let before = match self.is_so(kind) {
            Ok(Some((true, _))) => return Waited::Already,
            Err(why) => return Waited::Unknown(why),
            Ok(_) if self.cannot_tell(kind) => return Waited::Unknown(HELD_UP),
            Ok(before) => before,
        };
        // For what happens on the screen of such an app, silence is no answer.
        let is_hidden = self
            .senses()
            .side
            .clone()
            .is_some_and(|s| s.is_hidden(&hides));
        let was_hidden = AtomicBool::new(is_hidden);
        // Known from its own look. Nothing that comes later can change that.
        let is_seen = AtomicBool::new(false);
        let is_old = |notice: &Notice| before.is_some_and(|(_, takes)| notice.is_older_than(takes));
        let come = async {
            loop {
                match notices.recv().await {
                    Ok(notice) if is_old(&notice) => {}
                    // A command can discover the same change after the service
                    // fails. Neither that answer nor another service is proof.
                    Ok(notice)
                        if lease
                            .as_ref()
                            .is_some_and(|(_, id)| notice.subscription != Some(*id)) => {}
                    Ok(notice) if notice.kind == Kind::ScreenState && kind == notice.kind => {
                        if may_hear() {
                            return Waited::Came(Some(notice));
                        }
                    }
                    Ok(notice) if notice.kind == kind => {
                        if let Some(notice) = notice.without(&hides) {
                            return Waited::Came(Some(notice));
                        }
                    }
                    // Whatever happens in there is not told.
                    Ok(notice) if notice.goes_through(&hides) => {
                        was_hidden.store(true, Ordering::Relaxed);
                    }
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => return Waited::Unknown(MISSED),
                    Err(RecvError::Closed) => return Waited::Unknown(STOPPING),
                }
            }
        };
        let is_so = async {
            loop {
                sleep(LOOK_AGAIN).await;
                if self.cannot_tell(kind) {
                    return Waited::Unknown(HELD_UP);
                }
                if let Ok(Some((true, _))) = self.is_so(kind) {
                    is_seen.store(true, Ordering::Relaxed);
                    // On a busy computer this look can be before the one that tells.
                    sleep(LOOK_AGAIN).await;
                    return Waited::Came(None);
                }
            }
        };
        let waited = tokio::select! {
            biased;
            () = self.stop.cancelled() => Waited::Unknown(STOPPING),
            come = timeout(at_most, come) => come.unwrap_or_else(|_| match self.is_so(kind) {
                // It came at the last moment.
                Ok(Some((true, _))) => Waited::Came(None),
                Err(why) => Waited::Unknown(why),
                Ok(now) if now != before => Waited::Unknown(TOO_QUICK),
                Ok(_) if hearing != self.hearing(kind) || hearing.is_some_and(|h| !h.is_live) => {
                    Waited::Unknown(match kind {
                        Kind::Lost => NOT_CONNECTED,
                        Kind::OrientationChanged => ONLY_READ,
                        _ => NOT_ALL_THE_TIME,
                    })
                }
                Ok(_) if kind == Kind::ScreenChanged && was_hidden.load(Ordering::Relaxed) => {
                    Waited::Unknown(NOT_ALL_THE_TIME)
                }
                Ok(_) => Waited::TimedOut,
            }),
            came = is_so => came,
        };
        match waited {
            Waited::Unknown(_) | Waited::TimedOut if is_seen.load(Ordering::Relaxed) => {
                Waited::Came(None)
            }
            waited => waited,
        }
    }
}

/// What happened between two looks. Each has how often the owner took control, and
/// whether the owner had it.
fn changes((takes, was): (u64, bool), (now, is): (u64, bool)) -> &'static [Kind] {
    match (was, is) {
        (false, true) => &[Kind::Taken],
        (true, false) => &[Kind::Returned],
        (false, false) if now > takes => &[Kind::Taken, Kind::Returned],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::state::{Store, temporary};

    fn feed(store: &Store) -> Feed {
        Feed::new(store.dir(), CancellationToken::new())
    }

    const LONG: Duration = Duration::from_secs(20);
    const SHORT: Duration = Duration::from_millis(50);

    #[test]
    fn every_kind_has_one_name_everywhere() {
        for kind in Kind::ALL {
            assert_eq!(serde_json::to_value(kind).unwrap(), kind.name());
            assert_eq!(kind.to_possible_value().unwrap().get_name(), kind.name());
        }
    }

    #[test]
    fn a_short_take_is_told_too() {
        use Kind::{Returned, Taken};
        for (before, now, told) in [
            ((1, false), (1, false), &[][..]),
            ((1, false), (2, true), &[Taken]),
            ((2, true), (3, true), &[]),
            ((2, true), (2, false), &[Returned]),
            ((2, false), (3, false), &[Taken, Returned]),
            // The owner deleted a damaged state.
            ((9, true), (0, false), &[Returned]),
            ((9, false), (0, false), &[]),
        ] {
            assert_eq!(changes(before, now), told, "{before:?} {now:?}");
        }
    }

    #[tokio::test]
    async fn waits_until_control_changes_hands() {
        let store = temporary();
        let feed = feed(&store);
        let _following =
            tokio_util::task::AbortOnDropHandle::new(tokio::spawn(feed.clone().follow()));
        assert_eq!(feed.wait(Kind::Returned, LONG).await, Waited::Already);
        let (taken, ()) = tokio::join!(feed.wait(Kind::Taken, LONG), async {
            sleep(SHORT).await;
            store.update(|s| s.take()).unwrap();
        });
        let Waited::Came(Some(notice)) = taken else {
            panic!("{taken:?}")
        };
        assert_eq!((notice.kind, notice.seq), (Kind::Taken, Some(1)));
        assert_eq!(feed.wait(Kind::Taken, LONG).await, Waited::Already);
        assert_eq!(feed.wait(Kind::Returned, SHORT).await, Waited::TimedOut);
    }

    #[tokio::test]
    async fn does_not_deny_a_return_that_was_too_short_to_see() {
        let store = temporary();
        store.update(|s| s.take()).unwrap();
        let feed = feed(&store);
        let _following =
            tokio_util::task::AbortOnDropHandle::new(tokio::spawn(feed.clone().follow()));
        let (returned, ()) = tokio::join!(feed.wait(Kind::Returned, 10 * SHORT), async {
            sleep(SHORT).await;
            store
                .update(|s| {
                    s.give();
                    s.take();
                })
                .unwrap();
        });
        assert_eq!(returned, Waited::Unknown(TOO_QUICK));
        // That was before this one.
        assert_eq!(feed.wait(Kind::Returned, SHORT).await, Waited::TimedOut);
    }

    #[tokio::test(start_paused = true)]
    async fn notices_a_change_that_nobody_told() {
        let store = temporary();
        let feed = feed(&store);
        let (taken, ()) = tokio::join!(feed.wait(Kind::Taken, LONG), async {
            sleep(SHORT).await;
            store.update(|s| s.take()).unwrap();
        });
        assert_eq!(taken, Waited::Came(None));
        // Also when the time is up before anyone looks again.
        store.update(|s| s.give()).unwrap();
        let (taken, ()) = tokio::join!(feed.wait(Kind::Taken, 4 * SHORT), async {
            sleep(SHORT).await;
            store.update(|s| s.take()).unwrap();
        });
        assert_eq!(taken, Waited::Came(None));
    }

    /// As on a computer that is so busy that the look of whoever waits is the first.
    #[tokio::test(start_paused = true)]
    async fn a_change_while_waiting_was_not_so_already() {
        let store = temporary();
        let feed = feed(&store);
        let (taken, ()) = tokio::join!(feed.wait(Kind::Taken, LONG), async {
            sleep(SHORT).await;
            store.update(|s| s.take()).unwrap();
            sleep(LOOK_AGAIN + 4 * SHORT).await;
            feed.tell(Kind::Taken);
        });
        let Waited::Came(Some(notice)) = taken else {
            panic!("{taken:?}")
        };
        assert_eq!((notice.kind, notice.seq), (Kind::Taken, Some(1)));
    }

    /// It ends before anyone told, or control goes back meanwhile.
    #[tokio::test(start_paused = true)]
    async fn what_was_seen_is_not_forgotten() {
        for change in 0..4 {
            let store = temporary();
            let feed = feed(&store);
            let at_most = LOOK_AGAIN + if change == 0 { 4 * SHORT } else { LONG };
            let (taken, ()) = tokio::join!(feed.wait(Kind::Taken, at_most), async {
                sleep(SHORT).await;
                store.update(|s| s.take()).unwrap();
                sleep(LOOK_AGAIN).await;
                match change {
                    0 => drop(store.update(|s| s.give()).unwrap()),
                    1 => feed.stop.cancel(),
                    2 => (0..=KEPT).for_each(|_| feed.tell(Kind::Returned)),
                    _ => std::fs::write(store.dir().join("state.json"), "{").unwrap(),
                }
            });
            assert_eq!(taken, Waited::Came(None), "{change}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_late_notice_of_an_earlier_change_does_not_count() {
        let store = temporary();
        let feed = feed(&store);
        let _following =
            tokio_util::task::AbortOnDropHandle::new(tokio::spawn(feed.clone().follow()));
        let mut heard = feed.listen();
        // The first look has to be before the change.
        sleep(SHORT).await;
        let short = |s: &mut crate::serve::state::State| {
            s.take();
            s.give();
        };
        store.update(short).unwrap();
        assert_eq!(feed.wait(Kind::Taken, LONG).await, Waited::TimedOut);
        assert_eq!(heard.recv().await.unwrap().kind, Kind::Taken);
        // One that comes while it waits still does.
        let (taken, ()) = tokio::join!(feed.wait(Kind::Taken, LONG), async {
            sleep(SHORT).await;
            store.update(short).unwrap();
        });
        assert!(matches!(taken, Waited::Came(Some(_))), "{taken:?}");
    }

    #[test]
    fn a_notice_from_before_is_known_by_the_takes() {
        for (kind, takes, seen, is_older) in [
            (Kind::Taken, 2, 2, true),
            (Kind::Taken, 3, 2, false),
            (Kind::Returned, 1, 2, true),
            (Kind::Returned, 2, 2, false),
        ] {
            let notice = Notice {
                v: 1,
                seq: Some(1),
                at: String::new(),
                kind,
                place: None,
                app: None,
                after_input: None,
                from: None,
                to: None,
                sides: None,
                takes: Some(takes),
                subscription: None,
            };
            assert_eq!(notice.is_older_than(seen), is_older, "{kind:?} {takes}");
        }
    }

    #[tokio::test]
    async fn never_takes_silence_for_an_answer_when_it_cannot_tell() {
        let store = temporary();
        let feed = feed(&store);
        for kind in Kind::ALL.into_iter().filter(|k| k.needs_the_connection()) {
            let told = feed.wait(kind, LONG).await;
            assert_eq!(told, Waited::Unknown(ONLY_CONNECTED));
        }
        let all = feed.clone().that_knows_all();
        assert_eq!(all.wait(Kind::Lost, SHORT).await, Waited::TimedOut);
        // Too many at once for whoever waits.
        let (lost, ()) = tokio::join!(all.wait(Kind::Lost, LONG), async {
            (0..=KEPT).for_each(|_| all.tell(Kind::AppChanged));
        });
        assert_eq!(lost, Waited::Unknown(MISSED));

        std::fs::write(store.dir().join("state.json"), "{").unwrap();
        let taken = feed.wait(Kind::Taken, LONG).await;
        assert_eq!(taken, Waited::Unknown(UNREADABLE));
        feed.stop.cancel();
        let lost = all.wait(Kind::Lost, LONG).await;
        assert_eq!(lost, Waited::Unknown(STOPPING));
    }
    #[tokio::test(start_paused = true)]
    async fn silence_only_counts_when_the_source_told_all_the_time() {
        let store = temporary();
        let feed = feed(&store).with_the_connection();
        for (kind, source, why) in [
            (Kind::AppChanged, Source::Fronts, NOT_ALL_THE_TIME),
            (Kind::Locked, Source::Fronts, NOT_ALL_THE_TIME),
            (Kind::ScreenChanged, Source::Screen, NOT_ALL_THE_TIME),
            (Kind::OrientationChanged, Source::Readings, ONLY_READ),
            (Kind::Lost, Source::Link, NOT_CONNECTED),
        ] {
            let unknown = Waited::Unknown(why);
            feed.hears(source, false);
            assert_eq!(feed.wait(kind, SHORT).await, unknown, "{kind:?}");
            // It begins or ends meanwhile, or was away for a moment.
            for (before, then) in [
                (false, &[true][..]),
                (true, &[false]),
                (true, &[false, true]),
            ] {
                feed.hears(source, before);
                let (told, ()) = tokio::join!(feed.wait(kind, 4 * SHORT), async {
                    sleep(SHORT).await;
                    then.iter().for_each(|is_live| feed.hears(source, *is_live));
                });
                assert_eq!(told, unknown, "{kind:?} {before} {then:?}");
            }
            feed.hears(source, true);
            assert_eq!(feed.wait(kind, SHORT).await, Waited::TimedOut, "{kind:?}");
            // Whatever comes is still told.
            feed.hears(source, false);
            let (told, ()) = tokio::join!(feed.wait(kind, LONG), async {
                sleep(SHORT).await;
                feed.tell(kind);
            });
            assert!(matches!(told, Waited::Came(Some(_))), "{kind:?} {told:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn says_at_once_that_it_is_locked_or_lost_already() {
        let store = temporary();
        let feed = feed(&store).that_knows_all();
        feed.is_locked(true);
        assert_eq!(feed.wait(Kind::Locked, LONG).await, Waited::Already);
        // By now somebody may have unlocked it.
        feed.hears(Source::Fronts, false);
        let told = feed.wait(Kind::Locked, SHORT).await;
        assert_eq!(told, Waited::Unknown(NOT_ALL_THE_TIME));
        feed.is_lost(true);
        assert_eq!(feed.wait(Kind::Lost, LONG).await, Waited::Already);
    }

    const NOTES: &str = "com.example.notes";
    const BANK: &str = "com.example.bank";
    const SHOP: &str = "com.example.shop";

    #[tokio::test(start_paused = true)]
    async fn somebody_who_may_not_know_an_app_hears_nothing_about_it() {
        let store = temporary();
        let feed = feed(&store).that_knows_all();
        let app = |id: &str| Side::App(id.into());
        let hears = async |kind, from, to, hidden: &[&str]| {
            let hides = |app: &str| hidden.contains(&app);
            let (told, ()) = tokio::join!(feed.wait_for(kind, 4 * SHORT, hides, || true), async {
                sleep(SHORT).await;
                let after_input = AfterInput::Known(true);
                feed.tell_seen(
                    kind,
                    Sight {
                        from,
                        to,
                        after_input,
                    },
                );
            });
            match told {
                Waited::Came(Some(notice)) => {
                    let told = serde_json::to_value(notice).unwrap();
                    Some((told["place"].clone(), told["app"].clone()))
                }
                Waited::TimedOut => None,
                Waited::Unknown(NOT_ALL_THE_TIME) if kind == Kind::ScreenChanged => None,
                told => panic!("{told:?}"),
            }
        };
        let (moved, null) = (Kind::ScreenChanged, serde_json::Value::Null);
        let changed = Kind::AppChanged;
        let is = |place: &str, app: &str| Some((place.into(), app.into()));
        assert_eq!(
            hears(changed, Side::Home, app(NOTES), &[]).await,
            is("app", NOTES)
        );
        let home = hears(changed, app(BANK), Side::Home, &[BANK]).await;
        assert_eq!(home, Some(("home".into(), null.clone())));
        let bank = hears(changed, app(NOTES), app(BANK), &[BANK]).await;
        assert_eq!(bank, is("app", HIDDEN));
        // One that is hidden from everybody looks the same as one hidden from this one.
        for from in [app(SHOP), Side::Hidden] {
            assert_eq!(hears(changed, from, app(BANK), &[BANK, SHOP]).await, None);
        }
        let notes = hears(moved, app(NOTES), app(NOTES), &[BANK]).await;
        assert_eq!(notes, Some((null.clone(), null)));
        assert_eq!(hears(moved, app(BANK), app(BANK), &[BANK]).await, None);
        // Also when it became hidden only after the screen turned.
        for (hidden, is_told) in [(NOTES, true), (BANK, false)] {
            let hides = |app: &str| app == hidden;
            let turned = Kind::OrientationChanged;
            let (told, ()) =
                tokio::join!(feed.wait_for(turned, 4 * SHORT, hides, || true), async {
                    sleep(SHORT).await;
                    feed.tell_turned(app(BANK), Turned::Portrait, Turned::LandscapeLeft);
                });
            assert_eq!(matches!(told, Waited::Came(Some(_))), is_told, "{told:?}");
        }
        // It was in front for a part of the time, whether anything moved there or not.
        let hides = |app: &str| app == BANK;
        let waits = || feed.wait_for(moved, 4 * SHORT, hides, || true);
        feed.shows(Some(app(NOTES)));
        assert_eq!(waits().await, Waited::TimedOut);
        let (told, ()) = tokio::join!(waits(), async {
            sleep(SHORT).await;
            for (from, to) in [(NOTES, BANK), (BANK, NOTES)] {
                let after_input = AfterInput::Known(false);
                let (from, to) = (app(from), app(to));
                let seen = Sight {
                    from,
                    to,
                    after_input,
                };
                feed.tell_seen(changed, seen);
            }
        });
        assert_eq!(told, Waited::Unknown(NOT_ALL_THE_TIME));
        feed.shows(Some(app(BANK)));
        assert_eq!(waits().await, Waited::Unknown(NOT_ALL_THE_TIME));
    }

    #[test]
    fn a_notice_only_has_the_fields_that_fit_it() {
        let store = temporary();
        let feed = feed(&store);
        let mut heard = feed.listen();
        let mut line = || {
            let mut notice = heard.try_recv().unwrap();
            notice.at = "now".into();
            let line = serde_json::to_string(&notice).unwrap();
            // The commands read it again.
            let again: Notice = serde_json::from_str(&line).unwrap();
            assert_eq!(serde_json::to_string(&again).unwrap(), line);
            line
        };
        feed.tell(Kind::Taken);
        assert_eq!(
            line(),
            r#"{"v":1,"seq":1,"at":"now","type":"control.taken"}"#
        );
        let seen = |to, after_input| Sight {
            from: Side::Home,
            to,
            after_input,
        };
        let unknown = AfterInput::Unknown(Unknown::Unknown);
        feed.tell_seen(Kind::AppChanged, seen(Side::App(NOTES.into()), unknown));
        assert_eq!(
            line(),
            r#"{"v":1,"seq":2,"at":"now","type":"app.changed","place":"app","app":"com.example.notes","after_input":"unknown"}"#
        );
        let no_input = AfterInput::Known(false);
        feed.tell_seen(Kind::Locked, seen(Side::Hidden, no_input));
        assert_eq!(
            line(),
            r#"{"v":1,"seq":3,"at":"now","type":"phone.locked","after_input":false}"#
        );
    }
}
