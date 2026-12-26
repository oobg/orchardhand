//! What the owner's hooks, `ohand wait` and waiting agents are told about.
//!
//! A notice holds no typed text and names no app, because it leaves the control of
//! whoever makes it. That is why these are not the events of the control module.
//! The control module does not tell about other apps at any time yet. Once it does, it is
//! passed on with [`Feed::tell`]. Only `ohand serve` tells about lost connections.

use std::{
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use clap::ValueEnum;
use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::{
    sync::broadcast::{self, error::RecvError},
    time::{Instant, sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::cli::{rules::Rules, screen_state::ScreenState, switcher::Memory};

/// How often to look who has control. Apart from the look that stops an input, so
/// that nothing here can delay that.
const LOOK: Duration = Duration::from_millis(200);
/// How often whoever waits looks for itself, and then how long the notice may still take.
/// A change just before the first look of [`Feed::follow`] would never be told.
const LOOK_AGAIN: Duration = Duration::from_secs(1);
/// How many notices wait for a slow listener.
const KEPT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum, JsonSchema)]
pub enum Kind {
    /// Another app came to the front
    #[serde(rename = "app.changed")]
    #[value(name = "app.changed")]
    // Agents are told of it once it is in `KNOWN`.
    #[schemars(skip)]
    AppChanged,
    /// Something else is known about the screen. `ohand state` says what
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
    #[schemars(skip)]
    Invited,
    /// A used invitation came again, and its agent was disconnected. For hooks only
    #[serde(rename = "invitation.reused")]
    #[value(name = "invitation.reused")]
    #[schemars(skip)]
    Reused,
}

impl Kind {
    pub const ALL: [Self; 8] = [
        Self::AppChanged,
        Self::ScreenState,
        Self::Taken,
        Self::Returned,
        Self::Lost,
        Self::Asked,
        Self::Invited,
        Self::Reused,
    ];
    /// What `ohand` finds out by itself.
    const KNOWN: &[Self] = &[Self::ScreenState, Self::Taken, Self::Returned, Self::Asked];
    /// The same while `ohand serve` runs, which keeps its connection open.
    const KNOWN_TO_THE_SERVER: &[Self] = &[
        Self::ScreenState,
        Self::Taken,
        Self::Returned,
        Self::Lost,
        Self::Asked,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::AppChanged => "app.changed",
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
            Self::AppChanged | Self::ScreenState => true,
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

    /// Whether a hook for it can run.
    pub fn is_known(self) -> bool {
        Self::KNOWN_TO_THE_SERVER.contains(&self) || self.is_for_hooks()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Notice {
    /// Changes when a field changes its meaning.
    pub v: u32,
    /// Grows by one, so a gap shows that some were missed.
    pub seq: u64,
    pub at: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// How often the owner had taken control when it was noticed.
    #[serde(skip)]
    takes: Option<u64>,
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

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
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

/// The same for programs and agents.
#[derive(Debug, Serialize)]
pub struct Told {
    pub outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<Notice>,
    /// Why nobody can tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

impl From<Waited> for Told {
    fn from(waited: Waited) -> Self {
        let (outcome, event, reason) = match waited {
            Waited::Came(notice) => (Outcome::Came, notice, None),
            Waited::Already => (Outcome::Already, None, None),
            Waited::TimedOut => (Outcome::TimedOut, None, None),
            Waited::Unknown(why) => (Outcome::Unknown, None, Some(why)),
        };
        Self {
            outcome,
            event,
            reason,
        }
    }
}

const NOT_YET: &str = "ohand cannot notice this yet";
const NO_SERVER: &str = "only agents and hooks of `ohand serve` are told about this";
const FOR_HOOKS: &str = "only hooks are told about this";
const MISSED: &str = "some events were missed";
/// The owner can also take control twice, without returning it in between.
const TOO_QUICK: &str = "control may have changed hands for a moment";
const UNREADABLE: &str = "ohand cannot read who has control";
const STOPPING: &str = "ohand is stopping";

/// Passes notices on. Whoever listens too slowly loses some, and never holds up
/// anyone else.
#[derive(Clone)]
pub struct Feed {
    rules: Rules,
    known: &'static [Kind],
    last: Arc<Mutex<u64>>,
    /// Until when a request of the owner waits. `None` where nobody can know.
    requests: Arc<Mutex<Option<Option<Instant>>>>,
    out: broadcast::Sender<Notice>,
    stop: CancellationToken,
}

impl Feed {
    /// `stop` ends all waiting. Nothing comes by itself without [`Feed::follow`].
    pub fn new(dir: &Path, stop: CancellationToken) -> Self {
        Self {
            rules: Rules::in_folder(dir.to_owned()),
            known: Kind::KNOWN,
            last: Arc::default(),
            requests: Arc::default(),
            out: broadcast::Sender::new(KEPT),
            stop,
        }
    }

    /// For whoever tells about lost connections with [`Feed::tell`].
    pub fn that_notices_a_loss(self) -> Self {
        Self {
            known: Kind::KNOWN_TO_THE_SERVER,
            ..self
        }
    }

    /// As if the control module told about everything.
    #[cfg(test)]
    pub fn that_knows_all(self) -> Self {
        Self {
            known: &Kind::ALL,
            ..self
        }
    }

    pub fn listen(&self) -> broadcast::Receiver<Notice> {
        self.out.subscribe()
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
        self.tell_after(kind, None);
    }

    fn tell_after(&self, kind: Kind, takes: Option<u64>) {
        // Held while sending, so that they come out in the order of their numbers.
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        *last += 1;
        // Without listeners nobody needs it.
        let _ = self.out.send(Notice {
            v: 1,
            seq: *last,
            at: OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .unwrap_or_default(),
            kind,
            takes,
        });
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
                    .for_each(|kind| self.tell_after(*kind, Some(now.0)));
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
    fn is_so(&self, kind: Kind) -> Result<Option<(bool, u64)>, Waited> {
        let awaited = match kind {
            Kind::Taken => true,
            Kind::Returned => false,
            Kind::Asked => {
                let waits = self.has_request().ok_or(Waited::Unknown(NO_SERVER))?;
                return Ok(Some((waits, 0)));
            }
            Kind::AppChanged | Kind::ScreenState | Kind::Lost | Kind::Invited | Kind::Reused => {
                return Ok(None);
            }
        };
        match self.rules.takes() {
            Ok((takes, taken)) => Ok(Some((taken == awaited, takes))),
            Err(_) => Err(Waited::Unknown(UNREADABLE)),
        }
    }

    pub async fn wait(&self, kind: Kind, at_most: Duration) -> Waited {
        if kind.is_for_hooks() {
            return Waited::Unknown(FOR_HOOKS);
        }
        if !self.known.contains(&kind) {
            return Waited::Unknown(NOT_YET);
        }
        // Before looking, so that nothing gets lost in between.
        let mut notices = self.listen();
        let before = match self.is_so(kind) {
            Ok(Some((true, _))) => return Waited::Already,
            Err(unknown) => return unknown,
            Ok(before) => before,
        };
        // Known from its own look. Nothing that comes later can change that.
        let is_seen = AtomicBool::new(false);
        let is_old = |notice: &Notice| before.is_some_and(|(_, takes)| notice.is_older_than(takes));
        let come = async {
            loop {
                match notices.recv().await {
                    Ok(notice) if is_old(&notice) => {}
                    Ok(notice) if notice.kind == kind => return Waited::Came(Some(notice)),
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => return Waited::Unknown(MISSED),
                    Err(RecvError::Closed) => return Waited::Unknown(STOPPING),
                }
            }
        };
        let is_so = async {
            loop {
                sleep(LOOK_AGAIN).await;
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
                Err(unknown) => unknown,
                Ok(now) if now != before => Waited::Unknown(TOO_QUICK),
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
        assert_eq!((notice.kind, notice.seq), (Kind::Taken, 1));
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
        assert_eq!((notice.kind, notice.seq), (Kind::Taken, 1));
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
                seq: 1,
                at: String::new(),
                kind,
                takes: Some(takes),
            };
            assert_eq!(notice.is_older_than(seen), is_older, "{kind:?} {takes}");
        }
    }

    #[tokio::test]
    async fn never_takes_silence_for_an_answer_when_it_cannot_tell() {
        let store = temporary();
        let feed = feed(&store);
        for kind in [Kind::AppChanged, Kind::Lost] {
            assert_eq!(feed.wait(kind, LONG).await, Waited::Unknown(NOT_YET));
        }
        let server = feed.clone().that_notices_a_loss();
        assert_eq!(server.wait(Kind::Lost, SHORT).await, Waited::TimedOut);
        let app = server.wait(Kind::AppChanged, LONG).await;
        assert_eq!(app, Waited::Unknown(NOT_YET));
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
}
