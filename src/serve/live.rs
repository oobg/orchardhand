//! What happens on one iPhone right now, for its owner to watch. Every desk has
//! its own. It is only in memory and holds the latest events.
//!
//! The events look like those of the control module, which knows nothing of
//! requests that never reached it. Typed text is not here, only its length.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use serde::Serialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::time::Instant;

use super::{
    access::Caller,
    desk::{Answer, Order, for_owner},
};
use crate::{
    cli::{
        answer::{self, Ending, Request},
        cause::Cause,
        reason::Code,
    },
    control::{App, Link, Outcome},
};

const KEPT: usize = 60;
/// How many kinds of refusals are kept.
const KEPT_REFUSALS: usize = 20;
/// How long to leave the iPhone alone after it did not say what its apps are
/// called. It gets longer each time.
const ASK_AGAIN: Duration = Duration::from_secs(30);
/// Then it is about a quarter of an hour.
const MOST_DOUBLED: u32 = 5;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    pub v: u32,
    /// Grows by one with every event.
    pub seq: u64,
    pub at: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// The number of the input.
    pub input: Option<u64>,
    /// The `seq` that the input had when it came. For several refusals the lowest.
    pub began: Option<u64>,
    /// How many inputs were refused like this one. Otherwise 1.
    pub times: u64,
    pub state: Option<&'static str>,
    /// The bundle ID of the app that was in front, or that was opened.
    pub app: Option<String>,
    pub point: Option<Place>,
    pub reason: Option<String>,
    /// Who asked for it. Any app can choose any name.
    pub agent: Option<String>,
    /// It was a command on this computer, and no agent.
    pub is_command: bool,
    /// How many characters were typed.
    pub length: Option<usize>,
    /// How many steps a batch has.
    pub steps: Option<usize>,
}

/// From 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    pub unit: &'static str,
}

/// The request that has its turn.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Working {
    pub agent: String,
    /// As in [`Event::is_command`].
    pub is_command: bool,
    /// `None` while it only looks.
    pub input: Option<u64>,
}

#[derive(Default)]
struct Inner {
    seq: u64,
    inputs: u64,
    /// The last event of every input that has not ended.
    open: BTreeMap<u64, Event>,
    /// What was carried out, at least in part, and who had control.
    events: VecDeque<Event>,
    /// Inputs of which nothing was sent. Apart from the others, so that an agent
    /// cannot push those out with requests that are refused.
    refused: Vec<Event>,
    /// The `seq` of the last change of who has control.
    changed: u64,
    working: Option<Working>,
    taken: Option<bool>,
    connected: Option<bool>,
    cause: Option<Cause>,
    names: Names,
}

/// What the installed apps are called. Asked for only once somebody watches.
#[derive(Default)]
struct Names {
    /// By bundle ID. `None` before the first answer.
    known: Option<BTreeMap<String, String>>,
    /// Apps in the events that the last list did not have.
    nameless: BTreeSet<String>,
    asking: Asking,
    /// When it asked last, and how often in a row there was no answer.
    ended: Option<Instant>,
    failures: u32,
}

#[derive(Default, PartialEq)]
enum Asking {
    #[default]
    No,
    Wanted,
    Asked,
}

impl Names {
    fn lacks(&self, id: &str) -> bool {
        let has = |known: &BTreeMap<_, _>| known.contains_key(id);
        !self.known.as_ref().is_some_and(has) && !self.nameless.contains(id)
    }

    fn may_ask(&self) -> bool {
        let doubled = self.failures.saturating_sub(1).min(MOST_DOUBLED);
        let pause = ASK_AGAIN * 2_u32.pow(doubled);
        self.asking == Asking::No && self.ended.is_none_or(|at| at.elapsed() >= pause)
    }
}

impl Inner {
    fn stamp(&mut self, event: &mut Event) {
        self.seq += 1;
        event.seq = self.seq;
        event.at = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_default();
    }

    /// Counted together with refusals of the same kind since control last changed.
    fn refuse(&mut self, mut event: Event) {
        self.stamp(&mut event);
        let is_like = |old: &Event| {
            old.seq > self.changed
                && (&old.agent, old.kind, &old.reason) == (&event.agent, event.kind, &event.reason)
        };
        if let Some(at) = self.refused.iter().position(is_like) {
            let old = self.refused.remove(at);
            event.times += old.times;
            event.began = event.began.min(old.began);
        } else if self.refused.len() == KEPT_REFUSALS {
            self.refused.remove(0);
        }
        self.refused.push(event);
    }

    /// The bundle IDs in all events.
    fn apps(&self) -> impl Iterator<Item = &String> {
        let ended = self.events.iter().chain(&self.refused);
        ended
            .chain(self.open.values())
            .filter_map(|event| event.app.as_ref())
    }

    fn send(&mut self, mut event: Event) {
        self.stamp(&mut event);
        if self.events.len() == KEPT {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }
}

fn event(kind: &'static str) -> Event {
    Event {
        v: 1,
        seq: 0,
        at: String::new(),
        kind,
        input: None,
        began: None,
        times: 1,
        state: None,
        app: None,
        point: None,
        reason: None,
        agent: None,
        is_command: false,
        length: None,
        steps: None,
    }
}

#[derive(Clone, Default)]
pub struct Live(Arc<Mutex<Inner>>);

impl Live {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The same as [`Self::queued`] for a command of the person at this computer, or for a
    /// login of an agent.
    pub fn command_queued(&self, request: &Request, name: &str, is_command: bool) -> Option<u64> {
        if !request.is_input() {
            return None;
        }
        let event = match request {
            // Not its name, which is on the screen.
            Request::TrySeven
            | Request::TapNamed { .. }
            | Request::TapSpot { .. }
            | Request::TapInside { .. }
            | Request::TapBeside { .. }
            | Request::Pick { .. } => event("input.tap"),
            Request::Tap { x, y, .. } => Event {
                point: Some(Place {
                    x: *x,
                    y: *y,
                    unit: "fraction",
                }),
                ..event("input.tap")
            },
            Request::Swipe { .. } | Request::SwipeRead { .. } | Request::Slide { .. } => {
                event("input.swipe")
            }
            Request::Key { .. } | Request::Go { .. } => event("input.key"),
            // Not the address.
            Request::Open { .. } | Request::Link { .. } | Request::Follow { .. } => {
                event("input.open")
            }
            Request::Type { text, .. } | Request::TypeRead { text, .. } => Event {
                length: Some(text.chars().count()),
                ..event("input.text")
            },
            // Not even how long it is.
            Request::Login { .. } => event("input.text"),
            Request::Batch { steps, .. } | Request::Taps { steps, .. } => Event {
                steps: Some(steps.len()),
                ..event("input.batch")
            },
            // Not which ones.
            Request::Keys { row, .. } => Event {
                steps: Some(row.presses.len()),
                ..event("input.batch")
            },
            Request::Apps
            | Request::CheckScreen
            | Request::Screen
            | Request::Focus { .. }
            | Request::GuideFocus { .. }
            | Request::Read { .. }
            | Request::Choices { .. }
            | Request::Check { .. }
            | Request::CheckRun { .. }
            | Request::CheckLogin { .. }
            | Request::Glance { .. }
            | Request::GuideSwitch { .. }
            | Request::TrackedSwitch { .. }
            | Request::Spot { .. } => event("input.other"),
        };
        Some(self.queue(
            Event {
                is_command,
                ..event
            },
            name,
        ))
    }

    /// A new input. `None` for a request that only looks.
    pub fn queued(&self, caller: &Caller, order: &Order) -> Option<u64> {
        let event = match order {
            Order::Status
            | Order::Screenshot
            | Order::Read { .. }
            | Order::Choices { .. }
            | Order::Check { .. }
            | Order::CheckOpen { .. }
            | Order::Draft => return None,
            Order::Tap { at, .. } => Event {
                point: Some(Place {
                    x: at.x(),
                    y: at.y(),
                    unit: "fraction",
                }),
                ..event("input.tap")
            },
            // Not its name, which is on the screen.
            Order::TapNamed { .. } | Order::Pick { .. } => event("input.tap"),
            Order::Scroll { .. } | Order::ScrollRead { .. } => event("input.scroll"),
            Order::Open { .. } => event("input.open"),
            Order::Type { text, .. } | Order::TypeRead { text, .. } => Event {
                length: Some(text.chars().count()),
                ..event("input.text")
            },
            Order::Batch { steps, .. } => Event {
                steps: Some(steps.len()),
                ..event("input.batch")
            },
        };
        Some(self.queue(event, &caller.app))
    }

    fn queue(&self, mut event: Event, name: &str) -> u64 {
        let mut inner = self.inner();
        inner.inputs += 1;
        let input = inner.inputs;
        event.input = Some(input);
        event.state = Some("queued");
        event.agent = Some(name.to_owned());
        inner.stamp(&mut event);
        event.began = Some(event.seq);
        inner.open.insert(input, event);
        input
    }

    pub fn command_ended(&self, input: Option<u64>, answer: &answer::Answer) {
        let mut inner = self.inner();
        let Some(mut event) = input.and_then(|input| inner.open.remove(&input)) else {
            return;
        };
        let state = match answer.outcome {
            Ending::Ok | Ending::Sent => "sent",
            Ending::Failed | Ending::NotSent => "not_sent",
            Ending::Unknown => "unknown",
            Ending::Partial => "partly_sent",
        };
        event.state = Some(state);
        event.app = answer.app.clone();
        // The message can quote the text, the name of an app or an address.
        event.reason = answer.reason.as_ref().map(|why| {
            let known = Code::ALL.iter().find(|known| known.as_str() == why.code);
            match known {
                Some(Code::TakenOver) | None => why.code.clone(),
                Some(known) => known.means().into(),
            }
        });
        match state {
            "not_sent" => inner.refuse(event),
            _ => inner.send(event),
        }
    }

    /// Where it goes, once that is known.
    pub fn aim(&self, input: Option<u64>, app: &str) {
        let mut inner = self.inner();
        if let Some(event) = input.and_then(|input| inner.open.get_mut(&input)) {
            event.app = Some(app.to_owned());
        }
    }

    pub fn ended(&self, input: Option<u64>, answer: &Answer) {
        let mut inner = self.inner();
        let Some(mut event) = input.and_then(|input| inner.open.remove(&input)) else {
            return;
        };
        let (outcome, why, taken_over) = match answer {
            Answer::Acted(acted) => (acted.outcome, acted.detail.as_ref(), acted.taken_over),
            Answer::Batch(batch) => {
                let stopped = batch.stopped.as_ref().map(|stopped| &stopped.why);
                let why = stopped.or(batch.detail.as_ref());
                (batch.outcome, why, batch.taken_over)
            }
            Answer::Failed(why) => (Outcome::NotSent, Some(why), false),
            Answer::Status(..) | Answer::View(_) | Answer::Text(_) => return,
            Answer::Checked(_) | Answer::Drafted(_) => return,
        };
        let is_cut = match answer {
            Answer::Batch(batch) => batch.stopped.is_some(),
            Answer::Acted(acted) => acted.is_partial,
            _ => false,
        };
        event.state = Some(match outcome {
            Outcome::Sent if is_cut => "partly_sent",
            Outcome::Sent => "sent",
            Outcome::NotSent => "not_sent",
            Outcome::Unknown => "unknown",
        });
        event.reason = if taken_over {
            Some("taken_over".into())
        } else {
            why.map(|why| for_owner(why))
        };
        match outcome {
            Outcome::NotSent => inner.refuse(event),
            _ => inner.send(event),
        }
    }

    pub fn work(&self, working: Option<Working>) {
        self.inner().working = working;
    }

    /// Who has control. Only a change is an event.
    pub fn control(&self, taken: bool) {
        let mut inner = self.inner();
        let before = inner.taken.replace(taken);
        if before.is_some_and(|before| before != taken) {
            inner.send(event(if taken {
                "control.taken"
            } else {
                "control.returned"
            }));
            inner.changed = inner.seq;
        }
    }

    /// Whether the iPhone can be reached. `None` before anyone tried.
    pub fn linked(&self, link: Option<&Link>) {
        let mut inner = self.inner();
        inner.connected = link.map(|link| matches!(link, Link::Up | Link::Quiet));
        inner.cause = match link {
            None | Some(Link::Up | Link::Quiet) => None,
            Some(Link::Down { error, .. }) => Some(Cause::of(error)),
            Some(Link::Preparing(_)) => Some(Cause::Preparing),
            // It tries again and again, and the reason should not come and go.
            Some(Link::Connecting) => inner.cause.or(Some(Cause::Connecting)),
        };
    }

    /// Why the iPhone cannot be reached.
    pub fn cause(&self) -> Option<Cause> {
        self.inner().cause
    }

    pub fn working(&self) -> Option<Working> {
        self.inner().working.clone()
    }

    pub fn is_connected(&self) -> Option<bool> {
        self.inner().connected
    }

    /// Somebody would like to see names.
    pub fn want_names(&self) {
        let mut inner = self.inner();
        let names = &inner.names;
        if names.may_ask() && (names.known.is_none() || inner.apps().any(|id| names.lacks(id))) {
            inner.names.asking = Asking::Wanted;
        }
    }

    /// Whether to ask the iPhone for the names now. True only once.
    pub fn should_ask_names(&self) -> bool {
        let mut inner = self.inner();
        let wanted = inner.names.asking == Asking::Wanted;
        if wanted {
            inner.names.asking = Asking::Asked;
        }
        wanted
    }

    /// The iPhone's answer, or `None` if it did not give one.
    pub fn name_apps(&self, apps: Option<Vec<App>>) {
        let mut inner = self.inner();
        inner.names.asking = Asking::No;
        inner.names.ended = Some(Instant::now());
        let Some(apps) = apps else {
            inner.names.failures = inner.names.failures.saturating_add(1);
            return;
        };
        let names: BTreeMap<_, _> = apps
            .into_iter()
            .map(|app| (app.bundle_id, app.name))
            .collect();
        let nameless = inner.apps().filter(|id| !names.contains_key(*id)).cloned();
        let nameless = nameless.collect();
        inner.names = Names {
            known: Some(names),
            nameless,
            failures: 0,
            ..std::mem::take(&mut inner.names)
        };
    }

    /// The names of the apps in these events and of this one, by bundle ID.
    pub fn names(&self, events: &[Event], app: Option<&str>) -> BTreeMap<String, String> {
        let inner = self.inner();
        let Some(names) = &inner.names.known else {
            return BTreeMap::new();
        };
        let ids = events.iter().filter_map(|event| event.app.as_deref());
        ids.chain(app)
            .filter_map(|id| Some((id.to_owned(), names.get(id)?.clone())))
            .collect()
    }

    /// The latest ones, oldest first.
    pub fn events(&self) -> Vec<Event> {
        let inner = self.inner();
        let ended = inner.events.iter().chain(&inner.refused);
        let mut all: Vec<_> = ended.chain(inner.open.values()).cloned().collect();
        all.sort_by_key(|event| event.seq);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_stays_while_it_tries_again() {
        let live = Live::default();
        let down = |error: &str| Link::Down {
            error: error.into(),
            failures: 1,
            retry_in: Duration::ZERO,
        };
        let told = |link: Link| {
            live.linked(Some(&link));
            (live.is_connected(), live.cause())
        };
        assert_eq!(
            told(Link::Connecting),
            (Some(false), Some(Cause::Connecting))
        );
        let refused = (Some(false), Some(Cause::Refused));
        assert_eq!(
            told(down("connecting to port 1: connection refused")),
            refused
        );
        assert_eq!(told(Link::Connecting), refused);
        assert_eq!(told(Link::Up), (Some(true), None));
        assert_eq!(told(Link::Quiet), (Some(true), None));
        live.linked(None);
        assert_eq!((live.is_connected(), live.cause()), (None, None));
    }
}
