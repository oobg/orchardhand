//! Puts the events of a page together into requests. The names are the ones in
//! `docs/spec/web-inspector-protocol.md`, section 5.

use std::{collections::HashMap, fmt};

use base64::Engine;
use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, Visitor, value::MapAccessDeserializer},
};
use tokio::time::Instant;

use super::{
    hide::{Hider, clean, site},
    report::{Body, Cookie, Counts, Header, Request, State},
};

/// Requests that are kept. The rest is only counted.
const MOST_REQUESTS: usize = 2000;
/// Headers of one request or response.
const MOST_HEADERS: usize = 100;
pub(super) const MOST_COOKIES: usize = 500;
/// Bytes of a body that is read.
pub(super) const LARGEST_BODY: usize = 1024 * 1024;

// What arrives still has its secrets, so nothing here can be printed.

pub(super) struct Event(Details);
enum Details {
    WillBeSent(WillBeSent),
    Received(Received),
    Data(Data),
    Finished(Finished),
    Failed(Failed),
    FromMemory(FromMemory),
    Other,
}

impl Event {
    pub(super) fn read<'de, A: MapAccess<'de>>(
        map: &mut A,
        method: &str,
    ) -> Result<Self, A::Error> {
        Ok(Self(match method {
            "Network.requestWillBeSent" => Details::WillBeSent(map.next_value()?),
            "Network.responseReceived" => Details::Received(map.next_value()?),
            "Network.dataReceived" => Details::Data(map.next_value()?),
            "Network.loadingFinished" => Details::Finished(map.next_value()?),
            "Network.loadingFailed" => Details::Failed(map.next_value()?),
            "Network.requestServedFromMemoryCache" => Details::FromMemory(map.next_value()?),
            _ => {
                map.next_value::<IgnoredAny>()?;
                Details::Other
            }
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WillBeSent {
    request_id: String,
    #[serde(rename = "documentURL")]
    page: Option<String>,
    loader_id: Option<String>,
    request: Sent,
    timestamp: Option<f64>,
    r#type: Option<String>,
    redirect_response: Option<Response>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sent {
    url: String,
    method: Option<String>,
    #[serde(default)]
    headers: Headers,
    post_data: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Received {
    request_id: String,
    r#type: Option<String>,
    response: Response,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    status: Option<f64>,
    #[serde(default)]
    headers: Headers,
    mime_type: Option<String>,
    source: Option<String>,
    request_headers: Option<Headers>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Data {
    request_id: String,
    data_length: Option<f64>,
    encoded_data_length: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Finished {
    request_id: String,
    timestamp: Option<f64>,
    metrics: Option<Metrics>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metrics {
    request_headers: Option<Headers>,
    response_body_bytes_received: Option<f64>,
    response_body_decoded_size: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Failed {
    request_id: String,
    timestamp: Option<f64>,
    error_text: Option<String>,
    canceled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FromMemory {
    request_id: String,
    #[serde(rename = "documentURL")]
    page: Option<String>,
    loader_id: Option<String>,
    resource: Resource,
}

#[derive(Deserialize)]
struct Resource {
    url: Option<String>,
    r#type: Option<String>,
    response: Option<Response>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BodyAnswer {
    body: String,
    #[serde(default)]
    base64_encoded: bool,
}

#[derive(Deserialize)]
pub(super) struct Cookies {
    cookies: Vec<RawCookie>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCookie {
    name: String,
    #[serde(default)]
    value: String,
    domain: Option<String>,
    path: Option<String>,
    expires: Option<f64>,
    session: Option<bool>,
    http_only: Option<bool>,
    secure: Option<bool>,
    same_site: Option<String>,
}

/// Which page a request belongs to.
struct Page {
    address: Option<String>,
    /// Another one each time a page is opened.
    load: Option<String>,
}

impl Page {
    /// Without a name for the page, nothing is compared with another request.
    fn site(&self, address: &str, number: usize) -> String {
        let page = self.address.as_deref().unwrap_or_default();
        match self.load.as_deref() {
            Some(load) if !load.is_empty() => site(load, page, address),
            _ => site(&format!("request {number}"), page, address),
        }
    }
}

/// The first headers. The rest is never kept, not even for a moment.
#[derive(Default)]
struct Headers(Vec<(String, String)>);

impl<'de> Deserialize<'de> for Headers {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct First;
        impl<'de> Visitor<'de> for First {
            type Value = Headers;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("headers")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Headers, A::Error> {
                let mut headers = Vec::new();
                while headers.len() < MOST_HEADERS {
                    match map.next_entry()? {
                        Some(header) => headers.push(header),
                        None => return Ok(Headers(headers)),
                    }
                }
                IgnoredAny::deserialize(MapAccessDeserializer::new(map))?;
                Ok(Headers(headers))
            }
        }
        from.deserialize_map(First)
    }
}

/// Which request, among those of all targets of a page.
type Key = (String, String);

#[derive(Default)]
pub(super) struct Log {
    pub requests: Vec<Request>,
    pub counts: Counts,
    /// Whether anything about the network arrived at all.
    pub heard: bool,
    /// When listening began. What came earlier counts as if it came then.
    pub began: Option<Instant>,
    going: HashMap<Key, Going>,
}

/// A request that has not ended.
struct Going {
    /// Where it is in `requests`.
    at: usize,
    began: Option<f64>,
    encoded: f64,
    decoded: f64,
}

/// A request that finished, whose body can be asked for now.
pub(super) struct Ready {
    pub at: usize,
    pub id: String,
}

impl Log {
    /// Takes one event of `target`. An error means that it could not be read.
    pub fn take(
        &mut self,
        target: &str,
        method: &str,
        details: Option<Event>,
        hider: &mut Hider,
    ) -> Result<Option<Ready>, ()> {
        let Some(event) = method.strip_prefix("Network.") else {
            return Ok(None);
        };
        self.heard = true;
        let key = |id: String| (target.to_owned(), id);
        match event {
            "requestWillBeSent" => {
                let Some(Event(Details::WillBeSent(event))) = details else {
                    return Err(());
                };
                let key = key(event.request_id);
                let mut cause = None;
                if let Some(before) = self.going.remove(&key) {
                    let request = &mut self.requests[before.at];
                    if let Some(response) = event.redirect_response {
                        cause = request.cause_ms;
                        request.answered(response, hider);
                        request.state = State::Redirected;
                        request.ended(&before, event.timestamp);
                    }
                }
                let began = event.timestamp;
                if let Some(at) = self.add(event.r#type.as_deref()) {
                    let page = Page {
                        address: event.page,
                        load: event.loader_id,
                    };
                    let request = &mut self.requests[at];
                    request.cause_ms = cause.or(request.cause_ms);
                    request.sent(&page, event.request, hider);
                    let (encoded, decoded) = (0.0, 0.0);
                    self.going.insert(
                        key,
                        Going {
                            at,
                            began,
                            encoded,
                            decoded,
                        },
                    );
                }
            }
            "responseReceived" => {
                let Some(Event(Details::Received(event))) = details else {
                    return Err(());
                };
                if let Some(going) = self.going.get(&key(event.request_id)) {
                    let request = &mut self.requests[going.at];
                    request.answered(event.response, hider);
                    if let Some(kind) = event.r#type {
                        request.kind = word(&kind);
                    }
                } else {
                    self.counts.unknown += 1;
                }
            }
            "dataReceived" => {
                let Some(Event(Details::Data(event))) = details else {
                    return Err(());
                };
                if let Some(going) = self.going.get_mut(&key(event.request_id)) {
                    going.encoded += event.encoded_data_length.unwrap_or(0.0).max(0.0);
                    going.decoded += event.data_length.unwrap_or(0.0).max(0.0);
                }
            }
            "loadingFinished" => {
                let Some(Event(Details::Finished(event))) = details else {
                    return Err(());
                };
                let id = event.request_id.clone();
                let Some(going) = self.going.remove(&key(event.request_id)) else {
                    return Ok(None);
                };
                let request = &mut self.requests[going.at];
                request.state = State::Finished;
                request.ended(&going, event.timestamp);
                if let Some(metrics) = event.metrics {
                    if let Some(sent) = metrics.request_headers {
                        hider.site.clone_from(&request.site);
                        request.request_headers = sent.shown(hider);
                    }
                    request.bytes = size(metrics.response_body_bytes_received).or(request.bytes);
                    request.body_bytes =
                        size(metrics.response_body_decoded_size).or(request.body_bytes);
                }
                return Ok(Some(Ready { at: going.at, id }));
            }
            "loadingFailed" => {
                let Some(Event(Details::Failed(event))) = details else {
                    return Err(());
                };
                if let Some(going) = self.going.remove(&key(event.request_id)) {
                    let request = &mut self.requests[going.at];
                    request.state = if event.canceled == Some(true) {
                        State::Cancelled
                    } else {
                        State::Failed
                    };
                    let reason = event.error_text.unwrap_or_default();
                    hider.site.clone_from(&request.site);
                    request.reason = Some(hider.reason(&reason)).filter(|r| !r.is_empty());
                    request.ended(&going, event.timestamp);
                }
            }
            "requestServedFromMemoryCache" => {
                let Some(Event(Details::FromMemory(event))) = details else {
                    return Err(());
                };
                self.going.remove(&key(event.request_id));
                if let Some(at) = self.add(event.resource.r#type.as_deref()) {
                    let request = &mut self.requests[at];
                    let url = event.resource.url.unwrap_or_default();
                    let page = Page {
                        address: event.page,
                        load: event.loader_id,
                    };
                    request.site = page.site(&url, request.number);
                    hider.site.clone_from(&request.site);
                    request.address = hider.address(&url);
                    request.state = State::Finished;
                    if let Some(response) = event.resource.response {
                        request.answered(response, hider);
                    }
                    request.source = Some("memory-cache".into());
                }
            }
            // What is in them is private.
            "webSocketFrameSent" | "webSocketFrameReceived" => {
                self.counts.web_socket_messages += 1;
            }
            _ => {}
        }
        Ok(None)
    }

    fn add(&mut self, kind: Option<&str>) -> Option<usize> {
        let at = self.requests.len();
        if at >= MOST_REQUESTS {
            self.counts.not_kept += 1;
            return None;
        }
        let mut request = Request::new(at + 1);
        request.kind = kind.and_then(word);
        let since = self.began.map(|began| began.elapsed());
        request.at_ms = Some(since.unwrap_or_default().as_millis() as u64);
        request.cause_ms = request.at_ms;
        self.requests.push(request);
        Some(at)
    }

    /// The page behind `target` is gone, and with it what was still going on.
    pub fn left(&mut self, target: &str) {
        self.going.retain(|(of, _), going| {
            let stays = of != target;
            if !stays {
                self.requests[going.at].state = State::Left;
            }
            stays
        });
    }
}

/// One of the plain words of the protocol, such as `XHR` or `disk-cache`.
pub(super) fn word(text: &str) -> Option<String> {
    let plain = |b: u8| b.is_ascii_alphabetic() || b == b'-';
    (!text.is_empty() && text.len() <= 20 && text.bytes().all(plain)).then(|| text.to_owned())
}

fn size(bytes: Option<f64>) -> Option<u64> {
    bytes.filter(|n| *n >= 0.0).map(|n| n as u64)
}

impl Headers {
    fn shown(self, hider: &mut Hider) -> Vec<Header> {
        let shown = |(name, value): (String, String)| Header {
            value: hider.header(&name, &value),
            name: hider.name(&name),
        };
        self.0.into_iter().map(shown).collect()
    }

    fn get(&self, name: &str) -> Option<&str> {
        let mut found = self.0.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name));
        found.next().map(|(_, value)| value.as_str())
    }
}

impl Request {
    fn sent(&mut self, page: &Page, sent: Sent, hider: &mut Hider) {
        self.site = page.site(&sent.url, self.number);
        hider.site.clone_from(&self.site);
        self.method = sent.method.as_deref().and_then(word);
        self.address = hider.address(&sent.url);
        if let Some(body) = sent.post_data {
            let kind = sent.headers.get("content-type").unwrap_or_default();
            self.request_body = Some(Body::of(body.as_bytes(), kind, hider));
        }
        self.request_headers = sent.headers.shown(hider);
    }

    fn answered(&mut self, response: Response, hider: &mut Hider) {
        hider.site.clone_from(&self.site);
        self.status = response
            .status
            .filter(|n| (1.0..1000.0).contains(n))
            .map(|n| n as u16);
        self.source = response.source.as_deref().and_then(word);
        self.mime = response.mime_type.map(|mime| hider.sentence(&mime));
        if let Some(sent) = response.request_headers.filter(|h| !h.0.is_empty()) {
            self.request_headers = sent.shown(hider);
        }
        self.response_headers = response.headers.shown(hider);
    }

    fn ended(&mut self, going: &Going, at: Option<f64>) {
        let seconds = at.zip(going.began).map(|(end, start)| end - start);
        self.ms = seconds
            .filter(|s| *s >= 0.0)
            .map(|s| (s * 1000.0).round() as u64);
        let known = |n: f64| (n > 0.0).then_some(n as u64);
        self.bytes = known(going.encoded).or(known(going.decoded));
        self.body_bytes = known(going.decoded);
    }
}

impl Body {
    /// Keeps the names in a body and the kinds of its values.
    pub(super) fn of(bytes: &[u8], kind: &str, hider: &mut Hider) -> Self {
        if bytes.len() > LARGEST_BODY {
            return Self::missing("too large to read");
        }
        let text = std::str::from_utf8(bytes).ok();
        let fields = text.and_then(|text| hider.body(text, kind));
        Self {
            missing: fields
                .is_none()
                .then(|| "not in a form that has names".into()),
            fields: fields.unwrap_or_default(),
        }
    }

    pub(super) fn missing(why: &str) -> Self {
        Self {
            fields: Vec::new(),
            missing: Some(why.into()),
        }
    }
}

impl BodyAnswer {
    pub fn shown(self, kind: &str, hider: &mut Hider) -> Body {
        if !self.base64_encoded {
            return Body::of(self.body.as_bytes(), kind, hider);
        }
        if self.body.len() > LARGEST_BODY / 3 * 4 + 4 {
            return Body::missing("too large to read");
        }
        match base64::engine::general_purpose::STANDARD.decode(self.body) {
            Ok(bytes) => Body::of(&bytes, kind, hider),
            Err(_) => Body::missing("it could not be read"),
        }
    }
}

impl Cookies {
    pub fn shown(self, hider: &mut Hider) -> Vec<Cookie> {
        let known = |text: String| {
            let known = ["None", "Lax", "Strict"];
            known.contains(&text.as_str()).then_some(text)
        };
        let shown = |cookie: RawCookie| {
            let server = cookie.domain.as_deref().unwrap_or_default();
            let server = format!("https://{}/", server.trim_start_matches('.'));
            hider.site = site("cookies", &server, &server);
            Cookie {
                name: hider.name(&cookie.name),
                value: hider.hide(&cookie.value),
                domain: cookie.domain.map(|domain| clean(&domain, 253)),
                path: cookie.path.map(|path| hider.address(&path)),
                expires: match cookie.session {
                    Some(true) => None,
                    _ => cookie.expires.and_then(moment),
                },
                session: cookie.session,
                http_only: cookie.http_only,
                secure: cookie.secure,
                same_site: cookie.same_site.and_then(known),
            }
        };
        self.cookies
            .into_iter()
            .take(MOST_COOKIES)
            .map(shown)
            .collect()
    }
}

/// The specification does not say whether it is in seconds or milliseconds. In
/// seconds this limit is in the year 5138, in milliseconds in 1973.
fn moment(number: f64) -> Option<String> {
    let seconds = if number > 1e11 {
        number / 1000.0
    } else {
        number
    };
    let time = time::OffsetDateTime::from_unix_timestamp(seconds as i64).ok()?;
    time.format(&time::format_description::well_known::Rfc3339)
        .ok()
}

#[cfg(test)]
#[test]
fn event_order_keeps_repeated_headers_and_ignores_unknown_payloads() {
    let pending = HashMap::new();
    for text in [
        r#"{"params":{"requestId":"42","response":{"headers":{"X":"1","X":"2"}}},"method":"Network.responseReceived"}"#,
        r#"{"method":"Network.responseReceived","params":{"requestId":"42","response":{"headers":{"X":"1","X":"2"}}}}"#,
    ] {
        let envelope = super::Envelope::read(text.as_bytes(), &pending).unwrap();
        let Some(Event(Details::Received(event))) = envelope.event else {
            panic!()
        };
        assert_eq!(
            event.response.headers.0,
            [("X".into(), "1".into()), ("X".into(), "2".into())]
        );
    }
    let unknown = super::Envelope::read(
        br#"{"method":"Network.unknown","params":[1,null]}"#,
        &pending,
    )
    .unwrap();
    assert!(matches!(unknown.event, Some(Event(Details::Other))));
}
