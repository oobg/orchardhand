//! What happens to each input, as it happens.
//!
//! [`Control::events`](super::Control::events) hands these out, and every
//! interface passes on the same object. More kinds will follow, so readers skip a
//! `type` they do not know.

use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Serialize, Serializer};
use tokio::{sync::broadcast, time::Instant};

use super::{Expect, Outcome, Report};
use crate::phone::Point;

/// The version of the object. It changes when a field changes its meaning.
pub const VERSION: u32 = 1;
/// How many events wait for a subscriber who reads slowly. Older ones are dropped.
const KEPT: usize = 256;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[non_exhaustive]
pub struct Event {
    pub v: u32,
    /// Grows by one, so a gap shows that events were missed.
    pub seq: u64,
    #[serde(serialize_with = "as_text")]
    pub at: SystemTime,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// The same for all events of one input, and [`Report::input`] names it.
    pub input: Option<u64>,
    pub state: Option<State>,
    /// The bundle ID of the first app the input is for, or `home`.
    pub app: Option<String>,
    /// `None` until it is known where the element is.
    pub point: Option<Place>,
    /// Since the finger was lifted.
    pub since_ms: Option<u64>,
    /// What showed the change.
    pub evidence: Option<Evidence>,
    pub reason: Option<String>,
    /// The names of the unfinished features that a whole command used.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub enum Kind {
    #[serde(rename = "input.tap")]
    Tap,
    /// All steps of a batch together. A tap in it only gets as far as `sent`,
    /// because a change cannot be told apart from that of the tap before.
    #[serde(rename = "input.batch")]
    Batch,
    /// The owner uses the iPhone now. It comes before the end of the inputs that
    /// this stopped, and has neither `input` nor `state`.
    #[serde(rename = "control.taken")]
    Taken,
    #[serde(rename = "control.returned")]
    Returned,
    /// The connection to the iPhone was lost or stopped answering. `reason` says
    /// which. There is no `state`.
    #[serde(rename = "control.lost")]
    Lost,
    /// Something else came to the front while an input went out, and the rest of
    /// that input is held back. It never says what came. `input` is there when the
    /// input has events of its own.
    #[serde(rename = "app.changed")]
    AppChanged,
    /// A whole command of `ohand` that sends something, such as a tap, typed text or
    /// several steps. These have no `input`, `state` or `app`, and `reason` is the
    /// code that the command gets.
    #[serde(rename = "command.started")]
    CommandStarted,
    #[serde(rename = "command.done")]
    CommandDone,
    /// The owner's rules or the locked iPhone were in the way. Also for commands that
    /// only look.
    #[serde(rename = "command.refused")]
    CommandRefused,
    #[serde(rename = "command.failed")]
    CommandFailed,
    /// The first steps went out, and the rest was not sent.
    #[serde(rename = "command.partial")]
    CommandPartial,
    /// Nobody knows if it arrived.
    #[serde(rename = "command.unclear")]
    CommandUnclear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum State {
    /// Accepted. Nothing has gone out.
    Queued,
    /// Touching and lifting went out. This does not mean that the app took it,
    /// because an iPhone never confirms an input.
    Sent,
    /// A still screen changed after the touch, too late for an earlier tap and too
    /// early for a later one. Something other than a tap may have changed it.
    Seen,
    /// The screen was still, was watched, and did not change in time. The tap may
    /// still have worked. An input nobody could judge stays at `sent`.
    NoChange,
    /// Nothing went out, so trying again is safe.
    NotSent,
    /// Nobody knows if it arrived. Look at the screen instead of repeating it.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Evidence {
    /// The screen stream that is open for input anyway.
    Stream,
}

/// A position on screen.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    pub unit: Unit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Unit {
    /// From 0 to 1, like [`Point`].
    Fraction,
}

impl From<Point> for Place {
    fn from(point: Point) -> Self {
        Self {
            x: point.x(),
            y: point.y(),
            unit: Unit::Fraction,
        }
    }
}

/// RFC 3339 in UTC with milliseconds.
fn as_text<S: Serializer>(at: &SystemTime, out: S) -> Result<S::Ok, S::Error> {
    out.serialize_str(&text_of(*at))
}

fn text_of(at: SystemTime) -> String {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let (days, seconds) = (since.as_secs() / 86_400, since.as_secs() % 86_400);
    let (mut year, mut day) = (1970, days);
    let is_leap = |y: u64| (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400);
    loop {
        let length = if is_leap(year) { 366 } else { 365 };
        if day < length {
            break;
        }
        day -= length;
        year += 1;
    }
    let february = if is_leap(year) { 29 } else { 28 };
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if day < length {
            break;
        }
        day -= length;
        month += 1;
    }
    format!(
        "{year:04}-{month:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        day + 1,
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        since.subsec_millis()
    )
}

/// Everything that happens from the moment of subscribing.
pub struct Events(broadcast::Receiver<Event>);

impl Events {
    /// The next event. When this reads too slowly, the oldest ones are left out,
    /// and [`Event::seq`] shows it. `None` once control has ended.
    pub async fn next(&mut self) -> Option<Event> {
        loop {
            match self.0.recv().await {
                Ok(event) => return Some(event),
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

/// Numbers the events and passes them on.
pub(super) struct Hub {
    /// The last event and the last input. Held while sending, so that events come
    /// out in the order of their numbers.
    last: Mutex<(u64, u64)>,
    out: broadcast::Sender<Event>,
}

impl Hub {
    pub fn new() -> Self {
        Self {
            last: Mutex::default(),
            out: broadcast::Sender::new(KEPT),
        }
    }

    pub fn subscribe(&self) -> Events {
        Events(self.out.subscribe())
    }

    /// Something that is not about one input.
    pub fn tell(&self, kind: Kind, reason: Option<String>) {
        self.tell_all(kind, None, reason, Vec::new());
    }

    /// The end of a whole command.
    pub fn tell_end(&self, kind: Kind, reason: Option<String>, labs: Vec<String>) {
        self.tell_all(kind, None, reason, labs);
    }

    /// Something that happened to an input, unless that has no events.
    pub fn tell_about(&self, kind: Kind, input: Option<u64>) {
        self.tell_all(kind, input, None, Vec::new());
    }

    fn tell_all(&self, kind: Kind, input: Option<u64>, reason: Option<String>, labs: Vec<String>) {
        self.send(Event {
            v: VERSION,
            seq: 0,
            at: UNIX_EPOCH,
            kind,
            input,
            state: None,
            app: None,
            point: None,
            since_ms: None,
            evidence: None,
            reason,
            labs,
        });
    }

    fn next_input(&self) -> u64 {
        let mut last = lock(&self.last);
        last.1 += 1;
        last.1
    }

    fn send(&self, mut event: Event) {
        let mut last = lock(&self.last);
        last.0 += 1;
        event.seq = last.0;
        event.at = SystemTime::now();
        // Without subscribers nobody needs it.
        let _ = self.out.send(event);
    }
}

/// Nothing here can be left half done by a panic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Follows one input and reports every state once, in order. Dropping it reports
/// how it ended if nobody has.
pub(super) struct Track {
    hub: Arc<Hub>,
    kind: Kind,
    pub input: u64,
    // Mark a batch without waiting for its event lock at dispatch.
    begun: AtomicBool,
    now: Mutex<Now>,
}

struct Now {
    state: State,
    sent: Option<Instant>,
    app: Option<String>,
    point: Option<Place>,
}

impl Track {
    pub fn queue(
        hub: &Arc<Hub>,
        kind: Kind,
        expect: Option<&Expect>,
        point: Option<Point>,
    ) -> Arc<Self> {
        let track = Self {
            hub: hub.clone(),
            kind,
            input: hub.next_input(),
            begun: AtomicBool::new(false),
            now: Mutex::new(Now {
                state: State::Queued,
                sent: None,
                app: expect.map(name_of),
                point: point.map(Place::from),
            }),
        };
        track.send(&lock(&track.now), None, None);
        Arc::new(track)
    }

    pub fn mark_begun(&self) {
        self.begun.store(true, Ordering::Release);
    }

    /// The touch is about to go out, there and for this app.
    pub fn begin(&self, expect: Option<&Expect>, point: Option<Point>) {
        let mut now = lock(&self.now);
        self.mark_begun();
        now.app = expect.map(name_of).or(now.app.take());
        now.point = point.map(Place::from);
    }

    /// The finger was lifted at `up`. The reason is for a batch that ended early.
    pub fn sent(&self, up: Instant, reason: Option<String>) {
        lock(&self.now).sent = Some(up);
        self.change(State::Sent, None, reason);
    }

    pub fn seen(&self, evidence: Evidence) {
        self.change(State::Seen, Some(evidence), None);
    }

    pub fn no_change(&self) {
        self.change(State::NoChange, None, None);
    }

    pub fn unknown(&self, reason: Option<String>) {
        self.change(State::Unknown, None, reason);
    }

    /// The request is over. One that was sent goes on until the screen was watched.
    pub fn ended(&self, report: &Report) {
        let reason = report.reason.as_ref().map(ToString::to_string);
        match report.outcome {
            Outcome::Sent => {}
            Outcome::NotSent => self.change(State::NotSent, None, reason),
            Outcome::Unknown => self.unknown(reason),
        }
    }

    pub fn state(&self) -> State {
        lock(&self.now).state
    }

    /// Only forward. A change on screen settles an input, but a missing one does
    /// not: the connection may turn out to be gone.
    fn change(&self, to: State, evidence: Option<Evidence>, reason: Option<String>) {
        let mut now = lock(&self.now);
        let fits = match now.state {
            State::Queued => matches!(to, State::Sent | State::NotSent | State::Unknown),
            State::Sent => matches!(to, State::Seen | State::NoChange | State::Unknown),
            State::NoChange => to == State::Unknown,
            State::Seen | State::NotSent | State::Unknown => false,
        };
        if fits {
            now.state = to;
            self.send(&now, evidence, reason);
        }
    }

    fn send(&self, now: &Now, evidence: Option<Evidence>, reason: Option<String>) {
        let since = now.sent.map(|sent| sent.elapsed());
        self.hub.send(Event {
            v: VERSION,
            seq: 0,
            at: UNIX_EPOCH,
            kind: self.kind,
            input: Some(self.input),
            state: Some(now.state),
            app: now.app.clone(),
            point: now.point,
            since_ms: since.as_ref().map(Duration::as_millis).map(|ms| ms as u64),
            evidence,
            reason,
            labs: Vec::new(),
        });
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        let begun = *self.begun.get_mut();
        if begun {
            // Changes nothing when the end is already known.
            if self.state() == State::Queued {
                self.unknown(Some("the request broke off".into()));
            }
        } else {
            let reason = "the request ended before its turn";
            self.change(State::NotSent, None, Some(reason.into()));
        }
    }
}

fn name_of(expect: &Expect) -> String {
    match expect {
        Expect::App(app) => app.clone(),
        Expect::Home => "home".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_written_like_everywhere_else() {
        for (ms, text) in [
            (0, "1970-01-01T00:00:00.000Z"),
            (951_782_400_000, "2000-02-29T00:00:00.000Z"),
            (1_767_225_599_999, "2025-12-31T23:59:59.999Z"),
            (4_107_542_400_000, "2100-03-01T00:00:00.000Z"),
        ] {
            assert_eq!(text_of(UNIX_EPOCH + Duration::from_millis(ms)), text);
        }
    }

    #[test]
    fn the_object_has_the_agreed_shape() {
        let event = Event {
            v: VERSION,
            seq: 42,
            at: UNIX_EPOCH,
            kind: Kind::Tap,
            input: Some(7),
            state: Some(State::NoChange),
            app: Some("com.apple.calculator".into()),
            point: Some(Place {
                x: 0.5,
                y: 0.25,
                unit: Unit::Fraction,
            }),
            since_ms: Some(180),
            evidence: Some(Evidence::Stream),
            reason: None,
            labs: Vec::new(),
        };
        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"v":1,"seq":42,"at":"1970-01-01T00:00:00.000Z","type":"input.tap","input":7,"state":"no_change","app":"com.apple.calculator","point":{"x":0.5,"y":0.25,"unit":"fraction"},"since_ms":180,"evidence":"stream","reason":null}"#
        );
    }
}
