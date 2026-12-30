//! DTX messages, as far as reading the screen and hearing from it need them.
//!
//! Sending uses the library. Receiving is done here, because the library hides
//! the numbers that match an answer to its question, and because giving up on a
//! read must not lose the place in the stream.

use std::{collections::HashMap, io};

use hyper::body::Bytes;
use idevice::dvt::message::{Aux, AuxValue, Message, MessageHeader, PayloadHeader};
use plist::Value;
use tokio::io::{AsyncRead, AsyncReadExt};

const HEADER: usize = 32;
const START: u32 = 0x1F3D_5B79;
/// The Home Screen is said to take about half a megabyte.
const LARGEST: usize = 32 << 20;
/// How many messages may be on their way in pieces at once.
const MOST_IN_PIECES: usize = 64;
const FAILED: u32 = 4;

/// A method call on the channel that is always there.
pub fn call(id: u32, method: &str, argument: impl Into<Value>, wants_reply: bool) -> Vec<u8> {
    Message::new(
        MessageHeader::new(0, 1, id, 0, 0, wants_reply),
        PayloadHeader::method_invocation(),
        Some(Aux::from_values(vec![AuxValue::archived_value(argument)])),
        Some(Value::from(method)),
    )
    .serialize()
}

/// The same without an argument. It always wants an answer.
pub fn question(id: u32, method: &str) -> Vec<u8> {
    question_on(0, id, method, None)
}

/// On a channel that was opened before, or on the one that is always there.
pub fn question_on(
    channel: u32,
    id: u32,
    method: &str,
    arguments: Option<Vec<AuxValue>>,
) -> Vec<u8> {
    Message::new(
        MessageHeader::new(0, 1, id, 0, channel.cast_signed(), true),
        PayloadHeader::method_invocation(),
        arguments.map(Aux::from_values),
        Some(Value::from(method)),
    )
    .serialize()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Received {
    pub id: u32,
    /// 0 for something the phone says on its own, more for an answer.
    pub turn: u32,
    pub(super) channel: u32,
    pub wants_reply: bool,
    kind: u32,
    /// Exact framing and no auxiliary data, including non-byte arguments.
    plain: bool,
    /// The arguments that are bytes. Those are the only ones used here.
    pub arguments: Vec<Bytes>,
    /// The method name, still archived.
    pub body: Bytes,
}

impl Received {
    /// Acknowledgement or a return value. An invocation or unknown payload
    /// type cannot confirm that a screen reading stopped.
    pub(super) fn is_return(&self) -> bool {
        RETURNS.contains(&self.kind)
    }

    pub(super) fn is_plain_return(&self) -> bool {
        self.plain && self.is_return()
    }

    pub fn answers(&self, id: u32) -> bool {
        self.turn > 0 && self.id == id && self.kind != FAILED
    }

    /// The iPhone answered that it failed.
    pub fn refuses(&self, id: u32) -> bool {
        self.turn > 0 && self.id == id && self.kind == FAILED
    }

    /// Says that the message came, and nothing more.
    pub fn acknowledgement(&self) -> Vec<u8> {
        let header = MessageHeader::new(0, 1, self.id, self.turn + 1, self.channel as i32, false);
        Message::new(header, PayloadHeader::new(), None, None).serialize()
    }
}

struct Pieces {
    data: Vec<u8>,
    count: u32,
    plain: bool,
    next: Option<u32>,
    length: usize,
    next_entry: usize,
}

const RETURNS: [u32; 2] = [0, 3];

/// Compare even the low bytes of an unfinished little-endian field.
fn agrees(bytes: &[u8], at: usize, expected: &[u8]) -> bool {
    bytes
        .get(at..)
        .is_none_or(|rest| rest.starts_with(expected) || expected.starts_with(rest))
}

/// An argument area needs a 16-byte header and each entry needs at least
/// a four-byte type. A low byte of 1 can still mean 257, if that would fit.
fn possible_arguments(prefix: &[u8], remaining: usize) -> bool {
    let bytes = prefix.get(4..).unwrap_or_default();
    let n = bytes.len().min(4);
    let mut word = [0; 4];
    word[..n].copy_from_slice(&bytes[..n]);
    let low = u32::from_le_bytes(word) as usize;
    let fits = |size| size <= remaining && matches!(size, 0 | 16 | 20 | 24..);
    fits(low) || (n < 4 && fits(low + (1 << (8 * n))))
}

/// The tag, the width of its header and the size of its value.
fn entry_layout(bytes: &[u8]) -> Option<(u32, usize, usize)> {
    let kind = u32_at(bytes, 0)?;
    let (width, size) = match kind {
        0x0A => (4, 0), // Takes the place of a key.
        0x01 | 0x02 => (8, u32_at(bytes, 4)? as usize),
        0x03 => (4, 4),
        0x06 | 0x09 => (4, 8),
        _ => return None,
    };
    Some((kind, width, size))
}

/// Read a header across a fragment boundary without joining the entire
/// message. Unknown high bytes of a length can only increase it.
fn header_at<const N: usize>(before: &[u8], data: &[u8], at: usize) -> [u8; N] {
    let earlier = before.get(at..).unwrap_or_default();
    let current = &data[at.saturating_sub(before.len())..];
    let mut header = [0; N];
    for (out, byte) in header.iter_mut().zip(earlier.iter().chain(current)) {
        *out = *byte;
    }
    header
}

/// A FIN can truncate a reply. Never let it hide a refusal or an impossible
/// length already visible in the payload header, even across DTX fragments.
fn check_reply_prefix(
    prior: Option<&mut Pieces>,
    length: usize,
    data: &[u8],
    next_entry: &mut usize,
) -> io::Result<()> {
    let (before, length, next) = match prior {
        Some(p) => (&p.data[..], p.length, &mut p.next_entry),
        None => (&[][..], length, next_entry),
    };
    let received = before.len() + data.len();
    let headers = header_at::<32>(before, data, 0);
    let prefix = &headers[..received.min(headers.len())];
    let remaining = length
        .checked_sub(16)
        .ok_or_else(|| broken("short reply"))?;
    if !RETURNS
        .iter()
        .any(|kind| agrees(prefix, 0, &kind.to_le_bytes()))
        || !possible_arguments(prefix, remaining)
        || !agrees(prefix, 8, &(remaining as u32).to_le_bytes())
    {
        return Err(broken("invalid reply payload"));
    }
    let Some(args) = u32_at(prefix, 4).filter(|&n| n != 0) else {
        return Ok(());
    };
    let entries = (args - 16) as usize;
    if !agrees(prefix, 24, &(entries as u64).to_le_bytes()) {
        return Err(broken("invalid reply argument length"));
    }
    // Resume at the next tag, skipping values without copying them. Only
    // an unfinished entry header needs another look on the next read.
    while *next < entries && 32 + *next < received {
        let at = 32 + *next;
        let header = header_at::<8>(before, data, at);
        let (_, width, size) =
            entry_layout(&header).ok_or_else(|| broken("invalid reply argument tag"))?;
        let left = (entries - *next)
            .checked_sub(width)
            .and_then(|n| n.checked_sub(size));
        let available = received - at;
        // Before the first size byte, a variable-length value could still
        // consume a one-to-three byte remainder.
        if left.is_none() || (matches!(left, Some(1..=3)) && (width == 4 || available > 4)) {
            return Err(broken("invalid reply argument size"));
        }
        if available < width {
            break;
        }
        *next += width + size;
    }
    Ok(())
}

/// Collects bytes until a message is whole.
#[derive(Default)]
pub struct Inbox {
    bytes: Vec<u8>,
    start: usize,
    /// Entry offset for the current unfragmented stop reply.
    next_entry: usize,
    /// Messages that come in several pieces.
    pieces: HashMap<(u32, u32, u32), Pieces>,
}

impl Inbox {
    /// The next message, or `None` once the phone has closed the connection.
    /// Dropping the future keeps everything that has already come.
    pub async fn next(
        &mut self,
        stream: &mut (impl AsyncRead + Unpin),
    ) -> io::Result<Option<Received>> {
        self.next_checking(stream, None).await
    }

    /// With a stop pending, validate the complete reply on the default
    /// channel. For other messages the caller needs only the header to ACK.
    pub(super) async fn next_checking(
        &mut self,
        stream: &mut (impl AsyncRead + Unpin),
        reply: Option<u32>,
    ) -> io::Result<Option<Received>> {
        loop {
            while let Some(whole) = self.take(reply)? {
                if let Some(message) = whole {
                    return Ok(Some(message));
                }
            }
            // Preserve EOF even in the middle of a reply. Only the service
            // that sent the request knows whether a peer close is expected.
            // Only an incomplete tail can move, once per refill.
            if self.start != 0 {
                self.bytes.copy_within(self.start.., 0);
                self.bytes.truncate(self.bytes.len() - self.start);
                self.start = 0;
            }
            if stream.read_buf(&mut self.bytes).await? == 0 {
                return Ok(None);
            }
        }
    }

    /// Until the channel is complete a reset can still have cut off this
    /// reply. Exclude only frames whose available bytes rule it out.
    pub(super) fn pending_reply(&self, id: u32) -> bool {
        let bytes = &self.bytes[self.start..];
        self.pieces
            .keys()
            .any(|&(number, turn, channel)| number == id && turn > 0 && channel == 0)
            || (!bytes.is_empty()
                && agrees(bytes, 16, &id.to_le_bytes())
                && u32_at(bytes, 20) != Some(0)
                && agrees(bytes, 24, &0_u32.to_le_bytes()))
    }

    /// Take one piece out of the buffer. The outer `None` means that more bytes
    /// have to come, and the inner one that the piece did not complete a message.
    fn take(&mut self, reply: Option<u32>) -> io::Result<Option<Option<Received>>> {
        let bytes = &self.bytes[self.start..];
        if reply.is_none() && bytes.len() < HEADER {
            return Ok(None);
        }
        if !agrees(bytes, 0, &START.to_le_bytes())
            || !agrees(bytes, 4, &(HEADER as u32).to_le_bytes())
        {
            return Err(broken("not the start of a message"));
        }
        let word = |at| u32_at(bytes, at).unwrap_or_default();
        if bytes.len() < 12 {
            return Ok(None);
        }
        let (piece, pieces) = (word(8) & 0xFFFF, word(8) >> 16);
        if reply.is_some() && piece >= pieces {
            return Err(broken("invalid reply fragment"));
        }
        let Some(length) = u32_at(bytes, 12).map(|n| n as usize) else {
            return Ok(None);
        };
        if length > LARGEST {
            return Err(broken("too large"));
        }
        if reply.is_some() && piece == 0 && length < 16 {
            return Err(broken("short reply"));
        }
        if bytes.len() < 28 {
            return Ok(None);
        }
        let (id, turn, channel) = (word(16), word(20), word(24));
        // A service close may interrupt a valid stop reply. Reject a bad
        // header before waiting for a body the peer may never send.
        let key = (id, turn, channel);
        let checked = reply == Some(id) && turn > 0 && channel == 0;
        if checked {
            match (piece, self.pieces.get(&key)) {
                (0, None) => {}
                (_, Some(prior)) if prior.next == Some(piece) && prior.count == pieces => {
                    let total = prior.data.len() + length;
                    if total > prior.length || (piece + 1 == pieces && total != prior.length) {
                        return Err(broken("wrong reply length"));
                    }
                }
                _ => return Err(broken("unexpected reply fragment")),
            }
            if ![0_u32, 1]
                .iter()
                .any(|n| agrees(bytes, 28, &n.to_le_bytes()))
            {
                return Err(broken("invalid reply flag"));
            }
        }
        if bytes.len() < HEADER {
            return Ok(None);
        }
        let wants_reply = word(28) == 1;
        let mut plain = word(28) == 0 && piece < pieces;
        // The first of several pieces is only a header, for the length of all.
        let is_announcement = pieces > 1 && piece == 0;
        let end = HEADER + if is_announcement { 0 } else { length };
        if checked && !is_announcement && (piece + 1 < pieces || bytes.len() < end) {
            let data = &bytes[HEADER..end.min(bytes.len())];
            check_reply_prefix(
                self.pieces.get_mut(&key),
                length,
                data,
                &mut self.next_entry,
            )?;
        }
        if bytes.len() < end {
            return Ok(None);
        }
        let fragment = &bytes[HEADER..end];
        self.start += end;

        self.next_entry = 0;
        let joined = if pieces > 1 {
            let so_far = self.pieces.entry(key).or_insert_with(|| Pieces {
                data: Vec::new(),
                count: pieces,
                plain,
                next: Some(0),
                length,
                next_entry: 0,
            });
            // Once out of order, even a later piece with the right number
            // cannot repair the sequence.
            so_far.next =
                (so_far.next == Some(piece) && pieces == so_far.count).then_some(piece + 1);
            so_far.plain &= plain;
            so_far.data.extend_from_slice(fragment);
            let all: usize = self.pieces.values().map(|part| part.data.len()).sum();
            if all > LARGEST || self.pieces.len() > MOST_IN_PIECES {
                return Err(broken("too large"));
            }
            if piece + 1 < pieces {
                return Ok(Some(None));
            }
            let whole = self
                .pieces
                .remove(&key)
                .ok_or_else(|| broken("missing pieces"))?;
            plain = whole.plain && whole.next == Some(pieces) && whole.length == whole.data.len();
            Some(Bytes::from(whole.data))
        } else {
            None
        };
        let data = joined.as_deref().unwrap_or(fragment);
        // The next message starts in the right place even if this one is odd.
        // A late screen can be large. During cleanup do not parse and copy
        // its arguments again while the stop reply is waiting behind it.
        let parsed = if reply.is_some() && !checked {
            None
        } else {
            parts(data, checked, joined.as_ref())
        };
        if checked && parsed.is_none() {
            return Err(broken("invalid reply payload"));
        }
        let (kind, arguments, body) = parsed.unwrap_or_default();
        Ok(Some(Some(Received {
            id,
            turn,
            channel,
            wants_reply,
            kind,
            plain: plain && u32_at(data, 4) == Some(0) && data.len() == 16 + body.len(),
            arguments,
            body,
        })))
    }
}

type Parts = (u32, Vec<Bytes>, Bytes);

fn parts(data: &[u8], checked: bool, joined: Option<&Bytes>) -> Option<Parts> {
    // The inbox reuses its buffer. A completed fragment assembly already
    // owns exactly one message and can share it with all returned slices.
    let own = |slice: &[u8]| match joined {
        Some(bytes) => bytes.slice_ref(slice),
        None => Bytes::copy_from_slice(slice),
    };
    let kind = u32_at(data, 0)?;
    let arguments = u32_at(data, 4)? as usize;
    let total = u32_at(data, 8)? as usize;
    let rest = data.get(16..)?;
    if checked && rest.len() != total {
        return None;
    }
    let (arguments, body) = rest.get(..total)?.split_at_checked(arguments)?;
    let values = if checked && !arguments.is_empty() {
        let length = u64::from_le_bytes(arguments.get(8..16)?.try_into().ok()?);
        if length != (arguments.len() - 16) as u64 {
            return None;
        }
        byte_arguments(arguments, own)?
    } else {
        byte_arguments(arguments, own).unwrap_or_default()
    };
    Some((kind, values, own(body)))
}

fn byte_arguments(area: &[u8], own: impl Fn(&[u8]) -> Bytes) -> Option<Vec<Bytes>> {
    let mut found = Vec::new();
    // Its header only repeats the length.
    let mut rest = area.get(16..)?;
    while !rest.is_empty() {
        let (kind, width, length) = entry_layout(rest)?;
        let (value, after) = rest.get(width..)?.split_at_checked(length)?;
        if kind == 0x02 {
            found.push(own(value));
        }
        rest = after;
    }
    Some(found)
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn broken(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Cut a message into an announcement and `count` pieces.
    pub fn in_pieces(message: &[u8], count: usize) -> Vec<u8> {
        let (header, data) = message.split_at(HEADER);
        let header = |piece: usize, length: usize| {
            let mut h = header.to_vec();
            h[8..10].copy_from_slice(&(piece as u16).to_le_bytes());
            h[10..12].copy_from_slice(&(count as u16 + 1).to_le_bytes());
            h[12..16].copy_from_slice(&(length as u32).to_le_bytes());
            h
        };
        let mut all = header(0, data.len());
        for (i, chunk) in data.chunks(data.len().div_ceil(count)).enumerate() {
            all.extend(header(i + 1, chunk.len()));
            all.extend(chunk);
        }
        all
    }

    /// What the iPhone would say to this, with an archive in it.
    pub fn answer_with(message: &Received, body: &[u8]) -> Vec<u8> {
        let mut answer = message.acknowledgement();
        let length = u32::try_from(body.len()).unwrap();
        answer[12..16].copy_from_slice(&(length + 16).to_le_bytes());
        answer[HEADER + 8..HEADER + 12].copy_from_slice(&length.to_le_bytes());
        answer.extend(body);
        answer
    }

    async fn all(bytes: &[u8]) -> io::Result<Vec<Received>> {
        let (mut inbox, mut stream) = (Inbox::default(), bytes);
        let mut messages = Vec::new();
        while let Some(message) = inbox.next(&mut stream).await? {
            messages.push(message);
        }
        Ok(messages)
    }

    #[test]
    fn a_call_has_the_documented_bytes() {
        let bytes = call(7, "hello:", true, true);
        let word = |at| u32_at(&bytes, at).unwrap();
        assert_eq!(bytes[..4], [0x79, 0x5B, 0x3D, 0x1F]);
        assert_eq!((word(4), word(8)), (32, 1 << 16));
        assert_eq!(word(12) as usize, bytes.len() - HEADER);
        assert_eq!([16, 20, 24, 28].map(word), [7, 0, 0, 1]);
        // A method call, whose arguments and body fill the rest.
        assert_eq!((word(32), word(44)), (2, 0));
        assert_eq!(word(40) as usize, bytes.len() - HEADER - 16);
        assert_eq!(word(48), 496);
        assert_eq!(word(56) as usize, word(36) as usize - 16);
        assert_eq!((word(64), word(68)), (0x0A, 0x02));
    }

    #[tokio::test]
    async fn pieces_and_neighbours_come_out_whole() {
        let one = call(1, "one:", "가".repeat(500), false);
        let two = call(2, "two:", true, true);
        let whole = all(&[one.clone(), two.clone()].concat()).await.unwrap();
        assert_eq!(whole.len(), 2);
        assert_eq!(whole[0].arguments.len(), 1);
        assert!(whole[1].wants_reply && !whole[0].wants_reply);
        for count in [1, 2, 7] {
            let bytes = [in_pieces(&one, count), two.clone()].concat();
            assert_eq!(all(&bytes).await.unwrap(), whole, "{count}");
        }
    }

    #[tokio::test]
    async fn only_so_many_messages_come_in_pieces_at_once() {
        let begun = |many: u32| {
            let first = |id| {
                let whole = in_pieces(&call(id, "one:", "text", false), 2);
                let length = u32_at(&whole, HEADER + 12).unwrap() as usize;
                whole[..2 * HEADER + length].to_vec()
            };
            (1..=many).flat_map(first).collect::<Vec<_>>()
        };
        let most = MOST_IN_PIECES as u32;
        assert!(all(&begun(most)).await.unwrap().is_empty());
        assert!(all(&begun(most + 1)).await.is_err());
    }

    #[tokio::test]
    async fn giving_up_keeps_what_has_come() {
        use tokio::io::AsyncWriteExt;
        let bytes = call(1, "one:", "text", false);
        let (mut ours, mut theirs) = tokio::io::duplex(4096);
        let mut inbox = Inbox::default();
        theirs.write_all(&bytes[..40]).await.unwrap();
        let soon = std::time::Duration::from_millis(20);
        let early = tokio::time::timeout(soon, inbox.next(&mut ours)).await;
        assert!(early.is_err());
        theirs.write_all(&bytes[40..]).await.unwrap();
        assert_eq!(inbox.next(&mut ours).await.unwrap().unwrap().id, 1);
    }

    #[tokio::test]
    async fn an_answer_is_not_a_call_with_the_same_number() {
        let call = all(&call(3, "x:", true, true)).await.unwrap().remove(0);
        assert!(!call.answers(3));
        let answer = all(&call.acknowledgement()).await.unwrap().remove(0);
        assert_eq!((answer.id, answer.turn, answer.wants_reply), (3, 1, false));
        assert!(answer.answers(3) && !answer.answers(4));
        let refusal = Received {
            kind: FAILED,
            ..answer
        };
        assert!(!refusal.answers(3));
    }

    #[tokio::test]
    async fn broken_bytes_are_errors_and_odd_messages_are_not() {
        assert!(all(&[0; 64]).await.is_err());
        let mut huge = call(1, "x:", true, false);
        huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(all(&huge).await.is_err());
        // Lengths inside the message that point past its end.
        for at in [36, 40, 72] {
            let mut odd = call(1, "x:", true, false);
            odd[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            assert_eq!(all(&odd).await.unwrap()[0].arguments.len(), 0, "{at}");
        }
    }

    #[test]
    #[ignore]
    fn perf_t3_suite_dtx_framing_and_fragments() {
        let frame = call(42, "test:", "x".repeat(2048), true);
        let mut bytes = frame.repeat(64);
        bytes.extend(in_pieces(&frame, 8));
        let mut probe = Inbox {
            bytes: frame,
            ..Default::default()
        };
        let expected = probe.take(None).unwrap().unwrap().unwrap();
        bytes.extend(expected.acknowledgement());
        crate::control::perf_t3("dtx 65 + stop", || {
            let mut inbox = Inbox {
                bytes: bytes.clone(),
                ..Default::default()
            };
            let at = std::time::Instant::now();
            for _ in 0..65 {
                let msg = loop {
                    if let Some(msg) = inbox.take(None).unwrap().unwrap() {
                        break msg;
                    }
                };
                assert_eq!(msg, expected);
                std::hint::black_box(msg.acknowledgement());
            }
            assert!(inbox.take(Some(42)).unwrap().unwrap().unwrap().is_return());
            at.elapsed()
        });
    }
}
