//! Reads what a Safari tab on the iPhone sends and receives.
//!
//! It only listens. The messages are described in
//! `docs/spec/web-inspector-protocol.md`, and only the ones in [`Command`] and the
//! four that find, open and leave a tab are ever sent. Values are hidden as soon
//! as they arrive.

mod compare;
pub(crate) mod hide;
mod log;
mod report;
mod share;
mod taps;
#[cfg(test)]
pub(crate) mod tests;
mod wire;

use std::{
    collections::HashMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use idevice::ReadWrite;
use plist::{Dictionary, Value};
use serde::{
    Deserialize, Serialize,
    de::{self, IgnoredAny, MapAccess, Visitor},
};
use serde_json::json;
use tokio::time::{Instant, sleep, timeout, timeout_at};
use uuid::Uuid;

pub use self::compare::{Change, Compared, Side, compare};
pub use self::report::{
    Body, Cookie, Counts, Ended, FORMAT, Header, Report, Request, SLOW, State, VERSION,
};
pub use self::taps::{AFTER_TAP, Input, Tap};
use self::{
    hide::{Hider, site},
    log::{BodyAnswer, Cookies, Log},
    wire::{Form, Incoming, Relay, Wire},
};
use crate::{
    control::Opening,
    phone::{Error, Result},
    serve::state::is_bundle_id,
};

pub type Socket = Box<dyn ReadWrite>;

pub const SERVICE: &str = "com.apple.webinspector.shim.remote";
pub const SAFARI: &str = "com.apple.mobilesafari";
/// The iPhone does not say whether it is on, so this is only offered as a reason.
const SETTING: &str = "Web Inspector may be off. Its owner can turn it on in Settings > Apps > \
    Safari > Advanced > Web Inspector";

const HELLO: Duration = Duration::from_secs(5);
const ANSWER: Duration = Duration::from_secs(10);
/// For what was asked at the end.
const LAST: Duration = Duration::from_secs(3);
const GOODBYE: Duration = Duration::from_secs(1);
/// A message that is written right before the end can get lost.
const LEAVING: Duration = Duration::from_millis(500);
pub const LONGEST: Duration = Duration::from_secs(600);

const MOST_TABS: usize = 500;
const MOST_TARGETS: usize = 20;
const MOST_BODIES: usize = 20;
/// Bytes of a message of the page that comes in parts.
const LARGEST_MESSAGE: usize = 16 * 1024 * 1024;

const APPLICATION: &str = "WIRApplicationIdentifierKey";
const CONNECTION: &str = "WIRConnectionIdentifierKey";
const PAGE: &str = "WIRPageIdentifierKey";
const SENDER: &str = "WIRSenderKey";

/// A tab that is open in Safari.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tab {
    pub number: u64,
    pub title: String,
    /// Without the values in it.
    pub address: String,
    /// Another inspector has it, so it cannot be read now.
    pub taken: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Asked {
    /// How long to listen, at most [`LONGEST`].
    pub time: Duration,
    /// Also read the bodies of requests whose address, as it is shown, contains
    /// one of these.
    pub bodies: Vec<String>,
    pub cookies: bool,
}

/// All that is ever sent to a page. None of it changes or reloads it.
#[derive(Debug, Clone, Copy)]
enum Command<'a> {
    Enable,
    Disable,
    Body(&'a str),
    Cookies,
}

impl Command<'_> {
    fn json(self, id: u64) -> serde_json::Value {
        match self {
            Self::Enable => json!({"id": id, "method": "Network.enable"}),
            Self::Disable => json!({"id": id, "method": "Network.disable"}),
            Self::Cookies => json!({"id": id, "method": "Page.getCookies"}),
            Self::Body(request) => json!({
                "id": id,
                "method": "Network.getResponseBody",
                "params": {"requestId": request},
            }),
        }
    }
}

/// What the page still has to answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Enable,
    Disable,
    /// For this place in the list of requests.
    Body(usize),
    Cookies,
}

/// A connection to the inspector service of the iPhone.
pub struct Inspector {
    wire: Wire,
    /// Our name for this connection.
    connection: String,
    /// The number that Safari has now.
    safari: Option<String>,
    hider: Hider,
}

impl Inspector {
    /// Over streams to [`SERVICE`]. A second one is asked for when the iPhone does
    /// not answer on the first. Nothing is sent when [`allows`] refuses `protected`.
    pub async fn over(
        mut connect: impl FnMut() -> Opening,
        protected: Vec<String>,
    ) -> Result<Self> {
        allows(&protected)?;
        for form in [Form::Plain, Form::Wrapped] {
            let checking_in = async { Wire::new(connect().await?, form).await };
            let wire = timeout(ANSWER, checking_in).await.map_err(|_| silent())??;
            let mut inspector = Self {
                wire,
                connection: Uuid::new_v4().to_string(),
                safari: None,
                hider: Hider::new(),
            };
            if inspector.greet().await? {
                return Ok(inspector);
            }
        }
        Err(silent())
    }

    /// Whether the iPhone answers in this form.
    async fn greet(&mut self) -> Result<bool> {
        let us = (CONNECTION, self.connection.clone().into());
        self.wire.send("_rpc_reportIdentifier:", [us]).await?;
        let mut answered = false;
        let _ = timeout(HELLO, async {
            // Safari can be missing from the first list and come a moment later.
            while self.safari.is_none() {
                match self.wire.next().await {
                    Ok(Incoming::Message(message)) => {
                        answered = true;
                        self.notice(&message);
                    }
                    Ok(_) => answered = true,
                    Err(_) => break,
                }
            }
        })
        .await;
        Ok(answered)
    }

    /// Names in the messages of the iPhone that the specification does not have.
    /// They may explain why something does not work. Their contents are not kept.
    pub fn unfamiliar(&self) -> Vec<String> {
        self.wire.unfamiliar.iter().cloned().collect()
    }

    /// Keeps track of Safari.
    fn notice(&mut self, message: &Relay) {
        let id = |app: &Dictionary| {
            let text = |key| app.get(key).and_then(Value::as_string);
            let is_safari = text("WIRApplicationBundleIdentifierKey") == Some(SAFARI);
            is_safari.then(|| text(APPLICATION).map(String::from))?
        };
        match message.selector.as_str() {
            "_rpc_reportConnectedApplicationList:" => {
                let apps = message.argument.get("WIRApplicationDictionaryKey");
                let apps = apps.and_then(Value::as_dictionary).into_iter().flatten();
                self.safari = apps.filter_map(|(_, app)| app.as_dictionary()).find_map(id);
            }
            "_rpc_applicationConnected:" | "_rpc_applicationUpdated:" => {
                if let Some(id) = id(&message.argument) {
                    self.safari = Some(id);
                }
            }
            "_rpc_applicationDisconnected:"
                if self.safari.is_some() && message.text(APPLICATION) == self.safari.as_deref() =>
            {
                self.safari = None;
            }
            _ => {}
        }
    }

    /// The tabs that are open in Safari. This attaches to none of them.
    pub async fn tabs(&mut self) -> Result<Vec<Tab>> {
        let safari = self.safari.clone().ok_or_else(|| {
            Error::Invalid(format!(
                "the iPhone did not name Safari. Open Safari there and try again. {SETTING}"
            ))
        })?;
        let to = [
            (CONNECTION, self.connection.clone().into()),
            (APPLICATION, safari.clone().into()),
        ];
        self.wire.send("_rpc_forwardGetListing:", to).await?;
        let listing = async {
            loop {
                let Incoming::Message(message) = self.wire.next().await? else {
                    continue;
                };
                self.notice(&message);
                if message.selector == "_rpc_applicationSentListing:"
                    && message.text(APPLICATION) == Some(&safari)
                {
                    return Ok(message.argument);
                }
            }
        };
        let listing = timeout(ANSWER, listing).await.map_err(|_| {
            Error::Connect(format!(
                "Safari did not list its tabs. Bring it to the front and try again. {SETTING}"
            ))
        })??;
        let pages = listing.get("WIRListingKey").and_then(Value::as_dictionary);
        let pages = pages.into_iter().flatten().map(|(_, page)| page);
        let mut tabs: Vec<_> = pages
            .filter_map(|page| self.tab(page))
            .take(MOST_TABS)
            .collect();
        tabs.sort_by_key(|tab| tab.number);
        Ok(tabs)
    }

    fn tab(&mut self, page: &Value) -> Option<Tab> {
        let page = page.as_dictionary()?;
        let text = |key| page.get(key).and_then(Value::as_string);
        if !matches!(text("WIRTypeKey"), Some("WIRTypeWebPage" | "WIRTypeWeb")) {
            return None;
        }
        let address = text("WIRURLKey").unwrap_or("about:blank");
        let number = page.get(PAGE)?.as_unsigned_integer()?;
        self.hider.site = site(&format!("tab {number}"), address, address);
        Some(Tab {
            number,
            title: self.hider.title(text("WIRTitleKey").unwrap_or_default()),
            address: self.hider.address(address),
            taken: text(CONNECTION).is_some_and(|id| id != self.connection),
        })
    }

    /// Listens to one tab until the time is over or `stop` is done, and lets go of
    /// it again also after an error. `began` is called once it hears the tab. As
    /// soon as `refused` is done, it asks for nothing more, and what was heard is
    /// gone. Dropping this before it is done only closes the connection.
    pub async fn watch(
        &mut self,
        number: u64,
        asked: &Asked,
        began: impl FnOnce(),
        stop: impl Future<Output = ()>,
        refused: impl Future<Output = ()>,
    ) -> Result<Report> {
        if asked.time > LONGEST {
            let most = LONGEST.as_secs();
            return Err(Error::Invalid(format!("listen for at most {most} seconds")));
        }
        let mut stop = std::pin::pin!(stop);
        let mut refused = std::pin::pin!(refused);
        let not_allowed = || Error::Invalid("the owner does not allow this any more".into());
        let tabs = tokio::select! {
            biased;
            () = &mut refused => return Err(not_allowed()),
            tabs = self.tabs() => tabs?,
        };
        let tab = tabs.into_iter().find(|tab| tab.number == number);
        let tab = tab.ok_or_else(|| {
            Error::Invalid(format!("Safari has no tab {number}. List the tabs again"))
        })?;
        if tab.taken {
            return Err(Error::Invalid(
                "another inspector already reads this tab, perhaps Safari on a Mac. Close it first"
                    .into(),
            ));
        }
        // It was there a moment ago.
        let safari = self.safari.clone().ok_or_else(wire::lost)?;
        let mut page = Page {
            inspector: self,
            safari,
            number,
            sender: Uuid::new_v4().to_string(),
            asked,
            targets: Vec::new(),
            pending: HashMap::new(),
            sent: 0,
            parts: Vec::new(),
            log: Log::default(),
            started: None,
            bodies: 0,
            cookies: None,
            refused: false,
            gone: false,
            over: false,
        };
        let result = tokio::select! {
            biased;
            () = &mut refused => Err(not_allowed()),
            result = page.listen(tab, began, &mut stop) => result,
        };
        page.leave().await;
        result
    }
}

/// Fails when Safari is one of the apps that the owner protects, or when an entry
/// can never match.
pub fn allows(protected: &[String]) -> Result<()> {
    for entry in protected.iter().map(|entry| entry.trim()) {
        if entry.eq_ignore_ascii_case(SAFARI) {
            return Err(Error::Invalid("the owner protects Safari".into()));
        }
        if !is_bundle_id(entry) {
            return Err(Error::Invalid(
                "an entry in the list of protected apps is not a bundle ID".into(),
            ));
        }
    }
    Ok(())
}

fn silent() -> Error {
    Error::Connect(format!("the inspector service did not answer. {SETTING}"))
}

fn did_not_open() -> Error {
    Error::Connect(
        "the tab did not open for reading. The page may not allow it, another inspector may read \
         it, it may not be loaded, or it is gone"
            .into(),
    )
}

/// One session with one tab.
struct Page<'a> {
    inspector: &'a mut Inspector,
    safari: String,
    number: u64,
    /// Our name for this session.
    sender: String,
    asked: &'a Asked,
    /// The processes behind the tab that are there now, the newest last.
    targets: Vec<String>,
    pending: HashMap<u64, Pending>,
    sent: u64,
    /// The beginning of a message that comes in parts.
    parts: Vec<u8>,
    log: Log,
    /// In milliseconds since 1970.
    started: Option<u64>,
    /// How many were asked for.
    bodies: usize,
    cookies: Option<Vec<Cookie>>,
    /// The page did not accept `Network.enable`.
    refused: bool,
    /// Safari was closed.
    gone: bool,
    /// Listening is over. Only answers to what was asked before still count.
    over: bool,
}

#[derive(Deserialize)]
struct Outer {
    method: Option<String>,
    params: Option<OuterParams>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OuterParams {
    target_id: Option<String>,
    message: Option<String>,
    target_info: Option<TargetInfo>,
    old_target_id: Option<String>,
    new_target_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TargetInfo {
    target_id: String,
    r#type: String,
}

#[derive(Deserialize)]
struct Inner {
    id: Option<u64>,
    method: Option<String>,
    error: Option<serde::de::IgnoredAny>,
}

struct Envelope {
    header: Inner,
    event: Option<log::Event>,
    body: Option<BodyAnswer>,
    cookies: Option<Cookies>,
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "lowercase")]
enum Field {
    Id,
    Method,
    Error,
    Params,
    Result,
    #[serde(other)]
    Other,
}

struct ReadEnvelope<'a> {
    pending: &'a HashMap<u64, Pending>,
    known: Option<&'a Inner>,
}

impl<'de> Visitor<'de> for ReadEnvelope<'_> {
    type Value = Envelope;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an inspector message")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Envelope, A::Error> {
        let mut id = None;
        let mut method = None;
        let mut error = None;
        let mut event = None;
        let mut body = None;
        let mut cookies = None;
        let mut result_seen = false;
        while let Some(key) = map.next_key::<Field>()? {
            match key {
                Field::Id if id.is_none() => id = Some(map.next_value::<Option<u64>>()?),
                Field::Method if method.is_none() => {
                    method = Some(map.next_value::<Option<String>>()?)
                }
                Field::Error if error.is_none() => {
                    error = Some(map.next_value::<Option<IgnoredAny>>()?)
                }
                Field::Params if event.is_none() => {
                    let name = method
                        .as_ref()
                        .or_else(|| self.known.map(|h| &h.method))
                        .ok_or_else(|| de::Error::custom("params before method"))?;
                    event = Some(log::Event::read(
                        &mut map,
                        name.as_deref().unwrap_or_default(),
                    )?);
                }
                Field::Result if !result_seen => {
                    result_seen = true;
                    let number = id
                        .or_else(|| self.known.map(|h| h.id))
                        .ok_or_else(|| de::Error::custom("result before id"))?;
                    match number.and_then(|id| self.pending.get(&id)) {
                        Some(Pending::Body(_)) => body = Some(map.next_value()?),
                        Some(Pending::Cookies) => cookies = Some(map.next_value()?),
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Field::Other => {
                    map.next_value::<IgnoredAny>()?;
                }
                _ => return Err(de::Error::custom("duplicate inspector field")),
            }
        }
        Ok(Envelope {
            header: Inner {
                id: id.flatten(),
                method: method.flatten(),
                error: error.flatten(),
            },
            event,
            body,
            cookies,
        })
    }
}

impl Envelope {
    fn read(bytes: &[u8], pending: &HashMap<u64, Pending>) -> serde_json::Result<Self> {
        use serde::Deserializer;
        let decode = |known: Option<&Inner>| {
            let mut input = serde_json::Deserializer::from_slice(bytes);
            let value = input.deserialize_map(ReadEnvelope { pending, known })?;
            input.end()?;
            Ok::<_, serde_json::Error>(value)
        };
        if let Ok(message) = decode(None) {
            return Ok(message);
        }
        // Keys can arrive in either order. A malformed payload still consumes its
        // pending id, while a broken header or invalid JSON consumes nothing.
        let header = serde_json::from_slice::<Inner>(bytes)?;
        Ok(decode(Some(&header)).unwrap_or(Self {
            header,
            event: None,
            body: None,
            cookies: None,
        }))
    }
}

impl Page<'_> {
    async fn listen(
        &mut self,
        tab: Tab,
        said: impl FnOnce(),
        stop: &mut (impl Future<Output = ()> + Unpin),
    ) -> Result<Report> {
        self.relay("_rpc_forwardSocketSetup:", None).await?;
        let limit = Instant::now() + ANSWER;
        while self.targets.is_empty() {
            tokio::select! {
                biased;
                () = &mut *stop => return Err(Error::Invalid("stopped before it began".into())),
                step = timeout_at(limit, self.inspector.wire.next()) => {
                    let incoming = step.map_err(|_| did_not_open())??;
                    self.take(incoming).await?;
                }
            }
            if Instant::now() >= limit && self.targets.is_empty() {
                return Err(did_not_open());
            }
            if self.gone {
                return Err(Error::Connect("Safari was closed".into()));
            }
        }

        said();
        let began = Instant::now();
        self.log.began = Some(began);
        let started = SystemTime::now().duration_since(UNIX_EPOCH);
        self.started = started.ok().map(|since| since.as_millis() as u64);
        let until = began + self.asked.time;
        let mut ended = loop {
            let incoming = tokio::select! {
                biased;
                () = &mut *stop => break Ended::Stopped,
                step = timeout_at(until, self.inspector.wire.next()) => match step {
                    Err(_) => break Ended::TimeOver,
                    Ok(incoming) => incoming,
                },
            };
            // What was heard before is still worth something.
            let taken = match incoming {
                Ok(incoming) => self.take(incoming).await,
                Err(e) => Err(e),
            };
            if taken.is_err() {
                break Ended::ConnectionLost;
            }
            if self.gone {
                break Ended::SafariClosed;
            }
            // A message that is already here would always come before the time.
            if Instant::now() >= until {
                break Ended::TimeOver;
            }
        };
        let seconds = began.elapsed().as_secs_f64();
        if matches!(ended, Ended::TimeOver | Ended::Stopped) && self.finish().await.is_err() {
            ended = Ended::ConnectionLost;
        }
        if self.refused && !self.log.heard {
            return Err(Error::Device(
                "the page does not tell about its network".into(),
            ));
        }
        Ok(self.report(tab, seconds, ended))
    }

    /// Asks for the cookies and waits for what was asked before.
    async fn finish(&mut self) -> Result<()> {
        self.over = true;
        if self.asked.cookies
            && let Some(target) = self.targets.last().cloned()
        {
            self.command(&target, Command::Cookies, Pending::Cookies)
                .await?;
        }
        self.wait_for(LAST, |pending| {
            matches!(pending, Pending::Cookies | Pending::Body(_))
        })
        .await
    }

    /// Goes on until none of these is pending any more.
    async fn wait_for(&mut self, time: Duration, which: fn(&Pending) -> bool) -> Result<()> {
        let until = Instant::now() + time;
        while self.pending.values().any(which) && !self.gone && Instant::now() < until {
            match timeout_at(until, self.inspector.wire.next()).await {
                Ok(incoming) => self.take(incoming?).await?,
                Err(_) => break,
            }
        }
        Ok(())
    }

    /// Best effort. The iPhone also lets go when the connection closes.
    async fn leave(&mut self) {
        self.over = true;
        // The report is made or refused, so no answer has a place any more.
        self.pending.clear();
        let leaving = async {
            for target in self.targets.clone() {
                self.command(&target, Command::Disable, Pending::Disable)
                    .await?;
            }
            self.wait_for(GOODBYE, |pending| *pending == Pending::Disable)
                .await
        };
        let _: Result<()> = leaving.await;
        if self.relay("_rpc_forwardDidClose:", None).await.is_ok() {
            sleep(LEAVING).await;
        }
    }

    /// Sends one of the messages about this tab.
    async fn relay(&mut self, selector: &str, data: Option<Vec<u8>>) -> Result<()> {
        let mut message = vec![
            (CONNECTION, self.inspector.connection.clone().into()),
            (APPLICATION, self.safari.clone().into()),
            (PAGE, self.number.into()),
            (SENDER, self.sender.clone().into()),
        ];
        message.extend(data.map(|data| ("WIRSocketDataKey", Value::Data(data))));
        self.inspector.wire.send(selector, message).await
    }

    async fn command(&mut self, target: &str, command: Command<'_>, then: Pending) -> Result<()> {
        self.sent += 1;
        // Kept apart from the numbers of the messages around them.
        let id = 1_000_000 + self.sent;
        self.pending.insert(id, then);
        let outer = json!({
            "id": self.sent,
            "method": "Target.sendMessageToTarget",
            "params": {"targetId": target, "message": command.json(id).to_string()},
        });
        let data = outer.to_string().into_bytes();
        self.relay("_rpc_forwardSocketData:", Some(data)).await
    }

    async fn take(&mut self, incoming: Incoming) -> Result<()> {
        let message = match incoming {
            Incoming::Message(message) => message,
            Incoming::Broken => {
                self.log.counts.unreadable += 1;
                return Ok(());
            }
            Incoming::TooLarge => {
                self.too_large();
                return Ok(());
            }
        };
        self.inspector.notice(&message);
        if self.inspector.safari.as_ref() != Some(&self.safari) {
            self.gone = true;
            return Ok(());
        }
        // Another session may still get its last messages.
        if message.selector != "_rpc_applicationSentData:"
            || message.text(APPLICATION) != Some(&self.safari)
            || message.text("WIRDestinationKey") != Some(&self.sender)
        {
            return Ok(());
        }
        let kind = message.text("WIRMessageDataTypeKey").map(String::from);
        let mut argument = message.argument;
        let Some(Value::Data(data)) = argument.remove("WIRMessageDataKey") else {
            self.log.counts.unreadable += 1;
            return Ok(());
        };
        if self.parts.len() + data.len() > LARGEST_MESSAGE {
            self.parts = Vec::new();
            self.too_large();
            return Ok(());
        }
        match kind.as_deref() {
            Some("WIRMessageDataTypeChunk") => {
                self.parts.extend(data);
                Ok(())
            }
            Some("WIRMessageDataTypeFinalChunk") => {
                let mut whole = std::mem::take(&mut self.parts);
                whole.extend(data);
                self.outer(&whole).await
            }
            _ => self.outer(&data).await,
        }
    }

    /// Only a body is ever that large, and they come in the order of the questions.
    fn too_large(&mut self) {
        self.log.counts.too_large += 1;
        let bodies = self
            .pending
            .iter()
            .filter_map(|(id, pending)| match pending {
                Pending::Body(at) => Some((*id, *at)),
                _ => None,
            });
        if let Some((id, at)) = bodies.min() {
            self.pending.remove(&id);
            if let Some(request) = self.log.requests.get_mut(at) {
                request.response_body = Some(Body::missing("too large to read"));
            }
        }
    }

    async fn outer(&mut self, message: &[u8]) -> Result<()> {
        let Ok(message) = serde_json::from_slice::<Outer>(message) else {
            self.log.counts.unreadable += 1;
            return Ok(());
        };
        let (Some(method), Some(params)) = (message.method, message.params) else {
            // An answer that only says that a command was passed on.
            return Ok(());
        };
        if self.over && method != "Target.dispatchMessageFromTarget" {
            return Ok(());
        }
        match (method.as_str(), params) {
            (
                "Target.targetCreated",
                OuterParams {
                    target_info: Some(target),
                    ..
                },
            ) if target.r#type == "page" => {
                let id = target.target_id;
                if self.targets.contains(&id) || self.targets.len() >= MOST_TARGETS {
                    return Ok(());
                }
                self.targets.push(id.clone());
                self.command(&id, Command::Enable, Pending::Enable).await?;
            }
            (
                "Target.didCommitProvisionalTarget",
                OuterParams {
                    old_target_id: Some(_),
                    new_target_id: Some(new),
                    ..
                },
            ) => {
                self.log.counts.moved += 1;
                // The one that the tab shows now.
                if let Some(at) = self.targets.iter().position(|id| *id == new) {
                    let new = self.targets.remove(at);
                    self.targets.push(new);
                }
            }
            (
                "Target.targetDestroyed",
                OuterParams {
                    target_id: Some(id),
                    ..
                },
            ) => {
                self.targets.retain(|target| *target != id);
                self.log.left(&id);
            }
            (
                "Target.dispatchMessageFromTarget",
                OuterParams {
                    target_id: Some(target),
                    message: Some(message),
                    ..
                },
            ) if self.targets.contains(&target) => {
                self.inner(&target, message.as_bytes()).await?;
            }
            _ => {}
        }
        Ok(())
    }

    async fn inner(&mut self, target: &str, message: &[u8]) -> Result<()> {
        let Ok(envelope) = Envelope::read(message, &self.pending) else {
            self.log.counts.unreadable += 1;
            return Ok(());
        };
        let head = envelope.header;
        if let Some(pending) = head.id.and_then(|id| self.pending.remove(&id)) {
            self.answered(
                pending,
                head.error.is_some(),
                envelope.body,
                envelope.cookies,
            );
            return Ok(());
        }
        let Some(method) = head.method.filter(|_| !self.over) else {
            return Ok(());
        };
        let hider = &mut self.inspector.hider;
        let ready = match self.log.take(target, &method, envelope.event, hider) {
            Ok(Some(ready)) => ready,
            Ok(None) => return Ok(()),
            Err(_) => {
                self.log.counts.unreadable += 1;
                return Ok(());
            }
        };
        let request = &mut self.log.requests[ready.at];
        if !wants(&self.asked.bodies, &request.address) {
            return Ok(());
        }
        if request
            .body_bytes
            .is_some_and(|n| n > log::LARGEST_BODY as u64)
        {
            request.response_body = Some(Body::missing("too large to read"));
            return Ok(());
        }
        if self.bodies >= MOST_BODIES {
            let why = format!("only the first {MOST_BODIES} bodies are read");
            request.response_body = Some(Body::missing(&why));
            return Ok(());
        }
        self.bodies += 1;
        // Until the answer comes.
        request.response_body = Some(Body::missing("it did not come"));
        self.command(target, Command::Body(&ready.id), Pending::Body(ready.at))
            .await
    }

    fn answered(
        &mut self,
        pending: Pending,
        is_error: bool,
        body: Option<BodyAnswer>,
        cookies: Option<Cookies>,
    ) {
        let hider = &mut self.inspector.hider;
        match pending {
            Pending::Enable => self.refused |= is_error,
            Pending::Disable => {}
            Pending::Body(at) => {
                let Some(request) = self.log.requests.get_mut(at) else {
                    return;
                };
                hider.site.clone_from(&request.site);
                let kind = request.mime.clone().unwrap_or_default();
                let body = body.filter(|_| !is_error);
                request.response_body = Some(match body {
                    Some(body) => body.shown(&kind, hider),
                    None => Body::missing("Safari does not have it"),
                });
            }
            Pending::Cookies => {
                let cookies = cookies.filter(|_| !is_error);
                self.cookies = cookies.map(|cookies| cookies.shown(hider));
            }
        }
    }

    fn report(&mut self, tab: Tab, seconds: f64, ended: Ended) -> Report {
        let log = std::mem::take(&mut self.log);
        let mut requests = log.requests;
        for request in &mut requests {
            request.round();
            if !wants(&self.asked.bodies, &request.address) {
                request.request_body = None;
            }
        }
        let counts = log.counts;
        let mut notes = Vec::new();
        for (n, what) in [
            (
                counts.moved,
                "times the tab moved to another process of Safari. The first requests after that may be missing",
            ),
            (counts.not_kept, "requests more than fit were left out"),
            (
                counts.unknown,
                "answers belong to requests that are not in this list",
            ),
            (counts.too_large, "messages were too large to read"),
            (counts.unreadable, "messages could not be read"),
            (
                counts.web_socket_messages,
                "WebSocket messages were not read",
            ),
        ] {
            if n > 0 {
                notes.push(format!("{n} {what}."));
            }
        }
        if self.asked.cookies {
            match &self.cookies {
                None => notes.push("the cookies did not come.".into()),
                Some(cookies) if cookies.len() >= log::MOST_COOKIES => {
                    notes.push(format!(
                        "only the first {} cookies are listed.",
                        cookies.len()
                    ));
                }
                Some(_) => {}
            }
        }
        Report {
            format: FORMAT,
            version: VERSION,
            tab,
            started: self.started,
            seconds: (seconds * 10.0).round() / 10.0,
            ended,
            heard: log.heard,
            requests,
            taps: Vec::new(),
            cookies: self.cookies.take(),
            counts,
            notes,
            unfamiliar: self.inspector.unfamiliar(),
        }
    }
}

/// Compared with what is shown, so that nobody can guess a hidden value this way.
fn wants(bodies: &[String], address: &str) -> bool {
    bodies.iter().any(|part| address.contains(part.as_str()))
}

#[cfg(test)]
#[test]
fn inspector_answers_in_either_order_and_rejects_duplicate_ids() {
    let pending = HashMap::from([(42, Pending::Body(0))]);
    for text in [
        r#"{"id":42,"result":{"body":"ok"}}"#,
        r#"{"result":{"body":"ok"},"id":42}"#,
    ] {
        let message = Envelope::read(text.as_bytes(), &pending).unwrap();
        assert!(message.body.is_some());
        assert_eq!(message.header.id, Some(42));
    }
    assert!(Envelope::read(br#"{"id":42,"id":1}"#, &pending).is_err());
    assert!(
        Envelope::read(br#"{"id":42,"result":false}"#, &pending)
            .unwrap()
            .body
            .is_none()
    );
}
