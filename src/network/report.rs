//! What was seen, as text for listening and as JSON. Nothing here holds a secret.

use std::fmt::{self, Write};

use serde::{Deserialize, Serialize};

use super::{Tab, Tap};
use crate::check::visible_json;

/// The version of the JSON. It changes when a field changes its meaning.
pub const VERSION: u32 = 1;
pub const FORMAT: &str = "ohand.net";
/// From here on a request counts as slow, in milliseconds.
pub const SLOW: u64 = 1000;
/// Smaller answers are not told apart, in bytes.
const SMALL: u64 = 1000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    #[serde(skip_deserializing, default = "format_name")]
    pub(super) format: &'static str,
    pub(super) version: u32,
    pub tab: Tab,
    pub seconds: f64,
    /// When listening began, in milliseconds since 1970.
    #[serde(default)]
    pub started: Option<u64>,
    pub ended: Ended,
    /// Whether any network event arrived. Without one, nothing is known.
    pub heard: bool,
    /// In the order in which they were sent.
    pub requests: Vec<Request>,
    /// Those that `ohand` made in Safari meanwhile. Nobody knows about others.
    #[serde(default)]
    pub taps: Vec<Tap>,
    /// `None` when they were not asked for or did not come.
    pub cookies: Option<Vec<Cookie>>,
    pub counts: Counts,
    /// What may be missing.
    pub notes: Vec<String>,
    /// Names in the messages of the iPhone that the specification does not have.
    pub unfamiliar: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    TimeOver,
    Stopped,
    ConnectionLost,
    SafariClosed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// Requests over the limit.
    pub not_kept: usize,
    /// Answers to requests that began before anyone listened.
    pub unknown: usize,
    /// Messages that were too large.
    pub too_large: usize,
    pub unreadable: usize,
    pub web_socket_messages: usize,
    /// How often the tab moved to another process of Safari.
    pub moved: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Whose values are in it, for the hider.
    #[serde(skip)]
    pub(super) site: String,
    /// When what led to it was sent: for a redirect, the first request.
    #[serde(skip)]
    pub(super) cause_ms: Option<u64>,
    pub number: usize,
    /// When it was heard of, since listening began.
    #[serde(default)]
    pub at_ms: Option<u64>,
    /// The number of the tap right before it. It may have another cause.
    #[serde(default)]
    pub after_tap: Option<usize>,
    pub method: Option<String>,
    pub address: String,
    pub kind: Option<String>,
    pub state: State,
    pub status: Option<u16>,
    /// Why it failed.
    pub reason: Option<String>,
    pub ms: Option<u64>,
    /// How much arrived, without the headers. `None` also when it is small.
    pub bytes: Option<u64>,
    /// Less than 1 KB arrived. The exact size of a short answer, which may be only
    /// a token, would tell too much.
    pub under_1_kb: bool,
    /// How large the body is without compression. `None` also when it is small.
    pub body_bytes: Option<u64>,
    /// Such as `network` or `disk-cache`.
    pub source: Option<String>,
    pub mime: Option<String>,
    pub request_headers: Vec<Header>,
    pub response_headers: Vec<Header>,
    /// Only when bodies were asked for.
    pub request_body: Option<Body>,
    pub response_body: Option<Body>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Finished,
    Redirected,
    Failed,
    Cancelled,
    /// The page was left first.
    Left,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Body {
    /// Names and kinds of values, never the values.
    pub fields: Vec<String>,
    /// Why there are no fields.
    pub missing: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: Option<String>,
    pub path: Option<String>,
    /// `None` when it ends with the session or the iPhone did not say.
    pub expires: Option<String>,
    pub session: Option<bool>,
    pub http_only: Option<bool>,
    pub secure: Option<bool>,
    pub same_site: Option<String>,
}

impl Request {
    pub(super) fn new(number: usize) -> Self {
        Self {
            site: String::new(),
            cause_ms: None,
            number,
            at_ms: None,
            after_tap: None,
            method: None,
            address: String::new(),
            kind: None,
            state: State::Running,
            status: None,
            reason: None,
            ms: None,
            bytes: None,
            under_1_kb: false,
            body_bytes: None,
            source: None,
            mime: None,
            request_headers: Vec::new(),
            response_headers: Vec::new(),
            request_body: None,
            response_body: None,
        }
    }

    /// Forgets exact sizes that are small.
    pub(super) fn round(&mut self) {
        self.under_1_kb = self.bytes.is_some_and(|n| n < SMALL);
        for size in [&mut self.bytes, &mut self.body_bytes] {
            *size = size.filter(|n| *n >= SMALL);
        }
    }

    /// A page that cancels a request itself usually means to.
    pub fn has_failed(&self) -> bool {
        self.state == State::Failed || self.status.is_some_and(|status| status >= 400)
    }

    pub fn is_slow(&self) -> bool {
        self.ms.is_some_and(|ms| ms >= SLOW)
    }
}

impl Request {
    /// The method and the address without its query, such as `POST shop.example/api/cart`.
    pub(super) fn name(&self) -> String {
        // A recording read from a file did not pass through the live log.
        let method = self
            .method
            .as_deref()
            .and_then(super::log::word)
            .map(|method| format!("{method} "));
        let address = self.address.split(['?', '#']).next().unwrap_or_default();
        let address = address.strip_prefix("https://").unwrap_or(address);
        method.unwrap_or_default() + &brief(address)
    }

    /// How it ended, in a few words each.
    pub(super) fn result(&self) -> Vec<String> {
        let mut parts = Vec::new();
        if let Some(status) = self.status {
            parts.push(match meaning(status) {
                "" => status.to_string(),
                meaning => format!("{status} {meaning}"),
            });
        }
        let state = match self.state {
            State::Finished if self.status.is_some() => None,
            State::Finished => Some("finished"),
            State::Running => Some("not finished yet"),
            State::Redirected => Some("sent on to another address"),
            State::Failed => Some("failed"),
            State::Cancelled => Some("cancelled"),
            State::Left => Some("the page was left before it finished"),
        };
        parts.extend(state.map(String::from));
        parts
    }

    pub(super) fn size(&self) -> Option<String> {
        let small = self.under_1_kb.then(|| "under 1 KB".into());
        self.bytes.map(size).or(small)
    }

    fn origin(&self) -> Option<&'static str> {
        match self.source.as_deref() {
            Some("memory-cache" | "disk-cache") => Some("from the cache"),
            Some("service-worker") => Some("from a service worker"),
            _ => None,
        }
    }

    /// Everything about it, one thing per line. `count` is how many requests there
    /// are.
    pub fn details(&self, count: usize) -> String {
        let mut out = format!("Request {} of {count}.\n", self.number);
        let mut line = |name: &str, text: String| {
            let _ = writeln!(out, "{name}: {text}");
        };
        let method = self.method.as_deref().unwrap_or("Not known");
        line("Method", method.into());
        line("Address", self.address.clone());
        line("Result", self.result().join(", "));
        if let Some(reason) = &self.reason {
            line("Reason", reason.clone());
        }
        let slow = if self.is_slow() { ", slow" } else { "" };
        let ms = self.ms.map(|ms| time(ms) + slow);
        line("Time", ms.unwrap_or_else(|| "not known".into()));
        if let Some(tap) = self.after_tap {
            line("After", format!("tap {tap}"));
        }
        let origin = self.origin().map(String::from);
        let size: Vec<_> = self.size().into_iter().chain(origin).collect();
        if !size.is_empty() {
            line("Received", size.join(", "));
        }
        let kind: Vec<_> = [&self.kind, &self.mime].into_iter().flatten().collect();
        if let [first, rest @ ..] = &kind[..] {
            let rest = rest.iter().map(|kind| format!(", {kind}"));
            line("Kind", format!("{first}{}", rest.collect::<String>()));
        }
        for (which, headers) in [
            ("Sent", &self.request_headers),
            ("Received", &self.response_headers),
        ] {
            let _ = writeln!(out, "{which} headers: {}.", headers.len());
            for header in headers {
                let _ = writeln!(out, "{}: {}", header.name, header.value);
            }
        }
        for (which, body) in [
            ("Sent body", &self.request_body),
            ("Received body", &self.response_body),
        ] {
            let _ = match body {
                None => writeln!(out, "{which}: not read. Listen again with --body."),
                Some(Body {
                    missing: Some(why), ..
                }) => writeln!(out, "{which}: not shown, {why}."),
                Some(body) => writeln!(out, "{which}:\n{}", body.fields.join("\n")),
            };
        }
        out
    }
}

/// One line for listening. The whole address is only in [`Request::details`].
impl fmt::Display for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}. {}: ", self.number, self.name())?;
        let mut parts = self.result();
        parts.extend(self.reason.as_deref().map(brief));
        parts.extend(self.ms.map(time));
        parts.extend(self.size());
        parts.extend(self.origin().map(String::from));
        write!(f, "{}.", parts.join(", "))
    }
}

/// Without the numbers and lengths of hidden values.
pub(super) fn brief(text: &str) -> String {
    let mut parts = text.split("[hidden");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str("[hidden]");
        out.push_str(part.split_once(']').map_or("", |(_, rest)| rest));
    }
    out
}

impl fmt::Display for Cookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, self.value)?;
        if let Some(domain) = &self.domain {
            write!(f, ", for {domain}")?;
        }
        if let Some(path) = &self.path {
            write!(f, "{path}")?;
        }
        for (name, is_set) in [("Secure", self.secure), ("HttpOnly", self.http_only)] {
            match is_set {
                Some(true) => write!(f, ", {name}")?,
                Some(false) => write!(f, ", not {name}")?,
                None => write!(f, ", {name} not known")?,
            }
        }
        match &self.same_site {
            Some(same_site) => write!(f, ", SameSite {same_site}")?,
            None => f.write_str(", SameSite not known")?,
        }
        match (&self.expires, self.session) {
            (Some(expires), _) => write!(f, ", expires {expires}."),
            (None, Some(true)) => f.write_str(", ends with the session."),
            _ => f.write_str(", expiry not known."),
        }
    }
}

impl Report {
    /// How many requests there were, and how it ended.
    pub(super) fn summary(&self) -> String {
        let mut out = String::new();
        let count = |of: &dyn Fn(&Request) -> bool| self.requests.iter().filter(|r| of(r)).count();
        let _ = write!(
            out,
            "Tab \"{}\", {:.0} seconds. ",
            self.tab.title, self.seconds
        );
        if !self.heard {
            // Not the same as "no requests".
            let _ = writeln!(
                out,
                "No network events received. This does not mean that there were no requests. \
                 Load the page again on the iPhone while this listens."
            );
        } else {
            let one = if self.requests.len() == 1 { "" } else { "s" };
            let slowest = self.requests.iter().filter_map(|r| r.ms).max();
            let slowest = slowest.map(|ms| format!(" The slowest took {}.", time(ms)));
            let slowest = slowest.unwrap_or_default();
            let _ = writeln!(
                out,
                "{} request{one}: {} failed, {} more slow, {} not finished.{slowest}",
                self.requests.len(),
                count(&Request::has_failed),
                count(&|r| r.is_slow() && !r.has_failed()),
                count(&|r| r.state == State::Running),
            );
        }
        match self.ended {
            Ended::TimeOver => {}
            Ended::Stopped => out.push_str("Stopped early.\n"),
            Ended::ConnectionLost => {
                out.push_str("The connection was lost, so the end is missing.\n")
            }
            Ended::SafariClosed => out.push_str("Safari was closed, so the end is missing.\n"),
        }
        out
    }

    /// One thing per line, what went wrong first.
    pub fn plain(&self) -> String {
        let mut out = self.summary();
        if !self.taps.is_empty() {
            let _ = writeln!(out, "Taps by ohand: {}.", self.taps.len());
            for tap in &self.taps {
                let _ = writeln!(out, "{}", self.about(tap));
            }
        }
        let all: Vec<_> = self.requests.iter().collect();
        list(&mut out, &all, |_| None);
        let has_body = |r: &&Request| r.request_body.is_some() || r.response_body.is_some();
        let read = self.requests.iter().filter(has_body);
        let read: Vec<_> = read.map(|r| r.number.to_string()).collect();
        if !read.is_empty() {
            let _ = writeln!(out, "With a body in the details: {}.", read.join(", "));
        }
        if let Some(cookies) = &self.cookies {
            let _ = writeln!(out, "Cookies: {}.", cookies.len());
            for cookie in cookies {
                let _ = writeln!(out, "{cookie}");
            }
        }
        for note in &self.notes {
            let _ = writeln!(out, "Note: {note}");
        }
        if !self.unfamiliar.is_empty() {
            let _ = writeln!(
                out,
                "Names that are not known: {}.",
                self.unfamiliar.join(", ")
            );
        }
        out
    }

    /// One line about what came after this tap.
    pub(super) fn about(&self, tap: &Tap) -> String {
        let requests = self.requests_after(tap);
        let failed = requests.iter().filter(|r| r.has_failed()).count();
        let after = match requests.len() {
            0 => "no requests".into(),
            1 if failed == 1 => "1 request, and it failed".into(),
            1 => "1 request".into(),
            n => format!("{n} requests, {failed} failed"),
        };
        let when = time(tap.at_ms);
        format!("{}, {when} after listening began: {after}.", tap.title())
    }

    /// What was called after this tap.
    pub fn after_tap(&self, tap: &Tap) -> String {
        let mut out = self.about(tap) + "\n";
        list(&mut out, &self.requests_after(tap), |r| tap.gap(r));
        out
    }

    pub fn json(&self) -> String {
        visible_json(self)
    }
}

/// Each one only once, what went wrong first. The numbers tell the order. `more` is said
/// after a request.
fn list(out: &mut String, requests: &[&Request], more: impl Fn(&Request) -> Option<String>) {
    let mut heard = false;
    for (title, belongs) in [
        ("Failed", Request::has_failed as fn(&Request) -> bool),
        ("Slow, 1 second or more", |r| r.is_slow() && !r.has_failed()),
        ("in order", |r| !r.is_slow() && !r.has_failed()),
    ] {
        let mut requests = requests.iter().filter(|r| belongs(r)).peekable();
        if requests.peek().is_none() {
            continue;
        }
        let _ = match (title, heard) {
            ("in order", true) => writeln!(out, "The others, in order:"),
            ("in order", false) => writeln!(out, "All, in order:"),
            _ => writeln!(out, "{title}:"),
        };
        heard = true;
        for request in requests {
            let more = more(request).map(|more| format!(" {more}"));
            let _ = writeln!(out, "{request}{}", more.unwrap_or_default());
        }
    }
}

fn format_name() -> &'static str {
    FORMAT
}

pub(super) fn time(ms: u64) -> String {
    if ms < SLOW {
        format!("{ms} milliseconds")
    } else {
        format!("{:.1} seconds", ms as f64 / 1000.0)
    }
}

fn size(bytes: u64) -> String {
    if bytes < 1_000_000 {
        format!("{:.1} KB", bytes as f64 / 1e3)
    } else {
        format!("{:.1} MB", bytes as f64 / 1e6)
    }
}

/// The server sends words too, but those can say anything.
fn meaning(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "created",
        202 => "accepted",
        204 => "no content",
        206 => "part of it",
        301 | 308 => "moved for good",
        302 | 303 | 307 => "moved for now",
        304 => "not changed",
        400 => "bad request",
        401 => "not signed in",
        403 => "not allowed",
        404 => "not found",
        405 => "method not allowed",
        408 => "took too long",
        409 => "conflict",
        410 => "gone",
        413 => "too large",
        415 => "wrong type",
        422 => "not valid",
        429 => "too many requests",
        500 => "server error",
        501 => "not supported by the server",
        502 => "bad answer behind the server",
        503 => "server not available",
        504 => "no answer behind the server",
        _ => "",
    }
}
