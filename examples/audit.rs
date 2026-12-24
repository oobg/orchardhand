//! Run Apple's accessibility audit once on the app in front of a real iPhone.
//!
//! ```sh
//! OHAND_HOST=<Tailscale address> OHAND_PAIRING_FILE=<file> cargo run --example audit -- com.apple.calculator
//! ```
//!
//! Prints how many problems of each kind were found, never names or text from
//! the screen. It opens no app and changes no setting of the iPhone. The audit
//! itself may move the screen or show a border, and at the end, also after an
//! error or Ctrl-C, the focus and everything the inspector can show are cleared.
//! Stop every other `ohand` first, with `ohand stop` and by ending `ohand serve`,
//! because they use the same iPhone. Clearing up can take 90 seconds when the
//! iPhone stops answering, and Ctrl-C does not cut it short.
//! The messages are described in `docs/spec/screen-reading-protocol.md`.

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    io::Cursor,
    net::IpAddr,
    path::Path,
    time::Duration,
};

use idevice::{
    Idevice, IdeviceError, ReadWrite,
    dvt::{
        message::{AuxValue, Message},
        remote_server::RemoteServerClient,
    },
    lockdown::LockdownClient,
    rsd::RsdHandshake,
    tcp::handle::AdapterHandle,
};
use orchardhand::native::{Native, REMOTE_PAIRING_PORT};
use plist::{Dictionary, Uid, Value};
use tokio::time::{Instant, timeout};

type Socket = Box<dyn ReadWrite>;
type Failure = Box<dyn Error + Send + Sync>;

const LABEL: &str = "orchardhand";
const SERVICE: &str = "com.apple.accessibility.axAuditDaemon.remoteserver.shim.remote";
const DEVICE_INFO: &str = "com.apple.instruments.server.services.deviceinfo";
/// In front whatever the owner is looking at.
const SYSTEM: [&str; 3] = ["SpringBoard", "AccessibilityUIServer", "InputUI"];
const CONNECT: Duration = Duration::from_secs(30);
const ANSWER: Duration = Duration::from_secs(10);
const AUDIT: Duration = Duration::from_secs(90);
/// How much of an answer is read, in bytes.
const LARGEST: usize = 16 * 1024 * 1024;
/// What every value counts for, however short it is.
const VALUE: usize = 16;

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Failure> {
    let (Some(app), Ok(host), Ok(pairing)) = (
        std::env::args().nth(1),
        std::env::var("OHAND_HOST"),
        std::env::var("OHAND_PAIRING_FILE"),
    ) else {
        return Err("Set OHAND_HOST and OHAND_PAIRING_FILE, and name the app in front.".into());
    };
    let host: IpAddr = host
        .parse()
        .map_err(|_| "OHAND_HOST is not an IP address")?;
    let mut phone = timeout(CONNECT, Phone::connect(host, pairing.as_ref()))
        .await
        .map_err(|_| "the iPhone did not answer")??;
    timeout(ANSWER, phone.check_front(&app))
        .await
        .map_err(|_| "the iPhone did not say what is in front")??;

    let mut audit = Audit::new(timeout(ANSWER, phone.inspector()).await??);
    let stop = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let result = audit.run(stop).await;
    let cleared = match audit.clear().await {
        Ok(()) => true,
        // The connection may be gone, so clear over a new one.
        Err(_) => {
            drop(audit);
            clear_again(&mut phone, host, pairing.as_ref()).await
        }
    };
    if let Ok(report) = &result {
        print!("{report}");
    }
    let front = timeout(ANSWER, phone.check_front(&app)).await;
    println!(
        "same app in front afterwards: {}",
        if matches!(front, Ok(Ok(()))) {
            "yes"
        } else {
            "no, or not known"
        }
    );
    if cleared {
        println!("focus and inspector display: cleared");
    } else {
        println!(
            "WARNING: could not clear the focus and the inspector display. A border may stay."
        );
    }
    result.map(|_| ())
}

async fn clear_again(phone: &mut Phone, host: IpAddr, pairing: &Path) -> bool {
    if let Ok(Ok(socket)) = timeout(ANSWER, phone.inspector()).await
        && Audit::new(socket).clear().await.is_ok()
    {
        return true;
    }
    let Ok(Ok(new)) = timeout(CONNECT, Phone::connect(host, pairing)).await else {
        return false;
    };
    *phone = new;
    match timeout(ANSWER, phone.inspector()).await {
        Ok(Ok(socket)) => Audit::new(socket).clear().await.is_ok(),
        _ => false,
    }
}

/// One tunnel to a paired iPhone.
struct Phone {
    adapter: AdapterHandle,
    rsd: RsdHandshake,
}

impl Phone {
    async fn connect(host: IpAddr, pairing: &Path) -> Result<Self, Failure> {
        // Also checks that the address is in Tailscale, and that it is the iPhone
        // that was paired.
        let native = Native::over_network(host, REMOTE_PAIRING_PORT, pairing, None).await?;
        let (adapter, rsd) = native.into_tunnel();
        Ok(Self { adapter, rsd })
    }

    /// Fails unless the iPhone is unlocked and `app` is what the owner sees.
    async fn check_front(&mut self, app: &str) -> Result<(), Failure> {
        let mut settings: LockdownClient = self.rsd.connect(&mut self.adapter).await?;
        let locked = settings.get_value(Some("PasswordProtected"), None).await?;
        if locked.as_boolean() != Some(false) {
            return Err("the iPhone is locked, or did not say".into());
        }
        let mut client: RemoteServerClient<Socket> = self.rsd.connect(&mut self.adapter).await?;
        let mut channel = client.make_channel(DEVICE_INFO).await?;
        let ask = Value::from("runningProcesses");
        channel.call_method(Some(ask), None, true).await?;
        let list = channel.read_message().await?.data;
        if is_in_front(list.as_ref(), app) {
            Ok(())
        } else {
            Err("another app is in front, or the iPhone did not say".into())
        }
    }

    async fn inspector(&mut self) -> Result<Socket, Failure> {
        let service = self.rsd.services.get(SERVICE);
        let port = service.ok_or("the audit service is missing")?.port;
        let stream = self.adapter.connect(port).await?;
        let mut service = Idevice::new(Box::new(stream), LABEL);
        service.rsd_checkin().await?;
        Ok(service.get_socket().ok_or("the audit service closed")?)
    }
}

fn is_in_front(list: Option<&Value>, app: &str) -> bool {
    let processes = list.and_then(Value::as_array).into_iter().flatten();
    let mut in_front = processes
        .filter_map(Value::as_dictionary)
        .filter(|p| p.get("foregroundRunning").and_then(Value::as_boolean) == Some(true))
        .filter(|p| {
            let name = p.get("name").and_then(Value::as_string);
            !name.is_some_and(|name| SYSTEM.contains(&name))
        });
    let first = in_front.next();
    let id = first.and_then(|p| p.get("bundleIdentifier")?.as_string());
    id == Some(app) && in_front.next().is_none()
}

/// The audit service, on channel 0 of one connection.
struct Audit {
    client: RemoteServerClient<Socket>,
    /// The library numbers calls from 1.
    calls: u32,
}

#[derive(Debug, Default, PartialEq)]
struct Report {
    api: Option<u64>,
    time: Duration,
    /// Every kind the iPhone offers, with how many problems it found.
    found: BTreeMap<String, usize>,
    other: usize,
    /// The names of the fields in a problem, not their contents.
    fields: BTreeSet<String>,
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let total = self.found.values().sum::<usize>() + self.other;
        let time = self.time.as_secs_f64();
        writeln!(f, "problems: {total}, found in {time:.1}s")?;
        for (kind, n) in &self.found {
            writeln!(f, "{}: {n}", plain(kind))?;
        }
        if self.other > 0 {
            writeln!(f, "of a kind that was not offered: {}", self.other)?;
        }
        if let Some(api) = self.api {
            writeln!(f, "API version: {api}")?;
        }
        let fields: Vec<_> = self.fields.iter().map(|name| plain(name)).collect();
        writeln!(f, "fields of a problem: {}", fields.join(", "))
    }
}

impl Audit {
    fn new(socket: Socket) -> Self {
        Self {
            client: RemoteServerClient::new(socket),
            calls: 0,
        }
    }

    async fn run(&mut self, stop: impl Future<Output = ()>) -> Result<Report, Failure> {
        tokio::select! {
            result = self.audit() => result,
            () = stop => Err("stopped".into()),
        }
    }

    async fn audit(&mut self) -> Result<Report, Failure> {
        self.greet().await?;
        let api = self.ask("deviceApiVersion").await?.data;
        let kinds = self.ask("deviceAllSupportedAuditTypes").await?;
        // Sent back exactly as they came, whatever their format is.
        let raw = kinds.raw_data.ok_or("the iPhone offers no audits")?;
        let mut report = Report {
            api: api.as_ref().and_then(Value::as_unsigned_integer),
            ..Report::default()
        };
        for kind in strings(kinds.data.as_ref()) {
            report.found.insert(kind, 0);
        }
        if report.found.is_empty() {
            return Err("the iPhone offers no audits that can be read".into());
        }

        // The app in front, as Apple's inspector asks for.
        let target = AuxValue::archived_value(0);
        self.call("deviceSetAuditTargetPid:", vec![target], false)
            .await?;
        let began = Instant::now();
        let types = AuxValue::primitive_buffer(raw);
        let call = self
            .call("deviceBeginAuditTypes:", vec![types], true)
            .await?;
        let issues = timeout(AUDIT, self.issues(call))
            .await
            .map_err(|_| "the audit did not finish in time")??;
        report.time = began.elapsed();
        report.count(&issues);
        Ok(report)
    }

    /// Waits for the result of the audit that `call` started.
    async fn issues(&mut self, call: u32) -> Result<Value, Failure> {
        loop {
            let message = self.client.read_message(0).await?;
            match Head::of(&message) {
                Head { reply: true, .. } => {
                    if Head::of(&message).is_error_for(call) {
                        return Err("the iPhone refused the audit".into());
                    }
                }
                Head { .. } => {
                    let name = message.data.as_ref().and_then(Value::as_string);
                    if name == Some("hostDeviceDidCompleteAuditCategoriesWithAuditIssues:") {
                        let first = message.aux.and_then(|aux| aux.values.into_iter().next());
                        let Some(AuxValue::Array(bytes)) = first else {
                            return Err("the audit ended without a result".into());
                        };
                        return unarchive(&bytes).ok_or("the result cannot be read".into());
                    }
                }
            }
        }
    }

    /// Takes the focus away and turns off all that the inspector can show or
    /// watch. The last question is answered only after the rest was handled.
    async fn clear(&mut self) -> Result<(), Failure> {
        timeout(ANSWER, async {
            if self.calls == 0 {
                self.greet().await?;
            }
            let archived = |value: Value| AuxValue::archived_value(value);
            for (name, value) in [
                ("deviceHighlightIssue:", archived(Dictionary::new().into())),
                ("deviceInspectorFocusOnElement:", AuxValue::Array(null())),
                ("deviceInspectorShowVisuals:", archived(false.into())),
                ("deviceInspectorSetMonitoredEventType:", archived(0.into())),
            ] {
                self.call(name, vec![value], false).await?;
            }
            self.ask("deviceApiVersion").await?;
            Ok(())
        })
        .await?
    }

    async fn greet(&mut self) -> Result<(), IdeviceError> {
        let mut can = Dictionary::new();
        can.insert("com.apple.private.DTXConnection".into(), 1.into());
        let can = AuxValue::archived_value(can);
        self.call("_notifyOfPublishedCapabilities:", vec![can], false)
            .await?;
        Ok(())
    }

    /// Returns the number of the call, which its answer repeats.
    async fn call(
        &mut self,
        name: &str,
        arguments: Vec<AuxValue>,
        answer: bool,
    ) -> Result<u32, IdeviceError> {
        self.calls += 1;
        let arguments = (!arguments.is_empty()).then_some(arguments);
        self.client
            .call_method(0, Some(Value::from(name)), arguments, answer)
            .await?;
        Ok(self.calls)
    }

    async fn ask(&mut self, name: &str) -> Result<Message, Failure> {
        let call = self.call(name, Vec::new(), true).await?;
        let answer = timeout(ANSWER, async {
            loop {
                let message = self.client.read_message(0).await?;
                let head = Head::of(&message);
                if head.is_error_for(call) {
                    return Err(Failure::from(format!("the iPhone refused {name}")));
                }
                if head.reply && head.call == call {
                    return Ok(message);
                }
            }
        });
        answer.await.map_err(|_| format!("no answer to {name}"))?
    }
}

/// What the library reads from a message but does not hand out.
struct Head {
    call: u32,
    reply: bool,
    error: bool,
}

impl Head {
    fn of(message: &Message) -> Self {
        let head = message.message_header.serialize();
        let number = |at: usize| u32::from_le_bytes([0, 1, 2, 3].map(|i| head[at + i]));
        Self {
            call: number(16),
            reply: number(20) > 0,
            error: message.payload_header.serialize()[0] == 4,
        }
    }

    fn is_error_for(&self, call: u32) -> bool {
        self.reply && self.error && self.call == call
    }
}

impl Report {
    fn count(&mut self, issues: &Value) {
        for issue in unwrap(issues).as_array().into_iter().flatten() {
            let Some(fields) = unwrap(issue).as_dictionary() else {
                self.other += 1;
                continue;
            };
            self.fields.extend(fields.keys().cloned());
            let kind = fields.get("auditTestTypeValue_v1").map(unwrap);
            // Only names from the list of the iPhone are ever printed.
            match kind
                .and_then(Value::as_string)
                .and_then(|kind| self.found.get_mut(kind))
            {
                Some(n) => *n += 1,
                None => self.other += 1,
            }
        }
    }
}

/// The names of kinds and fields are plain words. Anything else could change what
/// the terminal shows.
fn plain(name: &str) -> String {
    let words = |c: &char| c.is_ascii_graphic() || *c == ' ';
    name.chars().filter(words).take(100).collect()
}

fn strings(list: Option<&Value>) -> Vec<String> {
    let items = list.map(unwrap).and_then(Value::as_array);
    items
        .into_iter()
        .flatten()
        .filter_map(|item| unwrap(item).as_string())
        .map(String::from)
        .collect()
}

/// Takes off the layers of `ObjectType` and `Value` around a value.
fn unwrap(value: &Value) -> &Value {
    let inner = value
        .as_dictionary()
        .filter(|d| d.contains_key("ObjectType"))
        .and_then(|d| d.get("Value"));
    inner.map_or(value, unwrap)
}

/// `NSNull` as an archive, which the library cannot write.
fn null() -> Vec<u8> {
    let uid = |n| Value::Uid(Uid::new(n));
    let dictionary = |items: Vec<(&str, Value)>| {
        Value::Dictionary(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    };
    let names = ["NSNull", "NSObject"].map(Value::from).to_vec();
    let archive = dictionary(vec![
        ("$version", 100_000.into()),
        ("$archiver", "NSKeyedArchiver".into()),
        ("$top", dictionary(vec![("root", uid(1))])),
        (
            "$objects",
            Value::Array(vec![
                "$null".into(),
                dictionary(vec![("$class", uid(2))]),
                dictionary(vec![
                    ("$classname", "NSNull".into()),
                    ("$classes", names.into()),
                ]),
            ]),
        ),
    ]);
    let mut bytes = Vec::new();
    archive
        .to_writer_binary(&mut bytes)
        .expect("writing to memory");
    bytes
}

/// Reads lists, dictionaries and plain values. Objects of other classes, such as
/// the rectangle of a problem, become a dictionary of their fields.
fn unarchive(bytes: &[u8]) -> Option<Value> {
    let archive = Value::from_reader(Cursor::new(bytes)).ok()?;
    let archive = archive.as_dictionary()?;
    let objects = archive.get("$objects")?.as_array()?;
    let root = archive.get("$top")?.as_dictionary()?.get("root")?;
    resolve(root, objects, 0, &mut LARGEST.clone())
}

/// `left` is how much may still be added.
fn resolve(value: &Value, objects: &[Value], depth: usize, left: &mut usize) -> Option<Value> {
    if depth > 64 {
        return None;
    }
    let length = match value {
        Value::String(text) => text.len(),
        Value::Data(data) => data.len(),
        _ => 0,
    };
    *left = left.checked_sub(VALUE + length)?;
    let mut next = |value: &Value| resolve(value, objects, depth + 1, left);
    let mut all = |list: &Value| -> Option<Vec<Value>> {
        let list = list.as_array()?.iter();
        list.map(&mut next).collect()
    };
    Some(match value {
        Value::Uid(uid) => next(objects.get(usize::try_from(uid.get()).ok()?)?)?,
        Value::Dictionary(object) => match (object.get("NS.keys"), object.get("NS.objects")) {
            (Some(keys), Some(values)) => {
                let keys = all(keys)?.into_iter().filter_map(Value::into_string);
                Value::Dictionary(keys.zip(all(values)?).collect())
            }
            (None, Some(values)) => Value::Array(all(values)?),
            _ => match object.get("NS.string") {
                Some(text) => next(text)?,
                None => Value::Dictionary(
                    object
                        .iter()
                        .filter(|(key, _)| *key != "$class")
                        .map(|(key, value)| Some((key.clone(), next(value)?)))
                        .collect::<Option<_>>()?,
                ),
            },
        },
        Value::Array(_) => Value::Array(all(value)?),
        plain => plain.clone(),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use idevice::{
        dvt::message::{Aux, MessageHeader, PayloadHeader},
        remote_pairing::RpPairingFile,
    };
    use tokio::io::{AsyncWriteExt, DuplexStream};

    use super::*;

    const KINDS: [&str; 3] = ["testTypeContrast", "testTypeHitRegion", "testTypeTrait"];

    #[derive(Clone, Copy, PartialEq)]
    enum Ends {
        WithIssues,
        Never,
        Refusing,
        Closing,
    }

    /// Calls by name, with the bytes of their first argument.
    type Calls = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

    /// An audit service that answers like the real one is described.
    fn pretend(ends: Ends) -> (Audit, Calls) {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let calls = Calls::default();
        tokio::spawn(serve(theirs, ends, calls.clone()));
        (Audit::new(Box::new(ours)), calls)
    }

    async fn serve(mut socket: DuplexStream, ends: Ends, calls: Calls) {
        while let Ok(message) = Message::from_reader(&mut socket).await {
            let name = message.data.as_ref().and_then(Value::as_string).unwrap();
            let argument = message.aux.as_ref().and_then(|aux| aux.values.first());
            let argument = match argument {
                Some(AuxValue::Array(bytes)) => bytes.clone(),
                _ => Vec::new(),
            };
            calls.lock().unwrap().push((name.to_owned(), argument));
            let call = Head::of(&message).call;
            // The iPhone numbers its own calls, so they can be the same as ours.
            let tell = |name: &str, argument| {
                let aux = Aux::from_values(vec![argument]);
                let head = MessageHeader::new(0, 1, call, 0, 0, false);
                let kind = PayloadHeader::method_invocation();
                Message::new(head, kind, Some(aux), Some(name.into())).serialize()
            };
            let answer = |kind: u8, data: Option<Value>| {
                let head = MessageHeader::new(0, 1, call, 1, 0, false);
                let mut bytes = Message::new(head, PayloadHeader::new(), None, data).serialize();
                bytes[32] = kind;
                bytes
            };
            let noise = || {
                let text = AuxValue::archived_value("a private name");
                tell("hostInspectorNotificationReceived:", text)
            };
            let bytes = match (name, ends) {
                ("deviceApiVersion", _) => [noise(), answer(3, Some(26.into()))].concat(),
                ("deviceAllSupportedAuditTypes", _) => {
                    let kinds = KINDS.map(Value::from).to_vec();
                    answer(3, Some(kinds.into()))
                }
                ("deviceBeginAuditTypes:", Ends::Closing) => return,
                ("deviceBeginAuditTypes:", Ends::Refusing) => answer(4, Some("no".into())),
                ("deviceBeginAuditTypes:", Ends::Never) => answer(0, None),
                ("deviceBeginAuditTypes:", Ends::WithIssues) => {
                    let done = "hostDeviceDidCompleteAuditCategoriesWithAuditIssues:";
                    let issues = AuxValue::archived_value(issues());
                    [noise(), answer(0, None), noise(), tell(done, issues)].concat()
                }
                _ => continue,
            };
            socket.write_all(&bytes).await.unwrap();
        }
    }

    fn wrapped(kind: &str, value: impl Into<Value>) -> Value {
        let mut d = Dictionary::new();
        d.insert("ObjectType".into(), kind.into());
        d.insert("Value".into(), value.into());
        d.into()
    }

    fn issues() -> Value {
        let issue = |kind: &str| {
            let mut fields = Dictionary::new();
            let kind = wrapped("passthrough", kind);
            fields.insert("auditTestTypeValue_v1".into(), kind);
            let text = wrapped("passthrough", "a private name");
            fields.insert("ElementDescription_v1".into(), text);
            wrapped("AXAuditIssue_v1", wrapped("passthrough", fields))
        };
        let kinds = [KINDS[1], KINDS[0], KINDS[1], "a private kind"];
        wrapped("passthrough", kinds.map(issue).to_vec())
    }

    fn names(calls: &Calls) -> Vec<String> {
        let calls = calls.lock().unwrap();
        calls.iter().map(|(name, _)| name.clone()).collect()
    }

    const CLEARING: [&str; 5] = [
        "deviceHighlightIssue:",
        "deviceInspectorFocusOnElement:",
        "deviceInspectorShowVisuals:",
        "deviceInspectorSetMonitoredEventType:",
        "deviceApiVersion",
    ];

    #[tokio::test]
    async fn counts_problems_by_kind_and_clears_up() {
        let (mut audit, calls) = pretend(Ends::WithIssues);
        let report = audit.run(std::future::pending()).await.unwrap();
        audit.clear().await.unwrap();

        assert_eq!(report.api, Some(26));
        let found: Vec<_> = report.found.iter().map(|(k, n)| (k.as_str(), *n)).collect();
        assert_eq!(found, [(KINDS[0], 1), (KINDS[1], 2), (KINDS[2], 0)]);
        assert_eq!(report.other, 1);
        let text = report.to_string();
        assert!(text.starts_with("problems: 4, found in "), "{text}");
        assert!(!text.contains("private"), "{text}");

        let start = [
            "_notifyOfPublishedCapabilities:",
            "deviceApiVersion",
            "deviceAllSupportedAuditTypes",
            "deviceSetAuditTargetPid:",
            "deviceBeginAuditTypes:",
        ];
        assert_eq!(names(&calls), [start, CLEARING].concat());
        let calls = calls.lock().unwrap();
        let sent = unarchive(&calls[4].1).unwrap();
        assert_eq!(sent, Value::from(KINDS.map(Value::from).to_vec()));
        assert_eq!(calls[6].1, null());
    }

    #[tokio::test(start_paused = true)]
    async fn clears_up_after_a_refusal_a_silence_and_a_stop() {
        let forever = Duration::from_secs(1000);
        for (ends, stop, why) in [
            (Ends::Refusing, forever, "the iPhone refused the audit"),
            (Ends::Never, forever, "the audit did not finish in time"),
            (Ends::Never, Duration::from_secs(5), "stopped"),
        ] {
            let (mut audit, calls) = pretend(ends);
            let result = audit.run(tokio::time::sleep(stop)).await;
            assert_eq!(result.unwrap_err().to_string(), why);
            audit.clear().await.unwrap();
            assert_eq!(names(&calls)[5..], CLEARING);
        }
    }

    #[tokio::test]
    async fn clears_over_a_new_connection_when_the_old_one_is_gone() {
        let (mut audit, _) = pretend(Ends::Closing);
        assert!(audit.run(std::future::pending()).await.is_err());
        assert!(audit.clear().await.is_err());

        let (mut audit, calls) = pretend(Ends::Never);
        audit.clear().await.unwrap();
        assert_eq!(names(&calls)[0], "_notifyOfPublishedCapabilities:");
        assert_eq!(names(&calls)[1..], CLEARING);
    }

    /// The check itself is in `Native`. This one goes through it.
    #[tokio::test]
    async fn only_tailscale_addresses_are_dialed() {
        let name = format!("ohand-audit-{}.plist", std::process::id());
        let file = std::env::temp_dir().join(name);
        let pairing = RpPairingFile::generate("test").to_bytes();
        let mut pairing: Dictionary = plist::from_bytes(&pairing).unwrap();
        // A valid key that belongs to nobody.
        let key = [vec![0x58], vec![0x66; 31]].concat();
        pairing.insert("iphone_public_key".into(), Value::Data(key));
        plist::to_file_xml(&file, &pairing).unwrap();
        for host in ["100.63.255.255", "192.0.2.1", "127.0.0.1", "2001:db8::1"] {
            let result = Phone::connect(host.parse().unwrap(), &file).await;
            let error = result.err().unwrap().to_string();
            assert!(error.contains("Tailscale IPv4 address"), "{host}: {error}");
        }
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn reads_objects_and_refuses_loops() {
        assert_eq!(unarchive(&null()), Some(Dictionary::new().into()));
        assert_eq!(unarchive(b"no"), None);
        let looped = [Value::Uid(Uid::new(0))];
        assert_eq!(resolve(&looped[0], &looped, 0, &mut LARGEST.clone()), None);
    }

    #[test]
    fn reads_only_up_to_the_limit() {
        let uid = Value::Uid(Uid::new(0));
        let text = [Value::from("x".repeat(1024 * 1024))];
        let read = |n| resolve(&vec![uid.clone(); n].into(), &text, 0, &mut LARGEST.clone());
        assert!(read(10).is_some());
        assert_eq!(read(100), None);
        let values = |n| {
            resolve(
                &vec![Value::from(1); n].into(),
                &[],
                0,
                &mut LARGEST.clone(),
            )
        };
        assert!(values(1000).is_some());
        assert_eq!(values(LARGEST / VALUE), None);
    }

    #[test]
    fn names_cannot_change_the_terminal() {
        let mut report = Report::default();
        report
            .found
            .insert("testType\n\u{1b}[2J\u{202e}Trait".into(), 1);
        report.fields.insert("Field\r\u{9b}_v1".into());
        let text = report.to_string();
        assert!(text.contains("\ntestType[2JTrait: 1\n"), "{text:?}");
        assert!(
            text.ends_with("fields of a problem: Field_v1\n"),
            "{text:?}"
        );
    }

    #[test]
    fn only_the_named_app_may_be_in_front() {
        let process = |name: &str, id: &str, front: bool| {
            let mut p = Dictionary::new();
            p.insert("name".into(), name.into());
            p.insert("bundleIdentifier".into(), id.into());
            p.insert("foregroundRunning".into(), front.into());
            Value::Dictionary(p)
        };
        let check = |more: Vec<Value>| {
            let list = [vec![process("SpringBoard", "", true)], more].concat();
            is_in_front(Some(&list.into()), "com.example.a")
        };
        let a = || process("A", "com.example.a", true);
        assert!(check(vec![a(), process("B", "com.example.b", false)]));
        assert!(!check(vec![]));
        assert!(!check(vec![process("A", "com.example.a", false)]));
        assert!(!check(vec![a(), process("B", "com.example.b", true)]));
        assert!(!check(vec![a(), process("C", "", true)]));
        assert!(!is_in_front(None, "com.example.a"));
    }
}
