//! What was seen, as text for listening and as JSON. Nothing here holds a secret.

use std::fmt::{self, Write};

use serde::Serialize;

use super::Tab;
use crate::check::visible_json;

/// The version of the JSON. It changes when a field changes its meaning.
pub const VERSION: u32 = 1;
/// From here on a request counts as slow, in milliseconds.
pub const SLOW: u64 = 1000;
/// Smaller answers are not told apart, in bytes.
const SMALL: u64 = 1000;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub(super) format: &'static str,
    pub(super) version: u32,
    pub tab: Tab,
    pub seconds: f64,
    pub ended: Ended,
    /// Whether any network event arrived. Without one, nothing is known.
    pub heard: bool,
    /// In the order in which they were sent.
    pub requests: Vec<Request>,
    /// `None` when they were not asked for or did not come.
    pub cookies: Option<Vec<Cookie>>,
    pub counts: Counts,
    /// What may be missing.
    pub notes: Vec<String>,
    /// Names in the messages of the iPhone that the specification does not have.
    pub unfamiliar: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    TimeOver,
    Stopped,
    ConnectionLost,
    SafariClosed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Request {
    /// Whose values are in it, for the hider.
    #[serde(skip)]
    pub(super) site: String,
    pub number: usize,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Body {
    /// Names and kinds of values, never the values.
    pub fields: Vec<String>,
    /// Why there are no fields.
    pub missing: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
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
            number,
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

impl fmt::Display for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}. ", self.number)?;
        if let Some(method) = &self.method {
            write!(f, "{method} ")?;
        }
        write!(f, "{}: ", self.address)?;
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
        parts.extend(self.reason.clone());
        parts.extend(self.ms.map(time));
        parts.extend(self.bytes.map(size));
        if self.under_1_kb {
            parts.push("under 1 KB".into());
        }
        match self.source.as_deref() {
            Some("memory-cache" | "disk-cache") => parts.push("from the cache".into()),
            Some("service-worker") => parts.push("from a service worker".into()),
            _ => {}
        }
        write!(f, "{}.", parts.join(", "))
    }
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
    /// One thing per line, what went wrong first.
    pub fn plain(&self) -> String {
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
            let _ = writeln!(
                out,
                "{} request{one}: {} failed, {} slow, {} not finished.",
                self.requests.len(),
                count(&Request::has_failed),
                count(&Request::is_slow),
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
        for (title, belongs) in [
            ("Failed", Request::has_failed as fn(&Request) -> bool),
            ("Slow, 1 second or more", Request::is_slow),
            ("All, in order", |_| true),
        ] {
            let mut requests = self.requests.iter().filter(|r| belongs(r)).peekable();
            if requests.peek().is_some() {
                let _ = writeln!(out, "{title}:");
            }
            for request in requests {
                let _ = writeln!(out, "{request}");
            }
        }
        for request in &self.requests {
            for (which, body) in [
                ("Sent with", &request.request_body),
                ("Answer to", &request.response_body),
            ] {
                let Some(body) = body else { continue };
                let _ = write!(out, "{which} request {}", request.number);
                match &body.missing {
                    Some(why) => writeln!(out, ": not shown, {why}."),
                    None => writeln!(out, ":"),
                }
                .expect("writing to a string");
                for field in &body.fields {
                    let _ = writeln!(out, "{field}");
                }
            }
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

    pub fn json(&self) -> String {
        visible_json(self)
    }
}

fn time(ms: u64) -> String {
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
