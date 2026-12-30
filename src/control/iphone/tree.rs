//! Reads the whole screen as text from Apple's accessibility service.
//!
//! Written from `docs/spec/screen-reading-protocol.md` alone. The service has to
//! be told to stop at the end, whatever happened: without that, iPhones are said
//! to keep reading their own screen and to slow down. So a reading runs in a task
//! of its own, which a caller who gives up cannot cut short.

use std::{io, sync::Arc, time::Duration};

mod service;
use plist::Dictionary;
pub use service::Service;
#[cfg(test)]
use service::begin;
use time::OffsetDateTime;
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    sync::{Mutex, oneshot},
    time::{Instant, timeout, timeout_at},
};

use super::{
    archive::{Archive, Item},
    dtx::{self, Inbox, Received},
};
use crate::control::{
    TreeReading,
    tree::{RawElement, RawTree, Unread},
};

pub const SERVICE: &str = "com.apple.accessibility.axAuditDaemon.remoteAXService";
const START: &str = "clientNeedsAccessibility:";
const SCREEN: &str = "processDataFromRemoteDevice:";
const OPEN: Duration = Duration::from_secs(5);
/// On a phone, the screen came within 2 seconds.
const ANSWER: Duration = Duration::from_secs(8);
/// The usual wait from asking. On a cold service the first tree took two
/// seconds and the one with identifiers took 3.4 seconds in all.
const IDS: Duration = Duration::from_secs(3);
/// Allow the second notification to finish after a slow first one. Never
/// restart this allowance for another incomplete tree.
const AFTER_FIRST: Duration = Duration::from_secs(2);
// A quick read stops after the first dump. The phone can still be sending
// the larger second one ahead of the stop reply. Give that exchange the
// same allowance as the second dump, once, from the start of the stop.
const END: Duration = AFTER_FIRST;
const LAST_CALL: u32 = 3;

// What a phone was seen to use as keys. The others are said to mean the same, and
// unknown ones are ignored.
const NAME: [i64; 2] = [3, 33];
const VALUE: [i64; 2] = [53, 64];
const FRAME: [i64; 3] = [21, 43, 48];
const POINT: [i64; 2] = [1, 112];
const ID: [i64; 1] = [25];
const TRAITS: [i64; 1] = [77];
const HANDLE: [i64; 1] = [60];

/// The inspector shares the listener's DTX connection. A tree dump uses
/// another service and must always finish its stop exchange.
pub(super) fn identifier_question(id: u32, handle: &[u8]) -> Vec<u8> {
    use super::focus::{element, wrapped};
    use idevice::dvt::message::AuxValue;
    let mut fields = Dictionary::new();
    fields.insert(
        "AttributeNameValue_v1".into(),
        wrapped("passthrough", "Identifier"),
    );
    let attribute = wrapped("AXAuditElementAttribute_v1", wrapped("passthrough", fields));
    dtx::question_on(
        0,
        id,
        "deviceElement:valueForAttribute:",
        Some(vec![
            AuxValue::archived_value(element(handle)),
            AuxValue::archived_value(attribute),
        ]),
    )
}

pub(super) fn identifier_reply(message: &Received) -> Option<String> {
    if message.channel != 0
        || message.turn != 1
        || !message.is_plain_return()
        || message.body.len() > 4096
    {
        return None;
    }
    let archive = Archive::open(&message.body)?;
    let root = archive.root()?;
    if root.entries_up_to(2)??.len() != 2 || root.entry("ObjectType")?.text()? != "passthrough" {
        return None;
    }
    let text = root.entry("Value")?.text()?;
    (!text.is_empty() && text.len() <= 128).then(|| text.to_owned())
}

/// Serialize readings, including socket shutdown, across connections to one iPhone.
#[derive(Clone, Default)]
pub struct Turns(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    /// A failed tunnel probe is a hint to the worker to reconnect. It must
    /// never prevent a later request from trying a fresh service socket.
    tunnel_lost: bool,
    closed: bool,
}

impl Turns {
    /// A service failure alone does not require a new tunnel.
    pub fn are_stuck(&self) -> bool {
        self.0.try_lock().is_ok_and(|state| state.tunnel_lost)
    }

    /// Wait for a reading that nobody wants any more, and allow no other.
    pub async fn close(&self) {
        self.0.lock().await.closed = true;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Confirmed,
    /// The connection closed. That was the phone, unless the tunnel is gone.
    HungUp,
    Unknown,
}

/// Ask for the screen, and tell the phone to stop in every case.
async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    caller: &mut oneshot::Sender<Result<RawTree, Unread>>,
    quick: bool,
) -> (Result<RawTree, Unread>, End) {
    let mut inbox = Inbox::default();
    let mut found = None;
    let result = tokio::select! {
        result = screen(stream, &mut inbox, quick, &mut found) => result,
        () = caller.closed() => Err(Unread::Disconnected("the reading was given up".into())),
    };
    let until = Instant::now() + END;
    let end = timeout_at(until, stop(stream, &mut inbox, until)).await;
    // A screen without identifiers is better than none.
    let result = found.map_or_else(|| result.and(Err(Unread::NoData(ANSWER))), Ok);
    (result, end.unwrap_or(End::Unknown))
}

/// Leaves the best answer in `found`. It comes back early only when nothing better
/// can come.
async fn screen<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    inbox: &mut Inbox,
    quick: bool,
    found: &mut Option<RawTree>,
) -> Result<(), Unread> {
    let failed = |e: io::Error| Unread::Disconnected(e.to_string());
    let mut capabilities = Dictionary::new();
    capabilities.insert("com.apple.private.DTXConnection".into(), 1.into());
    let hello = dtx::call(1, "_notifyOfPublishedCapabilities:", capabilities, false);
    let start = dtx::call(2, START, true, false);
    let asked = Instant::now();
    let mut until = asked + ANSWER;
    send(stream, &[hello, start].concat())
        .await
        .map_err(failed)?;
    loop {
        // Messages that are there already would never let the time run out.
        if Instant::now() >= until {
            return Ok(());
        }
        let Ok(message) = timeout_at(until, inbox.next(stream)).await else {
            return Ok(());
        };
        let Some(message) = message.map_err(failed)? else {
            let why = "the iPhone closed the screen service";
            return Err(Unread::Disconnected(why.into()));
        };
        acknowledge(stream, &message).await.map_err(failed)?;
        if message.turn > 0 {
            continue;
        }
        let method = Archive::open(&message.body);
        let method = method.as_ref().and_then(Archive::root).and_then(Item::text);
        if method != Some(SCREEN) {
            continue;
        }
        // Others only say that the screen is changing.
        if let Some(argument) = message.arguments.first()
            && let Some(mut tree) = tree_from(argument).map_err(Unread::BadData)?
        {
            tree.arrived = Some(OffsetDateTime::now_utc());
            tree.took = asked.elapsed();
            if found.is_none() {
                until = until.min((asked + IDS).max(Instant::now() + AFTER_FIRST));
            }
            let is_enough = quick || tree.has_ids;
            *found = Some(tree);
            if is_enough {
                return Ok(());
            }
        }
    }
}

async fn stop<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    inbox: &mut Inbox,
    until: Instant,
) -> End {
    let hung_up = |e: io::Error| match e.kind() {
        io::ErrorKind::UnexpectedEof
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::NotConnected => End::HungUp,
        // A timeout, framing error or local I/O failure proves no peer close.
        _ => End::Unknown,
    };
    if let Err(e) = send(stream, &dtx::call(LAST_CALL, START, false, true)).await {
        if Instant::now() >= until {
            return End::Unknown;
        }
        return hung_up(e);
    }
    let mut writer_closed = false;
    loop {
        if Instant::now() >= until {
            return End::Unknown;
        }
        let next = inbox.next_checking(stream, Some(LAST_CALL)).await;
        // The reply and the timeout may have become ready together.
        if Instant::now() >= until {
            return End::Unknown;
        }
        match next {
            // A refusal is final too. Do not let a later EOF turn it into success.
            Ok(Some(message)) if message.channel == 0 && message.refuses(LAST_CALL) => {
                return End::Unknown;
            }
            Ok(Some(message)) if message.channel == 0 && message.answers(LAST_CALL) => {
                return if message.is_return() {
                    End::Confirmed
                } else {
                    End::Unknown
                };
            }
            Ok(Some(message)) => {
                if !writer_closed && let Err(e) = acknowledge(stream, &message).await {
                    if hung_up(e) != End::HungUp {
                        return End::Unknown;
                    }
                    // The phone may already have sent the rest of the stop
                    // reply behind this notification. Drain the read half
                    // under the original deadline without retrying the write.
                    writer_closed = true;
                }
            }
            _ if writer_closed && inbox.pending_reply(LAST_CALL) => return End::Unknown,
            Ok(None) => return End::HungUp,
            Err(e) if inbox.pending_reply(LAST_CALL) => {
                // On FIN the TCP adapter delivers the last bytes and then
                // reports BrokenPipe on read. As for EOF, the service must
                // still check the tunnel. A reset mid-reply is ambiguous.
                return match e.kind() {
                    io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe => End::HungUp,
                    _ => End::Unknown,
                };
            }
            Err(e) => return hung_up(e),
        }
    }
}

async fn acknowledge(stream: &mut (impl AsyncWrite + Unpin), message: &Received) -> io::Result<()> {
    if message.wants_reply {
        send(stream, &message.acknowledgement()).await?;
    }
    Ok(())
}

async fn send(stream: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> io::Result<()> {
    stream.write_all(bytes).await?;
    stream.flush().await
}

/// `None` when this is not about elements. Errors never contain what is on the
/// screen, only the kinds of things that came.
fn tree_from(bytes: &[u8]) -> Result<Option<RawTree>, String> {
    let mut archive = Archive::open(bytes).ok_or("not an archive")?;
    // Bytes inside are an archive of their own.
    while let Some(inner) = archive.root().and_then(Item::bytes) {
        if inner.len() >= bytes.len() {
            return Err("bytes".into());
        }
        archive = Archive::open(inner).ok_or("bytes in it")?;
    }
    let Some(root) = archive.root() else {
        return Ok(None);
    };
    let Some(list) = root
        .field("resultData")
        .and_then(|data| data.entry("treeDump"))
    else {
        return Ok(None);
    };
    let mut app = None;
    let mut elements = Vec::new();
    let mut has_gaps = false;
    let mut has_ids = false;
    let members = list.members().ok_or_else(|| list.shape())?;
    elements.reserve(
        members
            .size_hint()
            .1
            .unwrap_or_default()
            .saturating_sub(1)
            .min(3000),
    );
    for item in members {
        // The list has other things too, but an element is a list of numbers.
        let Some(element) = item.field("resultData").and_then(Found::from) else {
            continue;
        };
        // Next to every element, the later data has a list that only says yes or no to
        // such numbers. The first data never had one.
        if element.is_only_flags() {
            has_ids = true;
        } else if app.is_none() {
            // The first element is the app, and it fills the screen.
            app = Some(element);
        } else {
            // Release each field table as we go. Keep every element for
            // overlap, field, privacy and completeness checks.
            let raw = element.element();
            has_gaps |= element.has_gap(&raw);
            elements.push(raw);
        }
    }
    let app = app.ok_or("no elements")?;
    let size = match app.numbers::<4>(&FRAME, "NS.rectval") {
        Some([x, y, width, height])
            if x.abs() < 1.0 && y.abs() < 1.0 && width > 0.0 && height > 0.0 =>
        {
            Some((width, height))
        }
        _ => None,
    };
    Ok(Some(RawTree {
        size,
        app_name: app.text(&NAME),
        has_ids: has_ids || elements.iter().any(|e| e.identifier.is_some()),
        elements,
        has_gaps,
        ..RawTree::default()
    }))
}

/// One element, by number.
struct Found<'a> {
    slots: [Option<Item<'a>>; 12],
    flags: bool,
    odd: bool,
}

// Dense slots only for the fields consumed below. Unknown fields still
// participate in flag detection and all keys must be valid numbers.
fn slot(key: i64) -> Option<usize> {
    Some(match key {
        3 => 0,
        33 => 1,
        53 => 2,
        64 => 3,
        21 => 4,
        43 => 5,
        48 => 6,
        1 => 7,
        112 => 8,
        25 => 9,
        77 => 10,
        60 => 11,
        _ => return None,
    })
}

impl<'a> Found<'a> {
    fn from(data: Item<'a>) -> Option<Self> {
        let mut found = Self {
            slots: [None; 12],
            flags: true,
            odd: false,
        };
        let mut any = false;
        data.visit(|key, value| {
            let number = key.number()?;
            if let Some(value) = value {
                any = true;
                found.flags &= value.is_flag();
                if let Some(index) = slot(number) {
                    found.slots[index].get_or_insert(value);
                    if NAME.contains(&number) || ID.contains(&number) {
                        found.odd |= value.text().is_none();
                    }
                }
            }
            Some(())
        })?;
        any.then_some(found)
    }

    fn is_only_flags(&self) -> bool {
        self.flags
    }

    fn find<T>(&self, keys: &[i64], read: impl Fn(Item<'a>) -> Option<T>) -> Option<T> {
        keys.iter().find_map(|&key| read(self.slots[slot(key)?]?))
    }

    fn has(&self, keys: &[i64]) -> bool {
        self.find(keys, |_| Some(())).is_some()
    }

    fn text(&self, keys: &[i64]) -> Option<String> {
        self.find(keys, |item| item.text().map(str::to_owned))
    }

    fn numbers<const N: usize>(&self, keys: &[i64], field: &str) -> Option<[f64; N]> {
        self.find(keys, |item| numbers(item.field(field)?.text()?))
    }

    /// Something that is known came in a form that is not.
    fn has_gap(&self, e: &RawElement) -> bool {
        [
            (self.has(&NAME), e.name.is_some()),
            (self.has(&VALUE), e.value.is_some()),
            (self.has(&FRAME), e.frame.is_some()),
            (self.has(&TRAITS), e.traits.is_some()),
        ]
        .contains(&(true, false))
    }

    fn element(&self) -> RawElement {
        RawElement {
            name: self.text(&NAME),
            value: self
                .text(&VALUE)
                .or_else(|| self.find(&VALUE, Item::written_number)),
            identifier: self.text(&ID),
            frame: self.numbers(&FRAME, "NS.rectval"),
            point: self.numbers(&POINT, "NS.pointval"),
            traits: self.find(&TRAITS, Item::bits),
            handle: self.find(&HANDLE, |item| {
                Some(item.entry("ElementData")?.bytes()?.to_vec())
            }),
            is_odd: self.odd,
        }
    }
}

/// From text like `{{0, 0}, {420, 912}}` or `{210, 456}`.
fn numbers<const N: usize>(text: &str) -> Option<[f64; N]> {
    let mut fields = text.split(',');
    let mut numbers = [0.; N];
    for value in &mut numbers {
        let n = fields
            .next()?
            .trim_matches(|c: char| c == '{' || c == '}' || c.is_whitespace());
        *value = n.parse().ok().filter(|n: &f64| n.is_finite())?;
    }
    fields.next().is_none().then_some(numbers)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as Shared;

    use plist::{Uid, Value};
    use tokio::io::DuplexStream;

    use super::*;

    /// Builds an archive like the one a phone sends.
    struct Maker(Vec<Value>);

    impl Maker {
        fn add(&mut self, value: impl Into<Value>) -> Value {
            self.0.push(value.into());
            Value::Uid(Uid::new(self.0.len() as u64 - 1))
        }

        fn object(&mut self, fields: Vec<(&str, Value)>) -> Value {
            let fields = fields.into_iter().map(|(k, v)| (k.to_owned(), v));
            let object: Dictionary = fields.collect();
            self.add(object)
        }

        fn table(&mut self, entries: Vec<(Value, Value)>) -> Value {
            let (keys, values) = entries.into_iter().unzip::<_, _, Vec<_>, Vec<_>>();
            self.object(vec![
                ("NS.keys", Value::Array(keys)),
                ("NS.objects", Value::Array(values)),
            ])
        }

        fn point_or_rect(&mut self, field: &str, text: &str) -> Value {
            let text = self.add(text);
            self.object(vec![(field, text)])
        }

        fn element(&mut self, name: &str, rect: &str, more: Vec<(i64, Value)>) -> Value {
            let mut entries = vec![
                (3, self.add(name)),
                (21, self.point_or_rect("NS.rectval", rect)),
            ];
            entries.extend(more);
            let entries = entries.into_iter().map(|(k, v)| (self.add(k), v)).collect();
            let table = self.table(entries);
            self.object(vec![("resultData", table)])
        }

        fn dump(mut self, elements: Vec<Value>) -> Vec<u8> {
            let list = self.object(vec![("NS.objects", Value::Array(elements))]);
            let key = self.add("treeDump");
            let table = self.table(vec![(key, list)]);
            let root = self.object(vec![("resultData", table)]);
            let mut top = Dictionary::new();
            top.insert("root".into(), root);
            let mut archive = Dictionary::new();
            archive.insert("$objects".into(), Value::Array(self.0));
            archive.insert("$top".into(), Value::Dictionary(top));
            let mut bytes = Vec::new();
            plist::to_writer_binary(&mut bytes, &archive).unwrap();
            bytes
        }
    }

    #[test]
    fn fields_keep_priority_and_check_even_shadowed_keys() {
        let mut m = Maker(vec!["$null".into()]);
        let app = m.element("app", "{{0,0},{400,900}}", vec![]);
        let item = m.element(
            "first",
            "{{1,2},{3,4}}",
            vec![
                (33, "lower".into()),
                (3, true.into()),
                (53, 42.into()),
                (64, "text".into()),
            ],
        );
        let table = m.table(vec![
            (3.into(), "ignored".into()),
            ("bad".into(), true.into()),
        ]);
        let invalid = m.object(vec![("resultData", table)]);
        let tree = tree_from(&m.dump(vec![app, item, invalid]))
            .unwrap()
            .unwrap();
        assert_eq!(tree.elements.len(), 1);
        let e = &tree.elements[0];
        assert_eq!(e.name.as_deref(), Some("first"));
        assert_eq!(e.value.as_deref(), Some("text"));
        assert!(e.is_odd);
        for text in ["1", "1,2,3", "1,NaN", "inf,2"] {
            assert!(numbers::<2>(text).is_none());
        }
    }

    /// The later data has the identifiers, if the app sets any.
    pub(super) fn screen_of(is_later: bool, id: Option<&str>) -> Vec<u8> {
        let mut m = Maker(vec!["$null".into()]);
        let app = m.element("계산기", "{{0, 0}, {420, 912}}", vec![]);
        // The highest bit makes the number negative.
        let traits = m.add(i64::MIN + 33);
        let point = m.point_or_rect("NS.pointval", "{70.5, 720}");
        let (key, data) = (m.add("ElementData"), m.add(Value::Data(vec![7; 20])));
        let number = m.table(vec![(key, data)]);
        let mut more = vec![
            (77, traits),
            (1, point),
            (60, number),
            (99, Value::Boolean(true)),
        ];
        if let Some(id) = id {
            more.push((25, m.add(id)));
        }
        let five = m.element("5", "{{20, 680}, {100, 80}}", more);
        // Not an element, because it only says yes or no.
        let key = m.add(21);
        let table = m.table(vec![(key, Value::Boolean(true))]);
        let flags = m.object(vec![("resultData", table)]);
        // Not one either: its keys are not numbers.
        let (key, value) = (m.add("a"), m.add("b"));
        let table = m.table(vec![(key, value)]);
        let other = m.object(vec![("resultData", table)]);
        let mut all = vec![app, five, other];
        if is_later {
            all.insert(1, flags);
        }
        m.dump(all)
    }

    /// What the phone does once it is asked for its screen.
    #[derive(Clone, Copy, PartialEq)]
    enum Phone {
        Whole,
        /// The app sets no identifiers.
        NoneSet,
        NoIds,
        Silent,
        HangsUp,
        /// Never confirms that it stopped.
        KeepsReading,
    }

    /// Notes every start and stop.
    type Log = Arc<Shared<Vec<bool>>>;

    fn phone(how: Phone, log: &Log) -> DuplexStream {
        let (ours, mut theirs) = tokio::io::duplex(1 << 20);
        let log = log.clone();
        tokio::spawn(async move {
            let mut inbox = Inbox::default();
            while let Ok(Some(message)) = inbox.next(&mut theirs).await {
                // An answer to one of our messages has no body.
                let Some(method) = Archive::open(&message.body) else {
                    continue;
                };
                if method.root().and_then(Item::text) != Some(START) {
                    continue;
                }
                let is_start = !message.wants_reply;
                log.lock().unwrap().push(is_start);
                if !is_start {
                    if how == Phone::KeepsReading {
                        continue;
                    }
                    let done = message.acknowledgement();
                    theirs.write_all(&done).await.unwrap();
                    return;
                }
                let id = (how != Phone::NoneSet).then_some("five");
                let first = dtx::call(2, SCREEN, Value::Data(screen_of(false, None)), true);
                let second = dtx::call(3, SCREEN, Value::Data(screen_of(true, id)), false);
                let answer = match how {
                    Phone::Silent => vec![],
                    Phone::HangsUp => return,
                    Phone::NoIds => first,
                    Phone::Whole | Phone::NoneSet | Phone::KeepsReading => [first, second].concat(),
                };
                theirs.write_all(&answer).await.unwrap();
            }
        });
        ours
    }

    async fn read_from(
        how: Phone,
        log: &Log,
        turns: &Turns,
        quick: bool,
    ) -> Result<RawTree, Unread> {
        let stream = phone(how, log);
        begin(async { Ok(stream) }, async { true }, turns.clone(), quick).await
    }

    #[tokio::test(start_paused = true)]
    async fn a_confirmed_reading_does_not_wait_for_a_tunnel_probe() {
        let log = Log::default();
        let stream = phone(Phone::Whole, &log);
        let probe = std::future::pending();
        let reading = begin(async { Ok(stream) }, probe, Turns::default(), false);
        let tree = timeout(Duration::from_secs(1), reading)
            .await
            .unwrap()
            .unwrap();
        assert!(tree.has_ids && tree.has_ended);
        assert_eq!(*log.lock().unwrap(), [true, false]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_screen_comes_with_everything_and_the_phone_is_told_to_stop() {
        let (log, turns) = (Log::default(), Turns::default());
        let tree = read_from(Phone::Whole, &log, &turns, false).await.unwrap();
        assert_eq!(tree.size, Some((420.0, 912.0)));
        assert_eq!(tree.app_name.as_deref(), Some("계산기"));
        assert!(tree.has_ids && tree.has_ended && !tree.has_gaps);
        let [five] = &tree.elements[..] else {
            panic!("{tree:?}")
        };
        assert_eq!(five.name.as_deref(), Some("5"));
        assert_eq!(five.identifier.as_deref(), Some("five"));
        assert_eq!(five.frame, Some([20.0, 680.0, 100.0, 80.0]));
        assert_eq!(five.point, Some([70.5, 720.0]));
        assert_eq!(five.traits, Some(1 << 63 | 33));
        assert_eq!(five.value, None);
        assert_eq!(five.handle, Some(vec![7; 20]));
        assert_eq!(*log.lock().unwrap(), [true, false]);

        let quick = read_from(Phone::Whole, &log, &turns, true).await.unwrap();
        assert!(!quick.has_ids);
        assert_eq!(quick.elements.len(), 1);
    }

    #[test]
    fn a_name_or_identifier_in_an_unknown_form_is_told() {
        let of = |key, value: Value| {
            let mut m = Maker(vec!["$null".into()]);
            let app = m.element("a", "{{0, 0}, {420, 912}}", vec![]);
            let value = m.add(value);
            let field = m.element("City", "{{0, 0}, {9, 9}}", vec![(key, value)]);
            let tree = tree_from(&m.dump(vec![app, field])).unwrap().unwrap();
            (tree.elements[0].identifier.clone(), tree.elements[0].is_odd)
        };
        assert_eq!(of(25, "city".into()), (Some("city".into()), false));
        let data = || Value::Data(b"password".to_vec());
        assert_eq!(of(25, data()), (None, true));
        // The name has two places, and the other one is fine.
        assert_eq!(of(NAME[1], data()), (None, true));
    }

    #[tokio::test(start_paused = true)]
    async fn messages_that_wait_do_not_extend_the_time() {
        let asked = dtx::call(LAST_CALL, START, false, true);
        let asked = Inbox::default().next(&mut &asked[..]).await.unwrap();
        let confirmed = asked.unwrap().acknowledgement();
        for (time, expected) in [(Duration::ZERO, End::Unknown), (END, End::Confirmed)] {
            let (mut ours, mut theirs) = tokio::io::duplex(1 << 20);
            theirs.write_all(&confirmed).await.unwrap();
            let end = stop(&mut ours, &mut Inbox::default(), Instant::now() + time).await;
            assert!(end == expected);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_app_without_ids_is_not_waited_for() {
        let (log, turns) = (Log::default(), Turns::default());
        let began = Instant::now();
        let tree = read_from(Phone::NoneSet, &log, &turns, false)
            .await
            .unwrap();
        assert!(tree.has_ids && tree.elements[0].identifier.is_none());
        assert!(began.elapsed() < Duration::from_millis(100));
    }

    #[tokio::test(start_paused = true)]
    async fn missing_ids_are_not_waited_for_long() {
        let (log, turns) = (Log::default(), Turns::default());
        let began = Instant::now();
        let tree = read_from(Phone::NoIds, &log, &turns, false).await.unwrap();
        assert!(!tree.has_ids && tree.has_ended);
        assert!(began.elapsed() <= IDS + Duration::from_millis(100));
        assert_eq!(*log.lock().unwrap(), [true, false]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_late_first_tree_leaves_time_for_identifiers_but_only_once() {
        for ids in [true, false] {
            let (ours, mut peer) = tokio::io::duplex(1 << 16);
            let turns = Turns::default();
            let reading = begin(async { Ok(ours) }, async { true }, turns.clone(), false);
            let mut inbox = Inbox::default();
            for id in [1, 2] {
                assert_eq!(inbox.next(&mut peer).await.unwrap().unwrap().id, id);
            }
            let began = Instant::now();
            let data =
                |id, later| dtx::call(id, SCREEN, Value::Data(screen_of(later, None)), false);
            tokio::time::sleep(Duration::from_secs(2)).await;
            peer.write_all(&data(7, false)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(1400)).await;
            peer.write_all(&data(8, ids)).await.unwrap();
            let stop = inbox.next(&mut peer).await.unwrap().unwrap();
            assert_eq!(stop.id, LAST_CALL);
            let expected = if ids { 3400 } else { 4000 };
            assert_eq!(began.elapsed(), Duration::from_millis(expected));
            peer.write_all(&stop.acknowledgement()).await.unwrap();
            let tree = reading.await.unwrap();
            assert_eq!(tree.has_ids, ids);
            assert!(tree.has_ended && !turns.are_stuck());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_screen_the_phone_is_told_to_stop_too() {
        let (log, turns) = (Log::default(), Turns::default());
        let silent = read_from(Phone::Silent, &log, &turns, false).await;
        assert_eq!(silent.unwrap_err(), Unread::NoData(ANSWER));
        assert_eq!(*log.lock().unwrap(), [true, false]);
        let gone = read_from(Phone::HangsUp, &log, &turns, false).await;
        assert!(matches!(gone.unwrap_err(), Unread::Disconnected(_)));
        // The phone itself closed the service, so nothing is left running there.
        assert!(read_from(Phone::Whole, &log, &turns, false).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn a_caller_who_leaves_does_not_leave_the_phone_reading() {
        let (log, turns) = (Log::default(), Turns::default());
        let reading = read_from(Phone::Silent, &log, &turns, false);
        let left = timeout(Duration::from_secs(1), reading).await;
        assert!(left.is_err());
        turns.close().await;
        assert_eq!(*log.lock().unwrap(), [true, false]);
        // After closing, nothing starts any more.
        assert!(read_from(Phone::Whole, &log, &turns, false).await.is_err());
        assert_eq!(log.lock().unwrap().len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_stop_is_reported_and_only_a_new_request_starts_again() {
        let (log, turns) = (Log::default(), Turns::default());
        let tree = read_from(Phone::KeepsReading, &log, &turns, false).await;
        assert!(!tree.unwrap().has_ended);
        assert!(!turns.are_stuck());
        assert_eq!(*log.lock().unwrap(), [true, false]);
        let next = read_from(Phone::Whole, &log, &turns, false).await;
        assert!(next.unwrap().has_ended);
        assert_eq!(*log.lock().unwrap(), [true, false, true, false]);
    }

    #[test]
    fn something_known_in_an_unknown_form_is_a_gap() {
        let mut m = Maker(vec!["$null".into()]);
        let app = m.element("a", "{{0, 0}, {420, 912}}", vec![]);
        let odd = m.element("b", "{{0, 0}, {nan, 912}}", vec![]);
        let tree = tree_from(&m.dump(vec![app, odd])).unwrap().unwrap();
        assert!(tree.has_gaps);
        assert_eq!(tree.elements[0].frame, None);
        assert!(tree_from(b"nothing").is_err());
    }
    #[test]
    #[ignore]
    fn perf_t3_suite_archive_and_tree_decode() {
        for n in [500, 2000] {
            let mut m = Maker(vec!["$null".into()]);
            let mut nodes = vec![m.element("Calculator", "{{0,0},{420,912}}", vec![])];
            for i in 0..n {
                let value = m.add((i + 42).to_string());
                nodes.push(m.element(
                    "button",
                    "{{2,3},{40,60}}",
                    vec![
                        (77, 1.into()),
                        (53, value),
                        (25, "key".into()),
                        (99, true.into()),
                    ],
                ));
            }
            let bytes = m.dump(nodes);
            crate::control::perf_t3(&format!("archive {n}"), || {
                let at = std::time::Instant::now();
                let tree = tree_from(std::hint::black_box(&bytes)).unwrap().unwrap();
                let elapsed = at.elapsed();
                assert_eq!(tree.elements.len(), n);
                assert!(!tree.has_gaps && tree.has_ids);
                assert_eq!(tree.elements[0].value.as_deref(), Some("42"));
                elapsed
            });
        }
    }
    #[tokio::test]
    #[ignore]
    async fn perf_t3_suite_turn() {
        let mut reply = dtx::call(42, SCREEN, true, false);
        reply[20] = 1;
        let bytes = reply.repeat(64);
        let mut times = Vec::new();
        for _ in 0..110 {
            let (mut stream, mut peer) = tokio::io::duplex(1 << 20);
            peer.write_all(&bytes).await.unwrap();
            peer.shutdown().await.unwrap();
            let at = std::time::Instant::now();
            let result = screen(&mut stream, &mut Inbox::default(), true, &mut None).await;
            times.push(at.elapsed());
            assert!(matches!(result, Err(Unread::Disconnected(_))));
        }
        let mut times = times.into_iter();
        crate::control::perf_t3("turn 64", || times.next().unwrap());
    }
}

#[cfg(test)]
mod stop_reply;
#[cfg(test)]
mod transport;
