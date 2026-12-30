//! The messages of the inspector service, as in
//! `docs/spec/web-inspector-protocol.md`, sections 2 to 4. Only the check-in was
//! seen on our own iPhone. The rest is reported by others or a guess.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
    time::Duration,
};

use plist::{Dictionary, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

use super::Socket;
use crate::{
    bounded,
    phone::{Error, Result},
};

const LABEL: &str = "orchardhand";
/// What is read of one message. Larger ones are dropped while they arrive.
const LARGEST: usize = 16 * 1024 * 1024;
/// Nothing the iPhone sends is larger, so it would be out of step.
const IMPOSSIBLE: usize = 128 * 1024 * 1024;
/// What a message may become once it is read.
const MOST: usize = 2 * LARGEST;
/// The two answers to the check-in are small.
const CHECK_IN: usize = 64 * 1024;
const MOST_TAGS: usize = 500;
const PIECE: usize = 64 * 1024;
const SEND: Duration = Duration::from_secs(10);

const PARTIAL: &str = "WIRPartialMessageKey";
const FINAL: &str = "WIRFinalMessageKey";

/// Names that are kept because nobody knows them.
const MOST_NAMES: usize = 50;
/// The selectors and keys of the specification, also those that are not used.
const KNOWN: [&str; 32] = [
    "__argument",
    "__selector",
    PARTIAL,
    FINAL,
    "_rpc_applicationConnected:",
    "_rpc_applicationDisconnected:",
    "_rpc_applicationSentData:",
    "_rpc_applicationSentListing:",
    "_rpc_applicationUpdated:",
    "_rpc_reportConnectedApplicationList:",
    "_rpc_reportConnectedDriverList:",
    "_rpc_reportCurrentState:",
    "_rpc_reportSetup:",
    "WIRApplicationBundleIdentifierKey",
    "WIRApplicationDictionaryKey",
    "WIRApplicationIdentifierKey",
    "WIRApplicationNameKey",
    "WIRAutomationAvailabilityKey",
    "WIRConnectionIdentifierKey",
    "WIRDestinationKey",
    "WIRHasLocalDebuggerKey",
    "WIRHostApplicationIdentifierKey",
    "WIRIsApplicationActiveKey",
    "WIRIsApplicationProxyKey",
    "WIRListingKey",
    "WIRMessageDataKey",
    "WIRMessageDataTypeKey",
    "WIROverrideNameKey",
    "WIRPageIdentifierKey",
    "WIRTitleKey",
    "WIRTypeKey",
    "WIRURLKey",
];

/// It is not known yet which one the iPhone wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    Plain,
    Wrapped,
}

pub(super) enum Incoming {
    Message(Relay),
    /// It was dropped.
    TooLarge,
    /// It could not be read.
    Broken,
}

pub(super) struct Relay {
    pub selector: String,
    pub argument: Dictionary,
}

impl Relay {
    fn of(value: Value) -> Option<Self> {
        let mut message = value.into_dictionary()?;
        Some(Self {
            selector: message.remove("__selector")?.into_string()?,
            argument: message
                .remove("__argument")
                .map_or_else(|| Some(Dictionary::new()), Value::into_dictionary)?,
        })
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.argument.get(key)?.as_string()
    }
}

/// One connection to the service.
pub(super) struct Wire {
    socket: Socket,
    form: Form,
    piece: Vec<u8>,
    /// What arrived and was not read yet.
    waiting: Vec<u8>,
    cursor: usize,
    /// How much of a message that is too large is still to come.
    skip: usize,
    /// The beginning of a message that comes in parts.
    parts: Vec<u8>,
    /// The parts became too large, so the rest of them is dropped as well.
    parts_dropped: bool,
    pub unfamiliar: BTreeSet<String>,
}

impl Wire {
    /// Checks in, which every service of the tunnel wants first.
    pub async fn new(socket: Socket, form: Form) -> Result<Self> {
        let mut wire = Self {
            socket,
            form,
            piece: vec![0; PIECE],
            waiting: Vec::new(),
            cursor: 0,
            skip: 0,
            parts: Vec::new(),
            parts_dropped: false,
            unfamiliar: BTreeSet::new(),
        };
        let request = dictionary([
            ("Label", LABEL.into()),
            ("ProtocolVersion", "2".into()),
            ("Request", "RSDCheckin".into()),
        ]);
        let mut bytes = Vec::new();
        Value::from(request)
            .to_writer_xml(&mut bytes)
            .expect("writing to memory");
        wire.write(&bytes).await?;
        for expected in ["RSDCheckin", "StartService"] {
            let answer = loop {
                match wire.frame(CHECK_IN) {
                    Some(Ok(Some(frame))) => break frame,
                    Some(_) => return Err(broken()),
                    None => wire.fill().await?,
                }
            };
            let answer = small(&wire.waiting[answer]).ok_or_else(broken)?;
            let request = answer.get("Request").and_then(Value::as_string);
            if answer.contains_key("Error") || request != Some(expected) {
                return Err(Error::Device("the inspector service did not start".into()));
            }
        }
        Ok(wire)
    }

    /// Nothing is lost when this is dropped before it is done.
    pub async fn next(&mut self) -> Result<Incoming> {
        loop {
            match self.frame(LARGEST) {
                Some(Ok(Some(frame))) => {
                    if let Some(incoming) = self.read(frame) {
                        return Ok(incoming);
                    }
                }
                Some(Ok(None)) => return Ok(Incoming::TooLarge),
                Some(Err(e)) => return Err(e),
                None => self.fill().await?,
            }
        }
    }

    pub async fn send(
        &mut self,
        selector: &str,
        argument: impl IntoIterator<Item = (&'static str, Value)>,
    ) -> Result<()> {
        let binary = |value: Dictionary| {
            let mut bytes = Vec::new();
            Value::from(value)
                .to_writer_binary(&mut bytes)
                .expect("writing to memory");
            bytes
        };
        let argument = dictionary(argument).into();
        let message = [("__selector", selector.into()), ("__argument", argument)];
        let mut bytes = binary(dictionary(message));
        if self.form == Form::Wrapped {
            bytes = binary(dictionary([(FINAL, Value::Data(bytes))]));
        }
        self.write(&bytes).await
    }

    async fn write(&mut self, body: &[u8]) -> Result<()> {
        let length = u32::try_from(body.len()).map_err(|_| broken())?;
        let bytes = [&length.to_be_bytes(), body].concat();
        let writing = async {
            self.socket.write_all(&bytes).await?;
            self.socket.flush().await
        };
        match timeout(SEND, writing).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(lost()),
        }
    }

    /// Waits for more bytes.
    async fn fill(&mut self) -> Result<()> {
        let read = self.socket.read(&mut self.piece).await;
        let n = read.map_err(|_| lost())?;
        if n == 0 {
            return Err(lost());
        }
        let skipped = n.min(self.skip);
        self.skip -= skipped;
        // Compact only when an incomplete frame needs more input.
        if self.cursor != 0 {
            self.waiting.copy_within(self.cursor.., 0);
            self.waiting.truncate(self.waiting.len() - self.cursor);
            self.cursor = 0;
        }
        self.waiting.extend_from_slice(&self.piece[skipped..n]);
        Ok(())
    }

    /// The next message among the bytes that arrived. `Ok(None)` stands for one
    /// that is larger than `most`.
    fn frame(&mut self, most: usize) -> Option<Result<Option<std::ops::Range<usize>>>> {
        let waiting = &self.waiting[self.cursor..];
        let head = waiting.first_chunk::<4>()?;
        let length = u32::from_be_bytes(*head) as usize;
        if length == 0 || length > IMPOSSIBLE {
            return Some(Err(broken()));
        }
        if length > most {
            let here = (waiting.len() - 4).min(length);
            self.cursor += 4 + here;
            self.skip = length - here;
            return Some(Ok(None));
        }
        waiting.get(4..4 + length)?;
        let frame = self.cursor + 4..self.cursor + 4 + length;
        self.cursor = frame.end;
        Some(Ok(Some(frame)))
    }

    /// `None` for a part of a message, when more are to come.
    fn read(&mut self, frame: std::ops::Range<usize>) -> Option<Incoming> {
        let Some(Value::Dictionary(mut message)) = bounded::read(&self.waiting[frame], MOST) else {
            return Some(Incoming::Broken);
        };
        let part = |value| match value {
            Value::Data(part) => Some(part),
            _ => None,
        };
        let message = if let Some(value) = message.remove(PARTIAL) {
            let Some(part) = part(value) else {
                return Some(Incoming::Broken);
            };
            self.add(&part);
            return None;
        } else if let Some(value) = message.remove(FINAL) {
            let Some(part) = part(value) else {
                return Some(Incoming::Broken);
            };
            self.add(&part);
            let whole = std::mem::take(&mut self.parts);
            if std::mem::take(&mut self.parts_dropped) {
                return Some(Incoming::TooLarge);
            }
            bounded::read(&whole, MOST)
        } else {
            Some(message.into())
        };
        if let Some(message) = message.as_ref().and_then(Value::as_dictionary) {
            self.look_at(message);
        }
        let message = message.and_then(Relay::of);
        Some(message.map_or(Incoming::Broken, Incoming::Message))
    }

    /// Keeps the names that are not known. Some of the known ones are a guess, so
    /// this shows what the iPhone uses in their place.
    fn look_at(&mut self, message: &Dictionary) {
        self.look_at_names(message);
        if let Some(selector) = message.get("__selector").and_then(Value::as_string) {
            self.look_at_name(selector);
        }
        let Some(argument) = message.get("__argument").and_then(Value::as_dictionary) else {
            return;
        };
        self.look_at_names(argument);
        // The keys of these are numbers of applications and pages.
        for list in ["WIRApplicationDictionaryKey", "WIRListingKey"] {
            let items = argument.get(list).and_then(Value::as_dictionary);
            for item in items.into_iter().flat_map(Dictionary::values) {
                if let Some(item) = item.as_dictionary() {
                    self.look_at_names(item);
                }
            }
        }
    }

    fn look_at_names(&mut self, names: &Dictionary) {
        for name in names.keys() {
            self.look_at_name(name);
        }
    }

    fn look_at_name(&mut self, name: &str) {
        if KNOWN.contains(&name) || self.unfamiliar.len() >= MOST_NAMES {
            return;
        }
        // Anything else is not a name, and could be something private.
        let plain = |b: u8| b.is_ascii_alphabetic() || matches!(b, b'_' | b':');
        let is_plain = name.len() <= 80 && name.bytes().all(plain);
        let name = if is_plain { name } else { "(not a plain name)" };
        self.unfamiliar.insert(name.to_owned());
    }

    fn add(&mut self, part: &[u8]) {
        if self.parts.len() + part.len() > LARGEST {
            self.parts_dropped = true;
            self.parts = Vec::new();
        }
        if !self.parts_dropped {
            self.parts.extend_from_slice(part);
        }
    }
}

/// An answer to the check-in, which may have either format.
fn small(bytes: &[u8]) -> Option<Dictionary> {
    if bytes.starts_with(b"bplist") {
        return bounded::read(bytes, CHECK_IN)?.into_dictionary();
    }
    let tags = bytes.iter().filter(|byte| **byte == b'<').count();
    if tags > MOST_TAGS {
        return None;
    }
    let value = Value::from_reader_xml(Cursor::new(bytes)).ok()?;
    value.into_dictionary()
}

pub(super) fn dictionary(items: impl IntoIterator<Item = (&'static str, Value)>) -> Dictionary {
    let items = items
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value));
    items.collect::<BTreeMap<_, _>>().into_iter().collect()
}

fn broken() -> Error {
    Error::Connect("the inspector service sent something that cannot be read".into())
}

pub(super) fn lost() -> Error {
    Error::Connect("the connection to the inspector service was lost".into())
}

#[cfg(test)]
#[test]
#[ignore]
fn perf_t4_suite_network_wire_envelope() {
    let message =
        br#"{"method":"Network.dataReceived","params":{"requestId":"42","dataLength":42}}"#;
    let data = [&(message.len() as u32).to_be_bytes()[..], message]
        .concat()
        .repeat(512);
    let mut samples = vec![];
    for i in 0..110 {
        let mut wire = Wire {
            socket: Box::new(tokio::io::duplex(1).0),
            form: Form::Plain,
            piece: vec![],
            cursor: 0,
            waiting: Vec::with_capacity(data.len()),
            skip: 0,
            parts: vec![],
            parts_dropped: false,
            unfamiliar: BTreeSet::new(),
        };
        let pending = std::collections::HashMap::new();
        let mut log = super::Log::default();
        let mut hider = super::Hider::new();
        let start = std::time::Instant::now();
        let mut count = 0;
        for chunk in std::hint::black_box(&data).chunks(16381) {
            wire.waiting.extend_from_slice(chunk);
            while let Some(frame) = wire.frame(LARGEST) {
                let frame = frame.unwrap().unwrap();
                let head = super::Envelope::read(&wire.waiting[frame], &pending).unwrap();
                std::hint::black_box(
                    log.take(
                        "42",
                        head.header.method.as_ref().unwrap(),
                        head.event,
                        &mut hider,
                    )
                    .unwrap(),
                );
                count += 1;
            }
        }
        assert_eq!(count, 512);
        if i >= 10 {
            samples.push(start.elapsed());
        }
    }
    crate::cli::wire::timings("network", samples);
}
