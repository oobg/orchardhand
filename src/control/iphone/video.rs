//! Reassembles the screen stream for viewers and the local feedback decoder.
//!
//! HEVC over RTP, as RFC 7798 describes it. When a packet is lost, nothing is handed out
//! until the next key frame, because every frame builds on the one before.

use std::{collections::BTreeMap, time::Duration};

use idevice::core_device::{RtpPacket, build_keyframe_request, is_rtcp};
use tokio::time::Instant;

use super::motion::VIDEO;
use crate::control::VideoSkip;
use crate::control::watching::{Film, VideoFrame};

mod decode;
pub(super) use decode::Current;

/// Of the timestamps in a second. RFC 7798 says 90,000, but an iPhone with iOS 27.2.1
/// used this. So nothing is dated until its reports confirm it.
const TICKS: f64 = 24_000.0;
/// How far the ticks between two reports may be off, as a part of them.
const OFF: f64 = 0.02;
/// Reports closer to each other than this are not compared.
const REPORTS_APART: f64 = 0.2;
/// A report that comes this many seconds sooner after the last one than it was sent
/// shows that the last one was late, and the frames around it too.
const CATCHES_UP: f64 = 0.1;
/// A report comes every second. Without one for this long, nobody can tell.
const CONFIRMED: Duration = Duration::from_secs(5);
const SENDER_REPORT: u8 = 200;
/// A clock may run this much faster than another one.
const DRIFT: f64 = 1e-4;
/// In seconds. A picture cannot come this much faster than every report did. Then its
/// timestamp is not what it should be, or the reports are not that fast yet.
const TOO_SOON: f64 = 0.25;
/// How long to wait for a packet that others have overtaken.
pub(super) const OVERTAKEN: Duration = Duration::from_millis(100);
/// Equivalent upper bound on the sender clock, when its rate is confirmed.
pub(super) const MAX_FRAME_TICKS: i32 = TICKS as i32 * OVERTAKEN.as_millis() as i32 / 1000;
const MOST_PACKETS: usize = 2048;
const MOST_BYTES: usize = 8 << 20;
/// Between two requests for a key frame. It doubles while none comes.
const ASK_FIRST: Duration = Duration::from_millis(500);
const ASK_MAX: Duration = Duration::from_secs(8);
const OUR_NAME: &str = "ohand";

const START: [u8; 4] = [0, 0, 0, 1];
const SEVERAL: u8 = 48;
const PIECE: u8 = 49;

fn kind_of(byte: u8) -> u8 {
    (byte >> 1) & 0x3f
}

#[derive(Clone, Copy)]
pub(crate) struct Marker {
    began: Instant,
    covered: Option<Instant>,
}

impl Marker {
    pub(crate) fn proves(self, came: Instant) -> bool {
        let now = Instant::now();
        let Some(age) = now.checked_duration_since(came) else {
            return false;
        };
        self.began == came
            && age < super::STREAM_TIMEOUT
            && (age < crate::control::PAD_QUIET
                || self
                    .covered
                    .is_some_and(|at| at >= came && at <= now && now - at < CONFIRMED))
    }
}

pub struct Reel {
    film: Film,
    decoder: Option<decode::Decode>,
    /// Who asks, see [`crate::media::Stream::id`].
    id: u32,
    clock: Clock,
    /// Earliest possible start of this session, before any packets could queue.
    pub(super) requested: Option<Instant>,
    /// Local interval with a usable sender clock. The end is bounded by
    /// the latest corroborating sender report, never just arrival time.
    pub(super) dated: Option<(Instant, Instant)>,
    parameters: Parameters,
    order: Order,
    frame: Option<Frame>,
    // Receipt of the first packet in the last marker-terminated frame.
    // The decoder must have published this very picture before reuse.
    marked: Option<Instant>,
    pub(super) skip: Option<VideoSkip>,
    /// RTCP and audio never renew the media deadline.
    pub(super) last_rtp: Option<Instant>,
    /// Sender totals and distinct RTP datagrams since that report.
    reported: Option<RtpCounts>,
    // A counter mismatch or media timeout can reset the baseline without
    // changing the sender. Neither makes an old sender time new again.
    latest_ntp: Option<u64>,
    // Time of the last matching SR covering the current marker.
    covered: Option<Instant>,
    received: Received,
    octet_basis: Option<OctetBasis>,
    /// Frames before the next key frame cannot be shown.
    is_broken: bool,
    /// Who sends the video.
    sender: Option<u32>,
    begun: u64,
    wants_key: bool,
    /// The last request, and how long to wait until the next one.
    asked: Option<(Instant, Duration)>,
    requests: u8,
}

impl Reel {
    pub fn new(film: Film, id: u32) -> Self {
        Self {
            film,
            decoder: None,
            id,
            clock: Clock::default(),
            requested: None,
            dated: None,
            parameters: Parameters::default(),
            order: Order::default(),
            frame: None,
            marked: None,
            skip: Some(VideoSkip::NoPackets),
            last_rtp: None,
            reported: None,
            latest_ntp: None,
            covered: None,
            received: Received::default(),
            octet_basis: None,
            is_broken: true,
            sender: None,
            begun: 0,
            wants_key: false,
            asked: None,
            requests: 0,
        }
    }

    pub(super) fn for_taps(&mut self) -> Current {
        self.decoder.get_or_insert_default().subscribe()
    }

    // A complete chain can briefly disappear from Decode::current while
    // receiving an HEVC fragment. Never bridge a sequence hole, reset or
    // missing sender clock. Pin the first packet, not the time of resume.
    pub(super) fn launch_frame_start(&self) -> Option<Instant> {
        if self.is_broken
            || self.skip.is_some()
            || self.order.missing.is_some()
            || self.octet_basis.is_none()
            || self.clock.span.is_zero()
            || self.clock.confirmed?.0.elapsed() >= CONFIRMED
        {
            return None;
        }
        match &self.frame {
            Some(frame) if frame.is_whole && frame.open.is_some() => Some(frame.began),
            Some(_) => None,
            None => self.marked,
        }
    }

    pub(crate) fn stationary(&self) -> Option<Instant> {
        if self.is_broken || self.order.missing.is_some() || self.frame.is_some() {
            return None;
        }
        self.marked
            .filter(|came| came.elapsed() < super::STREAM_TIMEOUT)
    }

    pub(crate) fn marker(&self) -> Option<Marker> {
        Some(Marker {
            began: self.stationary()?,
            covered: self.covered,
        })
    }

    // Measure quiet from the last fragment, but keep the first packet
    // as the picture's identity. A report from before the quiet interval
    // ended could have missed a lost tail.
    pub(super) fn silent_since(&self, now: Instant) -> Option<Instant> {
        let began = self.stationary()?;
        let covered = self.covered?;
        (covered >= self.last_rtp? + crate::control::PAD_QUIET
            && covered <= now
            && now - covered < CONFIRMED)
            .then_some(began)
    }

    /// Take a packet. Gives what to send back, a request for a key frame, but only when
    /// it `may_ask`. A tap never asks for one while waiting for feedback.
    pub fn take(&mut self, datagram: &[u8], now: Instant, may_ask: bool) -> Option<Vec<u8>> {
        if is_rtcp(datagram) {
            if datagram.get(1) != Some(&SENDER_REPORT) {
                return None;
            }
            self.covered = None;
            let report = Report::parse(datagram)?;
            if self.sender == Some(report.sender) {
                let advances = self
                    .latest_ntp
                    .is_none_or(|last| report.time.wrapping_sub(last).cast_signed() > 0);
                if advances {
                    self.latest_ntp = Some(report.time);
                    self.clock.compare(report, now);
                } else {
                    self.clock = Clock::default();
                }
                // A missing tail has no later RTP sequence number to expose
                // the gap. Compare the same interval at both ends instead.
                let received = std::mem::take(&mut self.received);
                let prior = self.reported.replace(report.sent);
                let mismatch = prior.and_then(|old| {
                    report
                        .sent
                        .mismatch_since(old, received, &mut self.octet_basis)
                });
                if let Some(reason) = mismatch {
                    self.frame = None;
                    // Keep the high-water mark, but never release a queued
                    // key from the disputed interval after this report.
                    self.order.discard_pending();
                    self.breaks();
                    self.skip = Some(reason);
                } else if prior.is_some()
                    && advances
                    && self.octet_basis.is_some()
                    && self.stationary().is_some()
                {
                    // Zero deltas may confirm silence but cannot establish a byte convention.
                    self.covered = Some(now);
                }
                if self.clock.span.is_zero() {
                    self.dated = None;
                }
                if self.wants_key && may_ask {
                    return self.tick(now, true);
                }
            }
            return None;
        }
        let Some(packet) = RtpPacket::parse(datagram) else {
            self.marked = None;
            return None;
        };
        if packet.payload_type != VIDEO {
            return None;
        }
        let padding = packet.padding && packet.payload.is_empty();
        let expired = self
            .last_rtp
            .is_some_and(|last| now.duration_since(last) >= super::STREAM_TIMEOUT);
        // One negotiated video source. An unrelated SSRC must not
        // replace its sequence history, parameters or SR baseline.
        if (self.sender.is_some_and(|s| s != packet.ssrc) && !expired)
            || padding && (expired || self.sender.is_none())
        {
            return None;
        }
        // Classify before updating the deadline, sender clock or counters.
        let number = if self.sender == Some(packet.ssrc) {
            match self.order.arrival(packet.sequence_number) {
                Arrival::New(number) => number,
                Arrival::Duplicate => return None,
                Arrival::Discontinuous => {
                    self.starts_anew();
                    return if may_ask {
                        self.request(packet.ssrc, now)
                    } else {
                        None
                    };
                }
            }
        } else {
            i64::from(packet.sequence_number)
        };
        self.covered = None;
        if !padding {
            self.last_rtp = Some(now);
        }
        let new_sender = self.sender.replace(packet.ssrc) != Some(packet.ssrc);
        if new_sender {
            self.latest_ntp = None;
        }
        if new_sender || expired {
            // An empty interval after the new baseline cannot prove the
            // preceding marker. Relearn the convention on actual traffic.
            self.octet_basis = None;
            self.reported = None;
            self.received = Received::default();
            self.clock = Clock::default();
            self.parameters = Parameters::default();
            self.starts_anew();
            self.skip = Some(VideoSkip::NoKeyframe);
            // The first frame may already carry everything we need.
            self.wants_key = self.film.is_watched();
        }
        let made = if padding {
            None
        } else {
            self.clock.made(packet.timestamp, now)
        };
        self.dated = made.and_then(|estimate| {
            let end = self.clock.through(self.requested?, packet.timestamp)?;
            if end > estimate {
                return None;
            }
            let since = self
                .dated
                .filter(|&(_, last)| end >= last)
                .map_or(now, |(at, _)| at);
            Some((since, end))
        });
        if self.film.is_paused() || self.decoder.is_none() && !self.film.is_watched() {
            // The parameters may come only once, before anyone watches.
            self.parameters.note(packet.payload);
            self.starts_anew();
            self.wants_key = false;
            return None;
        }
        self.check_viewers();
        let piece = Piece {
            marker: packet.marker,
            padding,
            timestamp: packet.timestamp,
            made,
            came: now,
            payload: packet.payload,
        };
        // At startup a fragment may overtake the very first VPS. Until
        // a boundary arrives, keep both sides of the first sequence number.
        if self.order.next.is_none() && (self.decoder.is_none() || begins_sequence(packet.payload))
        {
            self.order.next = Some(number);
            if !self.order.early.is_empty() {
                self.order.early = self.order.early.split_off(&number);
            }
        }
        if self.order.next == Some(number) {
            self.order.advance(number, now);
            self.add(piece);
        } else {
            self.order.missing.get_or_insert(now);
            self.order.early.insert(
                number,
                Piece {
                    payload: piece.payload.to_vec(),
                    marker: piece.marker,
                    padding,
                    timestamp: piece.timestamp,
                    made: piece.made,
                    came: piece.came,
                },
            );
        }
        // Count once on arrival, even if reassembly must wait for a gap.
        self.received.add(packet.payload.len(), datagram.len());
        self.drain(now);
        if may_ask {
            self.request(packet.ssrc, now)
        } else {
            None
        }
    }

    fn check_viewers(&mut self) {
        let begun = self.film.begun();
        if begun != self.begun {
            self.begun = begun;
            self.wants_key = true;
            if self.skip != Some(VideoSkip::QueueReset) {
                self.asked = None;
            }
        }
    }

    // A stopped display may send no more video to drive the reorder
    // deadline or a key request deferred during input.
    pub(super) fn tick(&mut self, now: Instant, may_ask: bool) -> Option<Vec<u8>> {
        let sender = self.sender?;
        if self.film.is_paused() || now.duration_since(self.last_rtp?) >= super::STREAM_TIMEOUT {
            return None;
        }
        self.drain(now);
        if self.order.missing.is_none()
            && self
                .frame
                .as_ref()
                .is_some_and(|f| now >= f.came + OVERTAKEN)
        {
            self.frame = None;
            self.breaks();
        }
        if self.decoder.as_ref().is_some_and(decode::Decode::failed) {
            self.breaks();
            self.skip = Some(VideoSkip::DecodeError);
        }
        self.check_viewers();
        if may_ask {
            self.request(sender, now)
        } else {
            None
        }
    }

    fn drain(&mut self, now: Instant) {
        while let Some(next) = self.order.next(now) {
            match next {
                Next::Lost => {
                    self.breaks();
                    self.frame = None;
                }
                Next::Piece(piece) => self.add(piece),
            }
        }
        // A missing packet is a gap even when the input quiet period
        // or the request backoff prevents asking for a key frame.
        if self.order.missing.is_some() || self.is_broken {
            self.dated = None;
        }
        if let Some(decoder) = &mut self.decoder {
            if self.order.missing.is_some()
                || self
                    .frame
                    .as_ref()
                    .is_some_and(|f| !f.is_whole || f.open.is_some())
            {
                decoder.suspend();
            } else {
                decoder.resume();
            }
        }
    }

    fn starts_anew(&mut self) {
        self.order = Order::default();
        self.frame = None;
        self.breaks();
    }

    fn breaks(&mut self) {
        self.covered = None;
        self.dated = None;
        if !self.is_broken {
            self.asked = None;
        }
        // Clearing the frame and marker after a failed SR also makes
        // the next picture incomplete. Keep the cause until recovery.
        if !self.is_broken
            || !matches!(
                self.skip,
                Some(VideoSkip::RtcpPackets | VideoSkip::RtcpOctets)
            )
        {
            self.skip = Some(VideoSkip::PacketGap);
        }
        if let Some(decoder) = &mut self.decoder {
            decoder.reset();
        }
        self.marked = None;
        self.is_broken = true;
        self.wants_key = true;
    }

    fn add(&mut self, piece: Piece<impl AsRef<[u8]>>) {
        // Padding consumes a sequence number and counts in SR, but is
        // never a media boundary or evidence of a live picture.
        if piece.padding {
            return;
        }
        self.parameters.note(piece.payload.as_ref());
        let is_new = |frame: &Frame| frame.timestamp != piece.timestamp;
        if self.frame.as_ref().is_none_or(is_new) {
            // The first packet saved at stream startup can itself begin
            // the sequence with a delimiter or video parameter set.
            let is_whole = self.frame.is_some()
                || self.marked.take().is_some()
                || self.decoder.is_some() && begins_sequence(piece.payload.as_ref());
            if let Some(frame) = self.frame.take() {
                self.finish(frame, false);
            }
            self.frame = Some(Frame {
                timestamp: piece.timestamp,
                made: piece.made,
                began: piece.came,
                came: piece.came,
                is_whole,
                data: Vec::new(),
                parameters: Vec::new(),
                key: false,
                idr: false,
                open: None,
                bytes: 0,
            });
        }
        if let Some(frame) = &mut self.frame {
            frame.made = frame.made.min(piece.made);
            // RTP packets may be reordered before assembly.
            frame.began = frame.began.min(piece.came);
            frame.came = frame.came.max(piece.came);
            frame.is_whole &= frame.add(piece.payload.as_ref()).is_some();
        }
        // A still display may never send a following timestamp. Deliver
        // the last complete access unit without waiting for another one.
        if piece.marker
            && let Some(frame) = self.frame.take()
        {
            let began = frame.began;
            self.finish(frame, true);
            // Even a rejected frame establishes the next boundary.
            // stationary() also checks that the chain is intact.
            self.marked = Some(began);
        }
    }

    fn finish(&mut self, frame: Frame, marked: bool) {
        if !frame.is_whole || frame.open.is_some() {
            self.breaks();
            return;
        }
        for range in &frame.parameters {
            self.parameters.keep(&frame.data[range.clone()]);
        }
        let is_key = frame.key;
        // A random-access picture may still have leading pictures.
        // A fresh tap decoder must start at an IDR after losing references.
        if self.is_broken && (!is_key || self.decoder.is_some() && !frame.idr) {
            self.wants_key = true;
            return;
        }
        let data = if is_key {
            let Some(sets) = self.parameters.all() else {
                self.breaks();
                return;
            };
            (self.is_broken, self.wants_key, self.asked) = (false, false, None);
            frame.with_parameters(sets)
        } else {
            frame.data.into()
        };
        let video = VideoFrame {
            is_key,
            data,
            made: frame.made,
            came: frame.came,
        };
        if let Some(decoder) = &mut self.decoder {
            match decoder.offer(&video, frame.began, marked, frame.idr) {
                Ok(()) => self.skip = None,
                Err(reason) => {
                    // Lost references invalidate stationary evidence and require
                    // an IDR. A CRA must neither resume decoding nor cancel FIR.
                    self.breaks();
                    self.skip = Some(reason);
                }
            }
        }
        self.film.show(video);
    }

    pub(super) fn recover_queue(&mut self, now: Instant, quiet: &super::Quiet) -> Option<Vec<u8>> {
        if self.skip != Some(VideoSkip::QueueReset)
            || !quiet.may_recover(now)
            || self.film.is_paused()
            || now.duration_since(self.last_rtp?) >= super::STREAM_TIMEOUT
        {
            return None;
        }
        self.request(self.sender?, now)
    }

    fn request(&mut self, sender: u32, now: Instant) -> Option<Vec<u8>> {
        let is_due = |(at, pause): (Instant, Duration)| now >= at + pause;
        if !self.wants_key || !self.asked.is_none_or(is_due) {
            return None;
        }
        let pause = self.asked.map_or(ASK_FIRST, |(_, p)| (p * 2).min(ASK_MAX));
        self.asked = Some((now, pause));
        self.requests = self.requests.wrapping_add(1);
        Some(build_keyframe_request(
            self.id,
            OUR_NAME,
            sender,
            &[],
            self.requests,
        ))
    }
}

fn begins_sequence(payload: &[u8]) -> bool {
    let first = match payload.first().map(|&b| kind_of(b)) {
        Some(SEVERAL) => payload.get(4),
        _ => payload.first(),
    };
    first.is_some_and(|&b| matches!(kind_of(b), 32 | 35))
}

/// What the sender of the video says about its clocks (RFC 3550, 6.4.1).
#[derive(Clone, Copy)]
struct Report {
    sender: u32,
    /// Seconds in the upper half, and parts of one below.
    time: u64,
    /// The timestamp of the video at that time.
    timestamp: u32,
    sent: RtpCounts,
}

#[derive(Clone, Copy, Default)]
struct RtpCounts {
    packets: u32,
    octets: u32,
}

#[derive(Default)]
struct Received {
    packets: u32,
    payload_bytes: u32,
    packet_bytes: u32,
}

impl Received {
    fn add(&mut self, payload: usize, packet: usize) {
        self.packets = self.packets.wrapping_add(1);
        self.payload_bytes = self.payload_bytes.wrapping_add(payload as u32);
        self.packet_bytes = self.packet_bytes.wrapping_add(packet as u32);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OctetBasis {
    Payload,
    Packet,
}

impl RtpCounts {
    fn mismatch_since(
        self,
        before: Self,
        received: Received,
        basis: &mut Option<OctetBasis>,
    ) -> Option<VideoSkip> {
        // A late packet can put the receiver ahead of the sender or mask
        // a missing tail. Require both deltas to match independently, even
        // across counter wrap, before learning the octet convention.
        if self.packets.wrapping_sub(before.packets) != received.packets {
            return Some(VideoSkip::RtcpPackets);
        }
        // RFC 3550 counts payload only. iOS 27 counts the whole datagram.
        // An empty interval cannot distinguish them. Never switch midstream.
        let bytes = self.octets.wrapping_sub(before.octets);
        let observed = match (
            bytes == received.payload_bytes,
            bytes == received.packet_bytes,
        ) {
            (true, true) => return None,
            (true, false) => OctetBasis::Payload,
            (false, true) => OctetBasis::Packet,
            (false, false) => return Some(VideoSkip::RtcpOctets),
        };
        (*basis.get_or_insert(observed) != observed).then_some(VideoSkip::RtcpOctets)
    }
}

// RFC 3550 §§6.1, 6.4.1. Length counts 32-bit words minus one in
// this member, including padding, not the entire compound datagram.
fn rtcp_member(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let &[flags, kind, hi, lo] = bytes.first_chunk()?;
    if flags >> 6 != 2 || !(192..=223).contains(&kind) {
        return None;
    }
    let len = 4 * (1 + usize::from(u16::from_be_bytes([hi, lo])));
    let (mut packet, rest) = bytes.split_at_checked(len)?;
    if flags & 0x20 != 0 {
        let pad = usize::from(*packet.last()?);
        if !rest.is_empty() || pad == 0 || !pad.is_multiple_of(4) || pad > len - 4 {
            return None;
        }
        packet = &packet[..len - pad];
    }
    // ReplayKit negotiates no profile-specific report extensions.
    let blocks = usize::from(flags & 31) * 24;
    match kind {
        SENDER_REPORT if packet.len() != 28 + blocks => None,
        201 if packet.len() != 8 + blocks => None,
        _ => Some((packet, rest)),
    }
}

impl Report {
    fn parse(datagram: &[u8]) -> Option<Self> {
        let (sr, mut tail) = rtcp_member(datagram)?;
        if sr[1] != SENDER_REPORT {
            return None;
        }
        while !tail.is_empty() {
            let (member, rest) = rtcp_member(tail)?;
            if member[1] == SENDER_REPORT {
                return None;
            }
            tail = rest;
        }
        let rest = &sr[4..];
        let (sender, rest) = rest.split_first_chunk()?;
        let (time, rest) = rest.split_first_chunk()?;
        let (timestamp, rest) = rest.split_first_chunk()?;
        let (packets, rest) = rest.split_first_chunk()?;
        Some(Self {
            sender: u32::from_be_bytes(*sender),
            time: u64::from_be_bytes(*time),
            timestamp: u32::from_be_bytes(*timestamp),
            sent: RtpCounts {
                packets: u32::from_be_bytes(*packets),
                octets: u32::from_be_bytes(*rest.first_chunk()?),
            },
        })
    }
}

/// Says when a frame was made, as far as its packets tell.
///
/// Only the reports of the iPhone say how long a packet takes at least. A timestamp that
/// jumps, stands still or runs at another speed changes nothing about that. And a frame
/// never counts as made later than the last report before it, because its own timestamp
/// alone could be ahead. That is up to a second too early, which only hides more.
#[derive(Default)]
struct Clock {
    /// When the first packet came, and its timestamp.
    first: Option<(Instant, u32)>,
    /// The last timestamp, counted from the first without starting over.
    last: i64,
    /// The shortest delay of a report, compared with the first packet, and when it was
    /// seen.
    shortest: Option<(f64, Instant)>,
    /// The last one, and when it came.
    report: Option<(Report, Instant)>,
    /// When two reports last agreed that the ticks are what they should be, and when the
    /// second one was made.
    confirmed: Option<(Instant, Instant)>,
    /// Time covered by consecutive reports, for tap recovery only.
    span: Duration,
}

impl Clock {
    /// In seconds, compared with the first packet.
    fn delay(&mut self, timestamp: u32, now: Instant) -> f64 {
        let (began, first) = *self.first.get_or_insert((now, timestamp));
        let before = first.wrapping_add(self.last as u32);
        // Signed, because a packet can be overtaken.
        self.last += i64::from(timestamp.wrapping_sub(before).cast_signed());
        (now - began).as_secs_f64() - self.last as f64 / TICKS
    }

    fn shortest(&self, now: Instant) -> Option<f64> {
        let (delay, at) = self.shortest?;
        Some(delay + (now - at).as_secs_f64() * DRIFT)
    }

    fn compare(&mut self, report: Report, now: Instant) {
        let delay = self.delay(report.timestamp, now);
        let Some((before, came)) = self.report else {
            self.report = Some((report, now));
            self.shortest = Some((delay, now));
            return;
        };
        let parts = report.time.wrapping_sub(before.time).cast_signed();
        let seconds = parts as f64 / f64::from(u32::MAX);
        if (0.0..REPORTS_APART).contains(&seconds) {
            return;
        }
        self.report = Some((report, now));
        // An inconsistent pair must break coverage even if playback can continue.
        let previous = std::mem::take(&mut self.span);
        // The clock was set back, or one report overtook another.
        if seconds < 0.0 {
            return;
        }
        let ticks = report.timestamp.wrapping_sub(before.timestamp);
        let speed = f64::from(ticks.cast_signed()) / seconds;
        if (speed / TICKS - 1.0).abs() > OFF {
            // This one is the first of its kind.
            (self.confirmed, self.shortest) = (None, Some((delay, now)));
            return;
        }
        let known = self.shortest(now).map_or(delay, |known| known.min(delay));
        self.shortest = Some((known, now));
        if (now - came).as_secs_f64() < seconds - CATCHES_UP {
            self.confirmed = None;
            return;
        }
        let late = Duration::try_from_secs_f64(delay - known).ok();
        let made = late.and_then(|late| now.checked_sub(late));
        self.confirmed = made.map(|made| (now, made));
        if made.is_some() && now - came < CONFIRMED {
            // Count only time supported by both sender clocks. Allow for drift.
            let reported = parts as f64 / (f64::from(u32::MAX) + 1.0);
            let elapsed = reported.min(f64::from(ticks) / TICKS);
            self.span = previous + Duration::from_secs_f64(elapsed / (1.0 + DRIFT));
        }
    }

    /// Video and reports can share the same delay. Even the quickest arrival
    /// cannot date a frame for recovery. Start at the request and advance only
    /// by confirmed sender time, up to a report the frame has actually reached.
    fn through(&self, requested: Instant, timestamp: u32) -> Option<Instant> {
        let (report, came) = self.report?;
        if self.span.is_zero() || timestamp.wrapping_sub(report.timestamp).cast_signed() < 0 {
            return None;
        }
        requested.checked_add(self.span).filter(|end| *end <= came)
    }

    fn made(&mut self, timestamp: u32, now: Instant) -> Option<Instant> {
        let delay = self.delay(timestamp, now);
        let (_, report) = self.confirmed.filter(|(at, _)| now < *at + CONFIRMED)?;
        let late = delay - self.shortest(now)?;
        if late < -TOO_SOON {
            return None;
        }
        let made = now.checked_sub(Duration::try_from_secs_f64(late.max(0.0)).ok()?)?;
        Some(made.min(report))
    }
}

/// What a decoder needs before the first frame: the units of the types 32 to 34.
#[derive(Default)]
struct Parameters([Option<Vec<u8>>; 3]);

impl Parameters {
    fn place(unit: &[u8]) -> Option<usize> {
        let kind = kind_of(*unit.first()?);
        (32..=34).contains(&kind).then(|| usize::from(kind) - 32)
    }

    fn keep(&mut self, unit: &[u8]) {
        if let Some(place) = Self::place(unit)
            && self.0[place].as_deref() != Some(unit)
        {
            self.0[place] = Some(unit.to_vec());
        }
    }

    /// From a packet that has them whole. They are small, so they always are.
    fn note(&mut self, payload: &[u8]) {
        match payload.first().map(|byte| kind_of(*byte)) {
            Some(SEVERAL) => {
                for unit in several(payload).unwrap_or_default() {
                    self.keep(unit);
                }
            }
            Some(_) => self.keep(payload),
            None => {}
        }
    }

    fn all(&self) -> Option<[&[u8]; 3]> {
        let [a, b, c] = &self.0;
        Some([a.as_deref()?, b.as_deref()?, c.as_deref()?])
    }
}

/// The units of a packet with several, each after its length. `None` when it is cut off.
fn several(payload: &[u8]) -> Option<Vec<&[u8]>> {
    let mut rest = payload.get(2..)?;
    let mut units = Vec::new();
    while !rest.is_empty() {
        let (length, after) = rest.split_first_chunk::<2>()?;
        let (unit, after) = after.split_at_checked(u16::from_be_bytes(*length).into())?;
        units.push(unit);
        rest = after;
    }
    Some(units)
}

struct Frame {
    timestamp: u32,
    made: Option<Instant>,
    /// Earliest receipt is the input boundary, even for a fragmented frame.
    began: Instant,
    /// When its last packet came.
    came: Instant,
    is_whole: bool,
    // Build Annex B directly, retaining offsets only for parameter sets.
    data: Vec<u8>,
    parameters: Vec<std::ops::Range<usize>>,
    key: bool,
    idr: bool,
    /// A unit that came in pieces so far.
    open: Option<usize>,
    bytes: usize,
}

impl Frame {
    fn unit(&mut self, unit: &[u8]) {
        self.data.extend(START);
        let start = self.data.len();
        self.data.extend_from_slice(unit);
        self.completed(start);
    }

    fn completed(&mut self, start: usize) {
        let unit = &self.data[start..];
        if Parameters::place(unit).is_some() {
            self.parameters.push(start..self.data.len());
        } else if let Some(&first) = unit.first() {
            self.key |= (16..=23).contains(&kind_of(first));
            self.idr |= matches!(kind_of(first), 19 | 20);
        }
    }

    fn with_parameters(&self, sets: [&[u8]; 3]) -> std::sync::Arc<[u8]> {
        // A run of repeated sets can be trimmed to its canonical suffix.
        // Copy the remaining contiguous bytes directly into the shared frame.
        if let [prefix @ .., vps, sps, pps] = self.parameters.as_slice() {
            let mut offset = 0;
            let contiguous = prefix.iter().chain([vps, sps, pps]).all(|range| {
                let adjacent = range.start == offset + START.len();
                offset = range.end;
                adjacent
            });
            if contiguous
                && [vps, sps, pps]
                    .into_iter()
                    .zip(sets)
                    .all(|(range, set)| &self.data[range.clone()] == set)
            {
                return self.data[vps.start - START.len()..].into();
            }
        }
        let mut data = Vec::with_capacity(
            self.data.len() + sets.iter().map(|s| START.len() + s.len()).sum::<usize>(),
        );
        for set in sets {
            data.extend(START);
            data.extend_from_slice(set);
        }
        let mut pos = 0;
        for range in &self.parameters {
            data.extend_from_slice(&self.data[pos..range.start - START.len()]);
            pos = range.end;
        }
        data.extend_from_slice(&self.data[pos..]);
        data.into()
    }

    /// `None` when something is missing or makes no sense.
    fn add(&mut self, payload: &[u8]) -> Option<()> {
        self.bytes += payload.len();
        if self.bytes > MOST_BYTES {
            self.data = Vec::new();
            self.parameters = Vec::new();
            self.open = None;
            return None;
        }
        let kind = kind_of(*payload.first()?);
        if kind != PIECE && self.open.is_some() {
            return None;
        }
        match kind {
            SEVERAL => {
                let units = several(payload)?;
                for unit in units {
                    self.unit(unit);
                }
            }
            PIECE => {
                let (&[first, second, about], data) = payload.split_first_chunk()?;
                if data.is_empty() || about & 0xc0 == 0xc0 || about & 63 >= SEVERAL {
                    return None;
                }
                let header = [first & 0x81 | (about & 0x3f) << 1, second];
                if about & 0x80 != 0 {
                    if self.open.is_some() {
                        return None;
                    }
                    // The header of the whole unit, with its own type.
                    self.data.extend(START);
                    self.open = Some(self.data.len());
                    self.data.extend(header);
                }
                let start = self.open?;
                if self.data[start..start + 2] != header {
                    return None;
                }
                self.data.extend_from_slice(data);
                if about & 0x40 != 0 {
                    self.open = None;
                    self.completed(start);
                }
            }
            // Only marks where a frame begins, or nothing that a decoder knows.
            35 | 50.. => {}
            _ => self.unit(payload),
        }
        Some(())
    }
}

struct Piece<T = Vec<u8>> {
    marker: bool,
    padding: bool,
    timestamp: u32,
    made: Option<Instant>,
    came: Instant,
    payload: T,
}

enum Next {
    Piece(Piece),
    /// Something before the next piece never came.
    Lost,
}

/// Puts packets back into the order in which they were sent.
#[derive(Default)]
struct Order {
    next: Option<i64>,
    early: BTreeMap<i64, Piece>,
    /// Since when one is missing.
    missing: Option<Instant>,
}

enum Arrival {
    New(i64),
    Duplicate,
    Discontinuous,
}

impl Order {
    fn arrival(&self, number: u16) -> Arrival {
        if let Some(next) = self.next
            && next as u16 == number
        {
            return Arrival::New(next);
        }
        let next = self
            .next
            .or_else(|| self.early.first_key_value().map(|(&n, _)| n))
            .unwrap_or_else(|| i64::from(number));
        let ahead = number.wrapping_sub(next as u16).cast_signed();
        let index = next + i64::from(ahead);
        if usize::from(ahead.unsigned_abs()) > MOST_PACKETS {
            Arrival::Discontinuous
        } else if ahead < 0 && self.next.is_some() || self.early.contains_key(&index) {
            Arrival::Duplicate
        } else if self.early.len() >= MOST_PACKETS {
            Arrival::Discontinuous
        } else {
            Arrival::New(index)
        }
    }

    fn discard_pending(&mut self) {
        if let Some((&last, _)) = self.early.last_key_value() {
            self.next = Some(last + 1);
        }
        self.early.clear();
        self.missing = None;
    }

    fn advance(&mut self, number: i64, now: Instant) {
        self.next = Some(number + 1);
        // Another one may be missing, for less time than this one was.
        self.missing = (!self.early.is_empty()).then_some(now);
    }

    fn next(&mut self, now: Instant) -> Option<Next> {
        let since = self.missing?;
        let (&first, piece) = self.early.first_key_value()?;
        if self.next == Some(first) {
            let (_, piece) = self.early.pop_first()?;
            self.advance(first, now);
            return Some(Next::Piece(piece));
        }
        // Draining a different hole must not restart this packet's wait.
        if now < since.min(piece.came) + OVERTAKEN {
            return None;
        }
        self.next = Some(first);
        Some(Next::Lost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::watching::Viewer;

    const SETS: [[u8; 3]; 3] = [[32 << 1, 1, 7], [33 << 1, 1, 8], [34 << 1, 1, 9]];
    const KEY: u8 = 19;
    const PLAIN: u8 = 1;

    struct Phone {
        reel: Reel,
        number: u16,
        time: u32,
        now: Instant,
        asked: usize,
        is_busy: bool,
        extended: bool,
    }

    #[test]
    fn device27_distinguishes_silence_from_waiting_for_a_key() {
        let (mut phone, _) = Phone::new();
        let _frames = phone.reel.for_taps();
        assert_eq!(phone.reel.skip, Some(VideoSkip::NoPackets));
        phone.plain(0);
        assert_eq!(phone.reel.skip, Some(VideoSkip::NoKeyframe));
    }

    impl Phone {
        fn new() -> (Self, Film) {
            let film = Film::default();
            let phone = Self {
                reel: Reel::new(film.clone(), 77),
                // They soon start over.
                number: u16::MAX - 3,
                time: u32::MAX - 4000,
                now: Instant::now(),
                asked: 0,
                is_busy: false,
                extended: false,
            };
            (phone, film)
        }

        fn packet(&mut self, payload: &[u8]) -> Vec<u8> {
            let mut packet = vec![0x80, VIDEO];
            packet.extend(self.number.to_be_bytes());
            packet.extend(self.time.to_be_bytes());
            packet.extend([0, 0, 0, 5]);
            if self.extended {
                packet[0] |= 0x10;
                packet.extend([0xbe, 0xde, 0, 1, 0, 0, 0, 0]);
            }
            packet.extend(payload);
            self.number = self.number.wrapping_add(1);
            packet
        }

        fn arrives(&mut self, packet: &[u8]) {
            let request = self.reel.take(packet, self.now, !self.is_busy);
            self.asked += usize::from(request.is_some());
        }

        fn sends(&mut self, payload: &[u8]) {
            let packet = self.packet(payload);
            self.arrives(&packet);
        }

        /// A sixtieth of a second later.
        fn next_frame(&mut self) {
            self.time = self.time.wrapping_add(400);
            self.now += Duration::from_micros(16_667);
        }

        fn marked_key(&mut self) -> u32 {
            let mut octets = 0;
            let data = include_bytes!("../../serve/view/pretend-light.h265");
            let mut units = rusty_h265::nal::split_annex_b(data).into_iter().peekable();
            while let Some(unit) = units.next() {
                octets += unit.len() as u32;
                let mut packet = self.packet(unit);
                if units.peek().is_none() {
                    packet[1] |= 0x80;
                }
                self.arrives(&packet);
            }
            octets
        }

        // A genuine IDR, with HEVC filler data for a > 256 KiB burst.
        fn burst(&mut self) {
            let data = include_bytes!("../../serve/view/pretend-light.h265");
            let units = rusty_h265::nal::split_annex_b(data);
            let (idr, prefix) = units.split_last().unwrap();
            let mut packets: Vec<_> = prefix.iter().map(|u| self.packet(u)).collect();
            let mut filler = vec![0xff; 256 * 1024];
            filler[..2].copy_from_slice(&[38 << 1, 1]);
            *filler.last_mut().unwrap() = 0x80;
            let mut padding = self.packet(&[0, 2]);
            padding[0] |= 0x20;
            packets.push(padding);
            for unit in [filler.as_slice(), *idr] {
                let mut fragments = unit[2..].chunks(1197).peekable();
                let mut start = 128;
                while let Some(bytes) = fragments.next() {
                    let end = if fragments.peek().is_none() { 64 } else { 0 };
                    let mut fu = vec![PIECE << 1, 1, start | end | kind_of(unit[0])];
                    fu.extend(bytes);
                    packets.push(self.packet(&fu));
                    start = 0;
                }
            }
            packets.last_mut().unwrap()[1] |= 128;
            for group in packets.chunks(32) {
                self.arrives(&[0x80, 201, 0, 1, 0, 0, 0, 5]);
                self.arrives(group.last().unwrap());
                for packet in group.iter().rev() {
                    self.arrives(packet);
                }
            }
        }

        // The first nonempty SR interval selects one counting convention.
        fn lock_reports(&mut self, came: Instant, header: u32) {
            self.extended = true;
            self.now = came - Duration::from_millis(51);
            self.plain(7);
            self.reel.sender_report(0, 8, 497 + 8 * header);
            self.plain(8);
            self.reel.sender_report(0, 9, 500 + 9 * header);
            assert_eq!(
                self.reel.octet_basis,
                Some(if header == 0 {
                    OctetBasis::Payload
                } else {
                    OctetBasis::Packet
                })
            );
        }

        fn plain(&mut self, mark: u8) {
            self.sends(&[PLAIN << 1, 1, mark]);
            self.next_frame();
        }

        /// In two pieces.
        fn key(&mut self, mark: u8, with_sets: bool) {
            if with_sets {
                let mut packet = vec![SEVERAL << 1, 1];
                for set in SETS {
                    packet.extend([0, 3]);
                    packet.extend(set);
                }
                self.sends(&packet);
            }
            self.sends(&[PIECE << 1, 1, 0x80 | KEY, mark]);
            self.sends(&[PIECE << 1, 1, 0x40 | KEY, mark]);
            self.next_frame();
        }
    }

    // Hold the runtime's only blocking thread until the whole burst has arrived.
    fn with_stalled_decoder<T>(run: impl AsyncFnOnce(std::sync::mpsc::Sender<()>) -> T) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .max_blocking_threads(1)
            .build()
            .unwrap()
            .block_on(async {
                let (release, stall) = std::sync::mpsc::channel();
                tokio::task::spawn_blocking(move || stall.recv());
                run(release).await
            })
    }

    impl Phone {
        fn animation(&mut self, frames: usize) {
            // Portrait gray IDR followed by low-delay P pictures with consecutive POC.
            for unit in [
                &[
                    64, 1, 12, 1, 255, 255, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30, 186,
                    2, 64,
                ][..],
                &[
                    66, 1, 1, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30, 160, 66, 4, 22, 91,
                    164, 164, 194, 240, 22, 128, 128, 0, 0, 3, 0, 128, 0, 0, 30, 4,
                ],
                &[68, 1, 192, 113, 129, 18],
            ] {
                self.sends(unit);
            }
            self.pictures(0..frames);
        }

        fn pictures(&mut self, frames: std::ops::Range<usize>) {
            for i in frames {
                if i != 0 {
                    self.next_frame();
                }
                let mut packet = match i {
                    0 => self.packet(&[40, 1, 173, 96, 5, 58, 138, 183]),
                    1 => self.packet(&[2, 1, 208, 9, 120, 130, 48, 176, 208]),
                    _ => self.packet(&[
                        2,
                        1,
                        208 + ((i >> 5) & 7) as u8,
                        ((i << 3) | 1) as u8,
                        254,
                        32,
                        132,
                        176,
                        208,
                    ]),
                };
                packet[1] |= 128;
                self.arrives(&packet);
            }
        }

        async fn decoded(&self, current: &Current) -> crate::control::TapFrame {
            use crate::control::TapFrame;
            let mut frames = current.borrow().clone().unwrap();
            let next = frames
                .wait_for(|v| matches!(v, TapFrame::Current { came, .. } if *came == self.now));
            tokio::time::timeout(Duration::from_secs(5), next)
                .await
                .unwrap()
                .unwrap()
                .clone()
        }
    }

    impl Reel {
        // A single IDR followed by a launch animation. Keep the decoder
        // running between bursts, well below the actual queue limit.
        pub(crate) async fn stopped_animation() -> Duration {
            // Feed the worst measured lag to the cold and cached keypad test.
            let burst = Self::burst_lag().await;
            burst.max(permission_lag(554, 342, 325, 236, 476).await)
        }

        async fn burst_lag() -> Duration {
            use crate::control::TapFrame;
            let (mut phone, _) = Phone::new();
            let current = phone.reel.for_taps();
            phone.now -= Duration::from_micros(556 * 16_667);
            phone.animation(1);
            let mut frames = current.borrow().clone().unwrap();
            let mut through = 1;
            let mut bytes = 0;
            for second in 0..=9 {
                let end = 17 + second * 60;
                phone.pictures(through..end);
                through = end;
                let previous = phone.now - Duration::from_micros(16_667);
                let ready = frames
                    .wait_for(|v| matches!(v, TapFrame::Current { came, .. } if *came >= previous));
                drop(
                    tokio::time::timeout(Duration::from_secs(3), ready)
                        .await
                        .unwrap()
                        .unwrap(),
                );
                bytes += phone.reel.received.payload_bytes;
                let at = phone.now + Duration::from_millis(46);
                phone
                    .reel
                    .sender_report_at(second as u32, through as u32 + 3, bytes, at);
            }
            assert_eq!(phone.reel.skip, None);
            assert_eq!(phone.asked, 0);
            tokio::time::sleep(Duration::from_millis(446)).await;
            let TapFrame::Current { came, .. } = &*frames.borrow() else {
                panic!()
            };
            let marker = phone.reel.stationary().unwrap();
            assert_eq!(Some(marker), phone.reel.last_rtp);
            marker - *came
        }

        pub(crate) fn quiet_key(came: Instant) -> (Self, u32) {
            let (mut phone, film) = Phone::new();
            let _viewer = film.watch();
            phone.now = came - Duration::from_secs(1);
            phone.marked_key();
            phone
                .reel
                .sender_report_at(8, 1659, 10000, came - Duration::from_millis(954));
            phone.now = came;
            phone.time = phone.time.wrapping_add(24_000);
            let bytes = 10000 + phone.marked_key() + 5 * 12;
            phone
                .reel
                .sender_report_at(9, 1664, bytes, came + Duration::from_millis(46));
            (phone.reel, bytes)
        }
    }

    #[tokio::test]
    async fn marked_animation_matches_next_picture_decode_including_poc_wrap() {
        use crate::control::TapFrame;
        let (mut phone, film) = Phone::new();
        let mut viewer = film.watch();
        let current = phone.reel.for_taps();
        let mut reference = rusty_h265::Decoder::new();
        let mut previous = None;
        for i in 0..=300 {
            if i == 0 {
                phone.animation(1);
            } else {
                phone.pictures(i..i + 1);
            }
            let frame = viewer.frames.try_recv().unwrap();
            reference.push_annexb(&frame.data, Some(i as i64)).unwrap();
            if let Some((stamp, TapFrame::Current { came, picture, .. })) = previous.take() {
                let expected = reference.next_frame().unwrap();
                assert_eq!(expected.pts, Some(i as i64 - 1));
                assert_eq!((came, picture.poc), (stamp, expected.poc));
                for (a, b) in picture.planes.iter().zip(&expected.picture.planes) {
                    assert_eq!((a.width, a.height), (b.width, b.height));
                    for row in 0..a.height {
                        assert_eq!(a.row(row), b.row(row));
                    }
                }
            } else {
                assert_eq!(i, 0);
            }
            // No following RTP packet is available to release this frame.
            previous = Some((phone.now, phone.decoded(&current).await));
        }
        assert_eq!(reference.stats.pictures, 300);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "wall-clock measurement at a simulated 11.6 ms per picture"]
    async fn last_marker_latency_after_a_pause() {
        for length in [30, 120, 240] {
            let (mut phone, _) = Phone::new();
            let current = phone.reel.for_taps();
            phone.animation(1);
            phone.reel.decoder.as_mut().unwrap().cost = Duration::from_micros(11_600);
            for range in [1..length, length..length + 1, length + 1..length + 2] {
                let period = Duration::from_micros(16_667);
                phone.now = Instant::now() - period;
                for i in range {
                    tokio::time::sleep_until(phone.now + period).await;
                    // Timestamp actual receipt, not the timer's scheduled wake.
                    phone.now = Instant::now() - period;
                    phone.pictures(i..i + 1);
                }
                let _ = phone.decoded(&current).await;
                let lag = phone.now.elapsed();
                eprintln!("{length} frames: {lag:?}");
                assert!(lag < OVERTAKEN);
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }

    #[tokio::test]
    async fn device565_a_verified_marker_must_have_its_own_picture_at_permission() {
        assert_eq!(
            permission_lag(553, 332, 316, 255, 467).await,
            Duration::ZERO
        );
    }

    // Outputs before drain, age of that output, last RTP age and SR
    // age at permission, then last RTP age at the final layout check.
    async fn permission_lag(decoded: u32, age: u64, rtp: u64, sr: u64, final_rtp: u64) -> Duration {
        use crate::control::TapFrame;
        let ms = Duration::from_millis;
        let (mut phone, _) = Phone::new();
        let current = phone.reel.for_taps();
        let frame = Duration::from_micros(16_667);
        // Feed the prefix in bursts. Pace the last two seconds like
        // the phone, including the cost absent from this tiny gray GOP.
        phone.now -= frame * (decoded - 120);
        phone.animation(1);
        let mut frames = current.borrow().clone().unwrap();
        let mut through = 1;
        let mut bytes = 0;
        for second in 0..10 {
            let end = decoded + 1 - (9 - second) * 60;
            if second < 8 {
                phone.pictures(through..end as usize);
            } else {
                for i in through..end as usize {
                    phone.reel.decoder.as_mut().unwrap().cost =
                        Duration::from_micros(if i == decoded as usize - 60 {
                            42_500
                        } else {
                            11_600
                        });
                    if i == decoded as usize {
                        phone.now = phone.now + ms(age - rtp) - frame;
                    }
                    tokio::time::sleep_until(phone.now + frame).await;
                    phone.pictures(i..i + 1);
                }
            }
            through = end as usize;
            let previous = phone.now - if second == 9 { ms(age - rtp) } else { frame };
            let ready = frames
                .wait_for(|v| matches!(v, TapFrame::Current { came, .. } if *came >= previous));
            let output = tokio::time::timeout(Duration::from_secs(3), ready)
                .await
                .unwrap()
                .unwrap()
                .clone();
            bytes += phone.reel.received.payload_bytes;
            let at = phone.now + ms(rtp - sr);
            if second == 9 {
                let TapFrame::Current { came, picture, .. } = output else {
                    panic!()
                };
                // The live decoder can publish the last marked picture
                // before this task wakes. Check the POC of either sample.
                if came == phone.now {
                    assert_eq!(picture.poc, decoded as i32);
                } else {
                    assert_eq!(came, previous);
                    assert_eq!(picture.poc + 1, decoded as i32);
                }
                tokio::time::sleep_until(at).await;
            }
            phone.reel.sender_report_at(second, end + 3, bytes, at);
        }
        let marker = phone.reel.marker().unwrap();
        assert_eq!(marker.began, phone.now);
        assert_eq!(marker.covered, Some(phone.now + ms(rtp - sr)));
        let mut lag = Duration::ZERO;
        for elapsed in [rtp, final_rtp] {
            tokio::time::sleep_until(phone.now + ms(elapsed)).await;
            let TapFrame::Current { came, picture, .. } = &*frames.borrow() else {
                panic!()
            };
            assert!(!marker.proves(phone.now - ms(age - rtp)));
            assert_eq!(marker.proves(*came), *came == marker.began);
            assert_eq!(
                picture.poc,
                decoded as i32 - i32::from(*came != marker.began)
            );
            lag = lag.max(marker.began.checked_duration_since(*came).unwrap());
        }
        lag
    }

    #[test]
    fn device553_a_new_idr_replaces_even_a_full_queue_without_a_gap() {
        with_stalled_decoder(|release| async move {
            let (mut phone, _) = Phone::new();
            let current = phone.reel.for_taps();
            phone.animation(decode::MAX_FRAMES);
            phone.next_frame();
            phone.animation(4);
            drop(release);
            assert_eq!(phone.asked, 0);
            let result = phone.decoded(&current).await;
            assert!(
                matches!(result, crate::control::TapFrame::Current { picture, .. } if picture.poc == 3)
            );
        });
    }

    #[test]
    fn device553_overflow_requests_an_idr_and_never_recovers_from_a_cra() {
        with_stalled_decoder(|release| async move {
            let (mut phone, _) = Phone::new();
            let current = phone.reel.for_taps();
            phone.animation(decode::MAX_FRAMES + 1);
            assert_eq!(phone.reel.skip, Some(VideoSkip::QueueReset));
            assert!(current.borrow().is_none());
            assert_eq!(phone.asked, 1);
            assert!(phone.reel.stationary().is_none());
            phone.next_frame();
            let mut cra = phone.packet(&[21 << 1, 1, 128]);
            cra[1] |= 128;
            phone.arrives(&cra);
            assert!(current.borrow().is_none());
            assert!(phone.reel.tick(phone.now, true).is_none());
            phone.next_frame();
            phone.marked_key();
            drop(release);
            phone.decoded(&current).await;
            assert_eq!(phone.reel.skip, None);
            assert_eq!(phone.reel.stationary(), Some(phone.now));
        });
    }

    impl Reel {
        pub(crate) fn incomplete_key(came: Instant) -> Self {
            let (mut phone, _) = Phone::new();
            phone.now = came;
            let current = phone.reel.for_taps();
            phone.marked_key();
            phone.next_frame();
            phone.sends(&[PIECE << 1, 1, 128 | KEY, 1]);
            let _lost = phone.packet(&[PIECE << 1, 1, KEY, 2]);
            let mut end = phone.packet(&[PIECE << 1, 1, 64 | KEY, 3]);
            end[1] |= 128;
            phone.arrives(&end);
            assert!(current.borrow().is_none());
            // No more packets. Even a quiet input must invalidate the
            // chain on time, then ask once when it is allowed to.
            let due = phone.now + OVERTAKEN;
            assert!(phone.reel.tick(due, false).is_none());
            assert_eq!(phone.reel.skip, Some(VideoSkip::PacketGap));
            assert!(phone.reel.tick(due, true).is_some());
            assert!(phone.reel.tick(due, true).is_none());
            phone.now = due;
            for _ in 0..4 {
                phone.plain(7);
            }
            assert!(current.borrow().is_none());
            assert!(phone.reel.stationary().is_none());
            phone.reel
        }

        pub(crate) fn overloaded(came: Instant) -> Self {
            with_stalled_decoder(|release| async move {
                let (mut phone, film) = Phone::new();
                phone.now = came - Duration::from_micros(16_667 * decode::MAX_FRAMES as u64);
                phone.is_busy = true;
                let current = phone.reel.for_taps();
                phone.animation(decode::MAX_FRAMES + 1);
                assert_eq!(phone.now, came);
                assert_eq!(phone.asked, 0);
                assert_eq!(phone.reel.skip, Some(VideoSkip::QueueReset));
                let mut quiet = super::super::Quiet::new(came);
                quiet.works(true, came);
                assert!(!quiet.may_ask(came));
                assert!(phone.reel.recover_queue(came, &quiet).is_some());
                film.wants_key();
                assert!(phone.reel.tick(came, true).is_none());
                quiet.acts(true, came);
                assert!(phone.reel.recover_queue(came + ASK_FIRST, &quiet).is_none());
                drop(release);
                assert!(current.borrow().is_none());
                assert!(phone.reel.stationary().is_none());
                phone.reel
            })
        }

        pub(crate) fn slow_burst() -> Result<crate::control::TapFrame, VideoSkip> {
            with_stalled_decoder(|release| async move {
                let (mut phone, _) = Phone::new();
                let current = phone.reel.for_taps();
                phone.animation(293);
                drop(release);
                if let Some(reason) = phone.reel.skip {
                    return Err(reason);
                }
                assert_eq!(phone.asked, 0);
                let frame = phone.decoded(&current).await;
                assert_eq!(phone.reel.stationary(), Some(phone.now));
                Ok(frame)
            })
        }

        pub(crate) async fn recovered_burst() -> Result<crate::control::TapFrame, VideoSkip> {
            use crate::control::TapFrame;
            let (mut phone, _) = Phone::new();
            let current = phone.reel.for_taps();
            phone.marked_key();
            phone.next_frame();
            phone.sends(&[PIECE << 1, 1, 128 | PLAIN, 1]);
            let _lost = phone.packet(&[PIECE << 1, 1, PLAIN, 2]);
            let mut end = phone.packet(&[PIECE << 1, 1, 64 | PLAIN, 3]);
            end[1] |= 128;
            phone.arrives(&end);
            phone.now += OVERTAKEN;
            phone.next_frame();
            phone.plain(1);
            assert!(current.borrow().is_none());
            assert_eq!(phone.asked, 1);
            phone.burst();
            if let Some(reason) = phone.reel.skip {
                return Err(reason);
            }
            let mut frames = current.borrow().clone().unwrap();
            let next = frames.wait_for(|v| matches!(v, TapFrame::Current { .. }));
            let frame = tokio::time::timeout(Duration::from_secs(5), next)
                .await
                .unwrap()
                .unwrap()
                .clone();
            assert!(matches!(&frame, TapFrame::Current { came, .. } if *came == phone.now));
            assert_eq!(phone.reel.stationary(), Some(phone.now));
            Ok(frame)
        }

        // One marked picture per second, with the measured packet and byte
        // totals. Only the first picture starts with parameter sets.
        pub(crate) async fn ios27_frames() -> crate::control::TapFrame {
            use crate::control::TapFrame;
            let (mut phone, _) = Phone::new();
            phone.extended = true;
            phone.number = 46062;
            let current = phone.reel.for_taps();
            let data = include_bytes!("../../serve/view/pretend-light.h265");
            let units = rusty_h265::nal::split_annex_b(data);
            let (idr, prefix) = units.split_last().unwrap();
            let start = Instant::now() - Duration::from_secs(5);
            let mut packets = 0;
            let mut bytes = 0;
            let mut resets = 0;
            let mut gaps = 0;
            let mut last = TapFrame::Missing;
            let mut decoded = 0;
            for (second, count, size) in [
                (1, 311, 337_520),
                (2, 118, 77_519),
                (3, 118, 73_779),
                (4, 120, 75_060),
                (5, 206, 190_084),
            ] {
                phone.now = start + Duration::from_secs(second as u64);
                phone.time = second * 24_000;
                let mut payloads = Vec::new();
                if second == 1 {
                    payloads.extend(prefix.iter().map(|u| u.to_vec()));
                }
                // Use HEVC filler to reproduce the observed payload lengths.
                let mut left =
                    size - count * 20 - idr.len() - payloads.iter().map(Vec::len).sum::<usize>();
                for n in (1..count - payloads.len()).rev() {
                    let mut filler = vec![0xff; left / n];
                    filler[..2].copy_from_slice(&[38 << 1, 1]);
                    *filler.last_mut().unwrap() = 0x80;
                    left -= filler.len();
                    payloads.push(filler);
                }
                payloads.push(idr.to_vec());
                let mut received = 0;
                for (i, unit) in payloads.iter().enumerate() {
                    let mut packet = phone.packet(unit);
                    if i + 1 == count {
                        packet[1] |= 128;
                    }
                    received += packet.len();
                    phone.arrives(&packet);
                }
                assert_eq!(received, size);
                gaps += usize::from(phone.reel.skip == Some(VideoSkip::PacketGap));
                packets += count as u32;
                bytes += size as u32;
                phone
                    .reel
                    .sender_report_at(second, packets, bytes, phone.now);
                resets += usize::from(phone.reel.skip == Some(VideoSkip::RtcpOctets));
                let Some(mut frames) = current.borrow().clone() else {
                    continue;
                };
                let next = frames.wait_for(
                    |v| matches!(v, TapFrame::Current { came, .. } if *came == phone.now),
                );
                last = tokio::time::timeout(Duration::from_secs(5), next)
                    .await
                    .unwrap()
                    .unwrap()
                    .clone();
                decoded += 1;
                assert_eq!(phone.reel.stationary(), Some(phone.now));
                assert_eq!(phone.reel.skip, None);
            }
            phone.next_frame();
            let mut marker = phone.packet(idr);
            marker[1] |= 128;
            phone.arrives(&marker);
            gaps += usize::from(phone.reel.skip == Some(VideoSkip::PacketGap));
            assert_eq!(
                (resets, gaps),
                (0, 0),
                "SR resets and subsequent marker gaps"
            );
            assert_eq!(phone.reel.skip, None);
            assert_eq!(decoded, 5);
            last
        }

        // Decode the last IDR before its report so a mismatch has to
        // revoke a picture already visible to the worker.
        pub(crate) async fn launch_report(
            header: u32,
            packets: u32,
        ) -> (crate::control::TapFrame, Option<VideoSkip>) {
            let (mut phone, _) = Phone::new();
            let current = phone.reel.for_taps();
            phone.now -= Duration::from_secs(2);
            for second in 0..2 {
                phone.time = second * 24_000;
                let bytes = phone.marked_key() + 5 * header;
                phone.reel.sender_report_at(
                    second,
                    (second + 1) * 5,
                    (second + 1) * bytes,
                    phone.now,
                );
                phone.now += Duration::from_secs(1);
            }
            phone.time = 48_000;
            let bytes = phone.marked_key() + 5 * header;
            assert_eq!(phone.reel.received.packets, 5);
            let frame = phone.decoded(&current).await;
            assert_eq!(phone.reel.launch_frame_start(), Some(phone.now));
            phone
                .reel
                .sender_report_at(2, packets, 3 * bytes, phone.now);
            let skip = phone.reel.skip;
            let expected = skip.is_none().then_some(phone.now);
            assert_eq!(phone.reel.launch_frame_start(), expected);
            assert_eq!(phone.reel.stationary(), expected);
            assert_eq!(current.borrow().is_some(), skip.is_none());
            (frame, skip)
        }

        // Feed the same packet parser used for the phone to the keypad tests.
        pub(crate) fn still_key(came: Instant) -> Self {
            let (mut phone, film) = Phone::new();
            let _viewer = film.watch();
            phone.now = came;
            phone.plain(0);
            phone.now = came;
            phone.marked_key();
            assert_eq!(phone.reel.stationary(), Some(came));
            phone.reel
        }

        pub(crate) fn reported_key(came: Instant, header: u32, duplicate: bool) -> (Self, u32) {
            let (mut phone, film) = Phone::new();
            let _viewer = film.watch();
            phone.lock_reports(came, header);
            phone.now = came;
            let first = phone.number;
            let octets = phone.marked_key();
            assert_eq!(phone.number.wrapping_sub(first), 5);
            if duplicate {
                // Account for the key, then replay its five original packets.
                phone.reel.sender_report(0, 14, 500 + octets + 14 * header);
                phone.number = first;
                phone.now += Duration::from_millis(50);
                phone.marked_key();
            }
            assert_eq!(phone.reel.stationary(), Some(came));
            (phone.reel, 500 + octets + 14 * header)
        }

        pub(crate) fn delayed_packet_key(came: Instant, header: u32) -> (Self, u32) {
            let (mut phone, film) = Phone::new();
            let _viewer = film.watch();
            phone.number = 7;
            phone.lock_reports(came, header);
            // The 3-byte packet 9 is already in SR 9, but arrives after it.
            phone.plain(9);
            phone.now = came;
            let octets = phone.marked_key();
            assert_eq!(phone.number, 15);
            assert_eq!(phone.reel.stationary(), Some(came));
            // Missing packet 15 carried 800 bytes. Both sides counted six
            // packets, but the sender advanced by 797 more payload bytes.
            let sent = 500 + octets + 800 + 15 * header;
            let received = &phone.reel.received;
            assert_eq!(received.packets, 6);
            let counted = if header == 0 {
                received.payload_bytes
            } else {
                received.packet_bytes
            };
            assert_eq!(sent - (500 + 9 * header) - counted, 797);
            (phone.reel, sent)
        }

        pub(crate) fn assert_rtcp_skip(&self, reason: VideoSkip) {
            assert_eq!(self.skip, Some(reason));
            assert!(self.stationary().is_none());
        }

        pub(crate) fn sender_report(&mut self, second: u32, packets: u32, bytes: u32) {
            self.sender_report_at(second, packets, bytes, Instant::now());
        }

        fn sender_report_at(&mut self, second: u32, packets: u32, bytes: u32, now: Instant) {
            self.take(&Self::sr(second, packets, bytes), now, false);
        }

        fn sr(second: u32, packets: u32, bytes: u32) -> Vec<u8> {
            let of = report(second * 1000, 24);
            let mut packet = vec![0x80, SENDER_REPORT, 0, 6];
            packet.extend(of.sender.to_be_bytes());
            packet.extend(of.time.to_be_bytes());
            packet.extend(of.timestamp.to_be_bytes());
            packet.extend(packets.to_be_bytes());
            packet.extend(bytes.to_be_bytes());
            packet
        }

        pub(crate) fn disputed_key(came: Instant, header: u32, case: &str) -> Self {
            let (mut phone, _) = Phone::new();
            let _current = phone.reel.for_taps();
            phone.disputed_key(came, header, case);
            // Release the blocking decoder before advancing the fake clock.
            phone.reel.decoder = None;
            phone.reel
        }
    }

    impl Phone {
        fn disputed_key(&mut self, came: Instant, header: u32, case: &str) -> u32 {
            self.now = came - Duration::from_secs(2);
            let bytes = self.marked_key() + 5 * header;
            self.reel.sender_report_at(8, 5, bytes, self.now);
            let mut last = Reel::sr(9, 10, 2 * bytes);
            if case == "truncated" {
                last[3] = 8; // declares 36 bytes but contains only 28
            } else {
                self.next_frame();
                self.now = came - Duration::from_secs(1);
                self.marked_key();
                self.reel.sender_report_at(9, 10, 2 * bytes, self.now);
                if case == "backwards" {
                    self.reel.sender_report_at(10, 10, 2 * bytes, self.now);
                }
                // A late report breaks the chain and rebases the counts.
                self.reel.sender_report_at(8, 5, bytes, self.now);
                self.reel.assert_rtcp_skip(VideoSkip::RtcpPackets);
            }
            self.next_frame();
            self.now = came;
            self.marked_key();
            assert_eq!(self.reel.received.packets, 5);
            self.reel
                .take(&last, came + Duration::from_millis(46), false);
            assert_eq!(self.reel.stationary(), Some(came));
            2 * bytes
        }
    }

    #[tokio::test]
    async fn device564_disputed_report_cannot_confirm_a_decoded_key() {
        use crate::control::TapFrame;
        for header in [0, 12] {
            for case in ["duplicate", "backwards", "truncated"] {
                let (mut phone, _) = Phone::new();
                let current = phone.reel.for_taps();
                let total =
                    phone.disputed_key(Instant::now() - Duration::from_millis(462), header, case);
                let TapFrame::Current { came, .. } = phone.decoded(&current).await else {
                    panic!()
                };
                assert!(
                    !phone.reel.marker().unwrap().proves(came),
                    "{header} {case}"
                );
                phone.reel.sender_report(11, 10, total);
                assert!(phone.reel.marker().unwrap().proves(came));
            }
        }
    }

    #[test]
    fn device564_rtcp_lengths_are_per_member() {
        let sr = Reel::sr(9, 10, 200);
        let mut blocks = sr.clone();
        blocks[0] |= 1;
        blocks[3] = 12;
        blocks.extend([0; 24]);
        let rr = [0x80, 201, 0, 1, 0, 0, 0, 5];
        let sdes = [0x81, 202, 0, 2, 0, 0, 0, 5, 1, 1, b'x', 0];
        let compound = [&blocks[..], &rr, &sdes].concat();
        let parsed = Report::parse(&compound).unwrap();
        assert_eq!((parsed.sent.packets, parsed.sent.octets), (10, 200));
        assert!(Report::parse(&compound[..compound.len() - 1]).is_none());
        assert!(Report::parse(&[&sr[..], &sr].concat()).is_none());

        let mut padded = sr.clone();
        padded[0] |= 0x20;
        padded[3] = 7;
        padded.extend([0, 0, 0, 4]);
        assert!(Report::parse(&padded).is_some());
        assert!(Report::parse(&[&padded[..], &rr].concat()).is_none());
        for pad in [0, 1, 8, 32, 255] {
            *padded.last_mut().unwrap() = pad;
            assert!(Report::parse(&padded).is_none());
        }
        for (flags, words) in [(0x40, 6), (0x81, 6), (0x80, 5), (0x80, 8)] {
            let mut bad = sr.clone();
            bad[0] = flags;
            bad[3] = words;
            assert!(Report::parse(&bad).is_none());
            // A report cannot claim the next RR as part of its own body.
            bad.extend(rr);
            assert!(Report::parse(&bad).is_none());
        }
    }

    impl Reel {
        pub(crate) fn lost_tail_after_timeout(came: Instant, header: u32) -> Self {
            let (mut phone, _) = Phone::new();
            let _current = phone.reel.for_taps();
            phone.lock_reports(came - super::super::STREAM_TIMEOUT, header);
            phone.now = came;
            let bytes = 500 + phone.marked_key() + 14 * header;
            phone.next_frame();
            // The next packet is sent but never received. The first report
            // establishes a baseline, the second has two zero deltas.
            let _lost = phone.packet(&[2, 1, 9]);
            for second in 1..=2 {
                phone.reel.sender_report_at(
                    19 + second,
                    15,
                    bytes + 3 + header,
                    came + Duration::from_secs(second.into()),
                );
                assert!(!phone.reel.marker().unwrap().proves(came));
                assert_eq!(phone.reel.octet_basis, None);
            }
            phone.reel.decoder = None;
            phone.reel
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_an_exact_report_after_the_last_fragment_proves_silence() {
        use tokio::time::advance;
        for (packets, extra) in [(14, 0), (15, 0), (14, 1)] {
            let came = Instant::now();
            let (mut reel, bytes) = Reel::reported_key(came, 0, false);
            let silence = |reel: &Reel| reel.silent_since(Instant::now());
            advance(Duration::from_millis(100)).await;
            assert_eq!(silence(&reel), None);
            reel.sender_report(1, 14, bytes);
            advance(Duration::from_millis(800)).await;
            assert_eq!(silence(&reel), None);
            reel.sender_report(2, packets, bytes + extra);
            let valid = packets == 14 && extra == 0;
            assert_eq!(silence(&reel), valid.then_some(came));
            advance(CONFIRMED).await;
            assert_eq!(silence(&reel), None);
        }
    }

    #[test]
    fn device564_a_timeout_does_not_rewind_the_sender_clock() {
        let (mut phone, film) = Phone::new();
        let _viewer = film.watch();
        phone.now -= super::super::STREAM_TIMEOUT + Duration::from_secs(2);
        phone.marked_key();
        phone.reel.sender_report_at(10, 10, 200, phone.now);
        phone.now += super::super::STREAM_TIMEOUT;
        phone.time = 0;
        phone.marked_key();
        phone.reel.sender_report_at(8, 5, 100, phone.now);
        phone.next_frame();
        let bytes = 100 + phone.marked_key();
        let came = phone.now;
        phone.reel.sender_report(9, 10, bytes);
        assert!(!phone.reel.marker().unwrap().proves(came));
        phone.reel.sender_report(10, 10, bytes);
        assert!(!phone.reel.marker().unwrap().proves(came));
        phone.reel.sender_report(11, 10, bytes);
        assert!(phone.reel.marker().unwrap().proves(came));
        let mut short = Reel::sr(12, 10, bytes);
        short[3] = 8;
        phone.reel.take(&short, Instant::now(), false);
        assert!(!phone.reel.marker().unwrap().proves(came));
        phone.reel.sender_report(12, 10, bytes);
        assert!(phone.reel.marker().unwrap().proves(came));
    }

    #[tokio::test(start_paused = true)]
    async fn device564_reports_cover_only_the_last_received_picture() {
        let came = Instant::now();
        let (mut reel, bytes) = Reel::quiet_key(came);
        let original = reel.marker().unwrap();
        tokio::time::sleep(Duration::from_millis(462)).await;
        assert!(original.proves(came));
        assert!(!original.proves(came - Duration::from_millis(16)));
        // An unrelated SSRC cannot corroborate our video or consume its totals.
        let mut foreign = vec![0x80, SENDER_REPORT, 0, 6];
        foreign.extend(6u32.to_be_bytes());
        let next = report(10000, 24);
        foreign.extend(next.time.to_be_bytes());
        foreign.extend(next.timestamp.to_be_bytes());
        foreign.extend(1664u32.to_be_bytes());
        foreign.extend(bytes.to_be_bytes());
        reel.take(&foreign, Instant::now(), false);
        assert!(!reel.marker().unwrap().proves(came));
        for second in 1..=9 {
            tokio::time::sleep_until(came + Duration::from_millis(46 + second * 1000)).await;
            reel.sender_report(9 + second as u32, 1664, bytes);
            assert_eq!(reel.last_rtp, Some(came));
            assert!(reel.marker().unwrap().proves(came));
            if second >= 5 {
                assert!(!original.proves(came));
            }
        }
        let last = reel.marker().unwrap();
        tokio::time::sleep_until(came + super::super::STREAM_TIMEOUT).await;
        assert!(!last.proves(came));
        assert!(reel.marker().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn device564_a_new_marker_needs_its_own_report() {
        let (mut phone, film) = Phone::new();
        let _viewer = film.watch();
        phone.marked_key();
        phone.reel.sender_report(1, 5, 1000);
        phone.next_frame();
        let bytes = 1000 + phone.marked_key();
        tokio::time::sleep(Duration::from_secs(1)).await;
        phone.reel.sender_report(2, 10, bytes);
        assert!(phone.reel.marker().unwrap().proves(phone.now));
        phone.next_frame();
        phone.marked_key();
        assert!(!phone.reel.marker().unwrap().proves(phone.now));
    }

    #[tokio::test]
    async fn burst_at_startup_can_overtake_the_first_parameter_sets() {
        let (mut phone, _) = Phone::new();
        let current = phone.reel.for_taps();
        phone.burst();
        assert!(current.borrow().is_some());
        assert_eq!(phone.reel.stationary(), Some(phone.now));
        assert_eq!(phone.reel.skip, None);
        assert_eq!(phone.asked, 0);
    }

    #[tokio::test]
    async fn burst_noise_preserves_the_sender_deadline_and_both_rtcp_counters() {
        let (mut phone, _) = Phone::new();
        let current = phone.reel.for_taps();
        phone.marked_key();
        let first = phone.now;
        phone.reel.sender_report(0, 100, 200);
        phone.next_frame();
        let mut other = phone.packet(&[PLAIN << 1, 1, 5]);
        other[11] = 6;
        phone.arrives(&other);
        other[11] = 5;
        other[1] = VIDEO + 1;
        phone.arrives(&other);
        phone.number = phone.number.wrapping_sub(1);
        let mut pad = phone.packet(&[0, 2]);
        pad[0] |= 0x20;
        pad[1] |= 0x80;
        phone.arrives(&pad);
        phone.arrives(&pad);
        phone.reel.sender_report(1, 101, 200);
        assert_eq!(phone.reel.stationary(), Some(first));
        assert_eq!(phone.reel.last_rtp, Some(first));
        assert!(current.borrow().is_some());
        phone.reel.sender_report(2, 102, 200);
        assert_eq!(phone.reel.skip, Some(VideoSkip::RtcpPackets));
        assert!(current.borrow().is_none());
    }

    #[tokio::test]
    async fn burst_reordering_keeps_the_decoder_but_a_loss_replaces_it() {
        let (mut phone, _) = Phone::new();
        let current = phone.reel.for_taps();
        phone.marked_key();
        let original = current.borrow().clone().unwrap();
        phone.next_frame();
        let mut pad = phone.packet(&[1]);
        pad[0] |= 0x20;
        phone.marked_key();
        assert!(current.borrow().is_none());
        phone.arrives(&pad);
        assert!(current.borrow().as_ref().unwrap().same_channel(&original));
        assert_eq!(phone.asked, 0);
        phone.next_frame();
        let _lost = phone.packet(&[PLAIN << 1, 1, 2]);
        phone.next_frame();
        phone.marked_key();
        assert!(current.borrow().is_none());
        phone.reel.tick(phone.now + OVERTAKEN, true);
        assert!(!current.borrow().as_ref().unwrap().same_channel(&original));
    }

    #[tokio::test]
    async fn burst_silence_releases_only_an_undisputed_new_key() {
        for mismatch in [false, true] {
            let (mut phone, _) = Phone::new();
            let current = phone.reel.for_taps();
            phone.marked_key();
            phone.reel.sender_report(0, 5, 100);
            phone.next_frame();
            let _lost = phone.packet(&[PLAIN << 1, 1, 2]);
            phone.next_frame();
            let first = phone.number;
            let octets = phone.marked_key();
            assert!(current.borrow().is_none());
            if mismatch {
                phone.reel.sender_report(1, 11, 103 + octets);
            }
            let due = phone.now + OVERTAKEN;
            let key_time = phone.now;
            phone.now = due;
            phone.reel.tick(due, true);
            if mismatch {
                assert!(current.borrow().is_none());
                phone.number = first;
                phone.marked_key();
                assert!(current.borrow().is_none());
                phone.next_frame();
                phone.marked_key();
            }
            let expected = if mismatch { phone.now } else { key_time };
            assert_eq!(phone.reel.stationary(), Some(expected));
            assert!(current.borrow().is_some());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn device562_launch_wait_needs_reports_and_an_unbroken_fragment() {
        for header in [0, 12] {
            let (mut phone, _) = Phone::new();
            let current = phone.reel.for_taps();
            phone.marked_key();
            assert_eq!(phone.reel.launch_frame_start(), None);
            let before = phone.now;
            phone.reel.sender_report_at(0, 5, 100, before);
            phone.next_frame();
            let bytes = phone.marked_key();
            assert_eq!(phone.reel.launch_frame_start(), None);
            phone.now = before + Duration::from_secs(1);
            phone
                .reel
                .sender_report_at(1, 10, 100 + bytes + 5 * header, phone.now);
            phone.next_frame();
            phone.sends(&[PIECE << 1, 1, 128 | KEY, 1]);
            assert!(current.borrow().is_none());
            assert_eq!(phone.reel.stationary(), None);
            assert_eq!(phone.reel.launch_frame_start(), Some(phone.now));
            let _lost = phone.packet(&[PIECE << 1, 1, KEY, 2]);
            phone.sends(&[PIECE << 1, 1, 64 | KEY, 3]);
            assert_eq!(phone.reel.launch_frame_start(), None);
            phone.reel.tick(phone.now + OVERTAKEN, false);
            assert_eq!(phone.reel.launch_frame_start(), None);
        }
    }

    #[tokio::test]
    async fn burst_stalled_fragment_cannot_recover_on_a_non_idr() {
        let (mut phone, _) = Phone::new();
        let current = phone.reel.for_taps();
        phone.marked_key();
        phone.next_frame();
        phone.sends(&[PIECE << 1, 1, 128 | KEY, 1]);
        assert!(current.borrow().is_none());
        phone.now += OVERTAKEN;
        assert!(phone.reel.tick(phone.now, true).is_some());
        assert!(current.borrow().is_none());
        phone.next_frame();
        phone.sends(&[35 << 1, 1, 1]);
        let mut cra = phone.packet(&[21 << 1, 1, 9]);
        cra[1] |= 128;
        phone.arrives(&cra);
        assert!(current.borrow().is_none());
        assert!(phone.reel.stationary().is_none());
    }

    #[tokio::test]
    async fn rtcp_rejects_one_byte_or_packet_and_keeps_the_reason_until_recovery() {
        for header in [0, 20] {
            for reason in [VideoSkip::RtcpOctets, VideoSkip::RtcpPackets] {
                let (mut phone, _) = Phone::new();
                let current = phone.reel.for_taps();
                phone.extended = true;
                phone.marked_key();
                phone.reel.sender_report(0, 5, 100);
                phone.reel.sender_report(1, 5, 100);
                assert_eq!(phone.reel.octet_basis, None);

                // One CSRC, eight extension bytes and three padding bytes.
                // A replay cannot make either count advance twice.
                let mut pad = phone.packet(&[0, 0, 3]);
                pad[0] |= 0x21;
                pad.splice(12..12, [0, 0, 0, 1]);
                phone.arrives(&pad);
                phone.arrives(&pad);
                let bytes = if header == 0 { 100 } else { 127 };
                phone.reel.sender_report(2, 6, bytes);
                assert!(current.borrow().is_some());
                let locked = phone.reel.octet_basis;
                assert!(locked.is_some());

                let packets = if reason == VideoSkip::RtcpPackets {
                    7
                } else {
                    6
                };
                phone.reel.sender_report(3, packets, bytes + 1);
                phone.reel.assert_rtcp_skip(reason);
                assert!(current.borrow().is_none());
                phone.next_frame();
                let mut marker = phone.packet(&[PLAIN << 1, 1, 1]);
                marker[1] |= 128;
                phone.arrives(&marker);
                phone.reel.assert_rtcp_skip(reason);
                assert!(current.borrow().is_none());
                phone.next_frame();
                phone.marked_key();
                assert_eq!(phone.reel.octet_basis, locked);
                assert_eq!(phone.reel.skip, None);
                assert!(current.borrow().is_some());
            }
        }
    }

    #[test]
    fn rtcp_counts_only_distinct_packets_across_wrap_and_reordering() {
        let (mut phone, film) = Phone::new();
        let _viewer = film.watch();
        phone.plain(0);
        let initial = u32::MAX - 500;
        phone.reel.sender_report(0, u32::MAX - 2, initial);
        // The five packets cross the RTP sequence and both SR counter wraps.
        let octets = initial.wrapping_add(phone.marked_key());
        phone.reel.sender_report(1, 2, octets);
        assert_eq!(phone.reel.stationary(), Some(phone.now));

        phone.next_frame();
        let first = phone.packet(&[PLAIN << 1, 1, 1]);
        let mut second = phone.packet(&[PLAIN << 1, 1, 2]);
        second[1] |= 0x80;
        phone.arrives(&second);
        let received = phone.now;
        phone.now += Duration::from_millis(1);
        phone.arrives(&second);
        assert_eq!(phone.reel.last_rtp, Some(received));
        phone.arrives(&first);
        assert!(phone.reel.stationary().is_some());
        // Three arrivals but only two distinct packets. The very first
        // report exposing the missing third one must invalidate the key.
        phone.reel.sender_report(2, 5, octets + 9);
        assert!(phone.reel.stationary().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn rtcp_does_not_extend_the_last_picture_or_hide_missing_video() {
        let began = Instant::now();
        for (packets, bytes) in [(8, 500), (7, 501)] {
            let mut reel = Reel::still_key(began);
            reel.sender_report(0, 7, 500);
            reel.sender_report(1, packets, bytes);
            assert_eq!(
                reel.skip,
                Some(if packets == 8 {
                    VideoSkip::RtcpPackets
                } else {
                    VideoSkip::RtcpOctets
                })
            );
            assert!(reel.stationary().is_none());
        }
        let mut reel = Reel::still_key(began);
        for second in 0..10 {
            reel.sender_report(second, 7, 500);
            assert_eq!(reel.last_rtp, Some(began));
            assert_eq!(reel.stationary(), Some(began));
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        reel.sender_report(10, 7, 500);
        assert!(reel.stationary().is_none());
    }

    fn frames(viewer: &mut Viewer) -> Vec<(bool, Vec<u8>)> {
        std::iter::from_fn(|| viewer.frames.try_recv().ok())
            .map(|frame| (frame.is_key, frame.data.to_vec()))
            .collect()
    }

    fn joined(units: &[&[u8]]) -> Vec<u8> {
        units
            .iter()
            .flat_map(|unit| [&START[..], unit].concat())
            .collect()
    }

    fn key(mark: u8) -> (bool, Vec<u8>) {
        let [a, b, c] = &SETS;
        (true, joined(&[a, b, c, &[KEY << 1, 1, mark, mark]]))
    }

    fn plain(mark: u8) -> (bool, Vec<u8>) {
        (false, joined(&[&[PLAIN << 1, 1, mark]]))
    }

    #[tokio::test]
    async fn a_busy_input_stream_can_request_its_first_picture_without_a_viewer() {
        use crate::control::{Connect, Device, KeyBy, iphone::synthetic};

        let mut peer = synthetic::Phone::new(Some(synthetic::CALC));
        let mut device = peer.connect(&|_| {}).await.unwrap();
        device.works(true);
        device.show().await.unwrap();
        let (mut phone, _) = Phone::new();
        phone.reel = Reel::new(device.film.clone(), 77);
        device.stream.as_mut().unwrap().frames = phone.reel.for_taps();
        phone.is_busy = !device.quiet.borrow().may_ask(phone.now);
        assert!(phone.is_busy);
        phone.plain(1);
        phone.plain(2);
        assert_eq!(phone.asked, 0);
        device.request_tap_frame(phone.now + Duration::from_millis(350));
        // Only the next request is for the tap.
        let keys = device.stream.as_ref().unwrap().keys.clone();
        for by in [KeyBy::Tap, KeyBy::Video] {
            keys.asked(phone.now);
            assert_eq!(device.key_asked(), Some((phone.now, by)));
        }
        phone.is_busy = !device.quiet.borrow().may_ask(phone.now);
        phone.plain(3);
        phone.plain(4);
        assert_eq!(phone.asked, 1);
        assert!(!device.film.is_watched());
        assert_eq!((peer.counts().stream, peer.counts().pictures), (1, 0));
        device.release().await;
    }

    #[tokio::test]
    async fn a_marked_picture_needs_no_following_frame_and_expires_on_a_missing_packet() {
        use crate::control::TapFrame;
        let (mut phone, _) = Phone::new();
        let current = phone.reel.for_taps();
        assert_eq!(phone.reel.stationary(), None);
        phone.marked_key();
        let mut frames = current.borrow().clone().unwrap();
        let next = frames.wait_for(|v| matches!(v, TapFrame::Current { .. }));
        let frame = tokio::time::timeout(Duration::from_secs(5), next)
            .await
            .unwrap()
            .unwrap();
        let TapFrame::Current { came, .. } = &*frame else {
            unreachable!()
        };
        assert_eq!(phone.reel.stationary(), Some(*came));
        drop(frame);
        phone.next_frame();
        phone.number = phone.number.wrapping_add(1);
        phone.plain(1);
        assert_eq!(phone.reel.stationary(), None);
    }

    #[tokio::test]
    async fn the_input_stream_decodes_without_a_viewer_and_drops_the_picture_on_a_gap() {
        use crate::control::TapFrame;

        let (mut phone, film) = Phone::new();
        let current = phone.reel.for_taps();
        let first = phone.now;
        let light = include_bytes!("../../serve/view/pretend-light.h265");
        let dark = include_bytes!("../../serve/view/pretend-dark.h265");
        for data in [light.as_slice(), dark.as_slice(), light.as_slice()] {
            for unit in rusty_h265::nal::split_annex_b(data) {
                phone.sends(unit);
                // The remaining packets can arrive after a switch. The
                // tap sample must keep the first packet's receipt time.
                if phone.now == first {
                    phone.now += Duration::from_millis(90);
                }
            }
            phone.next_frame();
        }
        let mut frames = current.borrow().clone().unwrap();
        let next = frames.wait_for(|v| matches!(v, TapFrame::Current { .. }));
        let frame = tokio::time::timeout(Duration::from_secs(5), next)
            .await
            .unwrap()
            .unwrap();
        let TapFrame::Current { picture, came, .. } = &*frame else {
            unreachable!()
        };
        assert!(picture.width() > 0 && picture.height() > 0);
        assert_eq!(*came, first);
        drop(frame);
        assert!(!film.is_watched());
        assert_eq!(phone.asked, 0);
        phone.is_busy = true;
        phone.number = phone.number.wrapping_add(1);
        for _ in 0..10 {
            phone.plain(1);
        }
        assert!(current.borrow().is_none());
        assert_eq!(phone.asked, 0);
    }

    #[test]
    fn everybody_gets_the_same_whole_frames_from_the_next_key_frame_on() {
        let (mut phone, film) = Phone::new();
        phone.key(1, true);
        phone.plain(2);
        assert_eq!(phone.asked, 0, "nobody watches");

        let (mut one, mut other) = (film.watch(), film.watch());
        phone.plain(3);
        phone.plain(4);
        assert_eq!(phone.asked, 1);
        // Without parameter sets, which came before anybody watched.
        phone.key(5, false);
        phone.plain(6);
        phone.plain(7);
        assert_eq!(frames(&mut one), [key(5), plain(6)]);
        assert_eq!(frames(&mut other), [key(5), plain(6)]);

        // One more needs a key frame, while the others go on.
        let mut third = film.watch();
        phone.plain(8);
        assert_eq!(phone.asked, 2);
        phone.key(9, true);
        phone.plain(10);
        assert_eq!(frames(&mut one), [plain(7), plain(8), key(9)]);
        assert!(frames(&mut third).contains(&key(9)));

        drop((one, other, third));
        for mark in 0..100 {
            phone.plain(mark);
        }
        assert_eq!(phone.asked, 2, "nobody watches any more");
    }

    #[test]
    fn who_watches_before_the_stream_opens_can_decode_it() {
        let (mut phone, film) = Phone::new();
        let mut viewer = film.watch();
        phone.key(1, true);
        phone.key(2, false);
        phone.plain(3);
        assert_eq!(frames(&mut viewer), [key(2)]);
    }

    #[test]
    fn the_request_names_who_asks_and_whose_video_it_is() {
        let (mut phone, film) = Phone::new();
        let _viewer = film.watch();
        let packet = phone.packet(&[PLAIN << 1, 1, 0]);
        let request = phone.reel.take(&packet, phone.now, true).unwrap();
        assert!(is_rtcp(&request));
        assert_eq!(request[4..8], 77_u32.to_be_bytes());
        // The last part is the request itself.
        let part = &request[request.len() - 20..];
        assert_eq!(part[4..8], 77_u32.to_be_bytes());
        assert_eq!(part[12..16], 5_u32.to_be_bytes());
    }

    #[test]
    fn after_a_lost_packet_nothing_comes_until_a_key_frame() {
        let (mut phone, film) = Phone::new();
        let mut viewer = film.watch();
        phone.plain(0);
        phone.key(1, true);
        phone.plain(2);
        let asked = phone.asked;
        let _lost = phone.packet(&[PLAIN << 1, 1, 3]);
        phone.next_frame();
        for mark in 4..20 {
            phone.plain(mark);
        }
        assert_eq!(frames(&mut viewer), [key(1)], "2 may go on in the lost one");
        assert_eq!(phone.asked, asked + 1);
        phone.key(20, true);
        phone.plain(21);
        phone.plain(22);
        assert_eq!(frames(&mut viewer), [key(20), plain(21)]);
    }

    #[test]
    fn it_asks_less_and_less_often_for_a_key_frame_that_does_not_come() {
        let (mut phone, film) = Phone::new();
        let _viewer = film.watch();
        for _ in 0..60 * 60 {
            phone.plain(1);
        }
        assert!((5..=12).contains(&phone.asked), "{}", phone.asked);
    }

    #[test]
    fn packets_that_overtake_each_other_are_put_in_order() {
        let (mut phone, film) = Phone::new();
        let mut viewer = film.watch();
        phone.plain(0);
        phone.key(1, true);
        let late = phone.packet(&[PLAIN << 1, 1, 2]);
        phone.next_frame();
        phone.plain(3);
        phone.arrives(&late);
        phone.plain(4);
        phone.plain(5);
        assert_eq!(frames(&mut viewer), [key(1), plain(2), plain(3), plain(4)]);
    }

    #[test]
    fn odd_packets_do_no_harm() {
        let (mut phone, film) = Phone::new();
        let mut viewer = film.watch();
        phone.plain(0);
        for odd in [
            &[][..],
            &[SEVERAL << 1],
            &[SEVERAL << 1, 1, 0xff, 0xff, 1],
            &[SEVERAL << 1, 1, 0],
            &[PIECE << 1, 1],
            &[PIECE << 1, 1, 0x40 | KEY, 1],
            &[PIECE << 1, 1, 0x80 | KEY, 1],
        ] {
            phone.sends(odd);
            phone.next_frame();
        }
        phone.arrives(&[]);
        phone.arrives(&[0x80, VIDEO]);
        assert!(frames(&mut viewer).is_empty());
        phone.key(1, true);
        phone.plain(2);
        assert_eq!(frames(&mut viewer), [key(1)]);
        // Numbers far from the last ones.
        phone.number = phone.number.wrapping_add(20_000);
        phone.plain(3);
        phone.plain(4);
        assert!(frames(&mut viewer).is_empty());
        phone.key(5, true);
        phone.plain(6);
        assert_eq!(frames(&mut viewer), [key(5)]);
    }

    /// A report from this many milliseconds after the first one.
    fn report(ms: u32, ticks_per_ms: u32) -> Report {
        Report {
            sender: 5,
            time: (3_900_000_000 << 32) + (u64::from(ms) << 32) / 1000,
            timestamp: ms.wrapping_mul(ticks_per_ms),
            sent: RtpCounts::default(),
        }
    }

    #[test]
    fn a_frame_that_came_late_was_made_earlier() {
        let mut clock = Clock::default();
        let began = Instant::now();
        let at = |ms: u32| began + Duration::from_millis(ms.into());
        // The first reports were slow themselves.
        for (ms, late) in [(0, 200), (1000, 200), (2000, 120), (3000, 80), (4000, 150)] {
            clock.compare(report(ms, 24), at(ms + late));
        }
        let mut age = |ms: u32, late: u32| {
            let said = clock.made(ms.wrapping_mul(24), at(ms + late))?;
            Some((at(ms + late) - said).as_millis())
        };
        for late in [80, 300, 2000, 90] {
            let said = age(4200, late).unwrap();
            // The last report was made 0.2 seconds before.
            let right = u128::from(late - 80 + 200);
            assert!(said.abs_diff(right) <= 1, "{late}: {said}");
        }
        // A little faster than any report.
        assert!(age(4300, 9).unwrap().abs_diff(229) <= 1);
        assert_eq!(age(9200, 0), None, "without a report since long ago");
    }

    #[test]
    fn a_timestamp_that_is_off_changes_nothing_for_the_next_ones() {
        let mut clock = Clock::default();
        let began = Instant::now();
        let at = |ms: u32| began + Duration::from_millis(ms.into());
        clock.compare(report(0, 24), at(0));
        clock.compare(report(1000, 24), at(1000));
        let mut made = |ms: u32, says: u32| {
            let made = clock.made(says * 24, at(ms));
            made.map(|made| (at(ms) - made).as_millis())
        };
        assert_eq!(made(1100, 1100), Some(100));
        assert_eq!(made(1200, 3700), None, "ahead");
        assert_eq!(made(1300, 1300), Some(300));
        assert!(made(1400, 400).unwrap() >= 999, "back");
        assert_eq!(made(1500, 1500), Some(500));
    }

    #[test]
    fn with_another_clock_nobody_can_tell() {
        let mut clock = Clock::default();
        let began = Instant::now();
        clock.compare(report(0, 24), began);
        // The reports are right, and the frames do not follow them.
        let mut is_dated = |second: u32, ticks: u32| {
            let come = began + Duration::from_secs(second.into());
            clock.compare(report(second * 1000, 24), come);
            clock.made(second * ticks, come).is_some()
        };
        assert!(is_dated(1, 24_000));
        assert!(!is_dated(2, 90_000));
        assert!(!is_dated(3, 90_000));
        assert!(is_dated(4, 24_000));
    }

    #[test]
    fn reports_that_come_all_at_once_were_late() {
        let mut clock = Clock::default();
        let began = Instant::now();
        let mut is_dated = |sent: u32, came: u32| {
            let come = began + Duration::from_millis(came.into());
            clock.compare(report(sent, 24), come);
            clock.made(sent * 24, come).is_some()
        };
        assert!(!is_dated(0, 4000));
        assert!(!is_dated(1000, 4000));
        assert!(!is_dated(2000, 4000));
        assert!(!is_dated(3000, 4000));
        assert!(!is_dated(4000, 4060));
        assert!(is_dated(5000, 5060));
    }

    #[test]
    fn nothing_is_dated_unless_the_reports_agree() {
        let (mut clock, began) = (Clock::default(), Instant::now());
        let at = |ms: u32| began + Duration::from_millis(ms.into());
        let mut dates = |ms: u32, report: Option<Report>| {
            if let Some(report) = report {
                clock.compare(report, at(ms));
            }
            clock.made(ms * 24, at(ms)).is_some()
        };
        assert!(!dates(0, None));
        assert!(!dates(500, Some(report(500, 24))), "one says nothing");
        assert!(!dates(600, Some(report(600, 24))), "too close to it");
        assert!(dates(1500, Some(report(1500, 24))));
        assert!(dates(6000, None));
        assert!(!dates(6600, None), "no more reports");
        assert!(dates(7000, Some(report(7000, 24))));
        // Set back, and then right again.
        assert!(dates(8000, Some(report(3000, 24))));
        assert!(!dates(9000, Some(report(9000, 90))), "another speed");
        assert!(!dates(10_000, Some(report(10_000, 90))));
    }

    #[test]
    fn the_reports_of_the_video_are_read_and_no_others() {
        let (mut phone, film) = Phone::new();
        let mut viewer = film.watch();
        let packet = |of: Report, kind: u8| {
            let mut packet = vec![0x80, kind, 0, 6];
            packet.extend(of.sender.to_be_bytes());
            packet.extend(of.time.to_be_bytes());
            packet.extend(of.timestamp.to_be_bytes());
            packet.extend([0; 8]);
            packet
        };
        let mut is_dated = |sender: u32, kind: u8| {
            phone.plain(0);
            for ms in [0, 1000] {
                let from = Report {
                    sender,
                    ..report(ms, 24)
                };
                phone.arrives(&packet(from, kind));
                phone.now += Duration::from_secs(1);
            }
            phone.arrives(&packet(report(0, 24), SENDER_REPORT)[..19]);
            phone.key(1, true);
            phone.plain(2);
            let frame = std::iter::from_fn(|| viewer.frames.try_recv().ok()).last();
            frame.unwrap().made.is_some()
        };
        assert!(!is_dated(6, SENDER_REPORT), "of something else");
        assert!(!is_dated(5, 202), "no report");
        assert!(is_dated(5, SENDER_REPORT));
    }

    #[test]
    fn it_does_not_ask_while_an_input_runs() {
        let (mut phone, film) = Phone::new();
        let _viewer = film.watch();
        phone.is_busy = true;
        for _ in 0..200 {
            phone.plain(1);
        }
        assert_eq!(phone.asked, 0);
        phone.is_busy = false;
        phone.plain(1);
        assert_eq!(phone.asked, 1);
    }

    #[test]
    fn somebody_slow_holds_up_nobody() {
        let (mut phone, film) = Phone::new();
        let mut slow = film.watch();
        phone.plain(0);
        phone.key(1, true);
        for _ in 0..500 {
            phone.plain(2);
        }
        let lagged = slow.frames.try_recv();
        assert!(lagged.is_err());
        assert!(slow.frames.try_recv().is_ok());
    }

    #[test]
    fn it_reads_what_the_iphone_said_about_how_to_decode() {
        let mut sets = Parameters::default();
        for set in SETS {
            assert!(sets.all().is_none());
            sets.note(&set);
        }
        assert_eq!(sets.all().unwrap(), SETS.each_ref().map(|s| &s[..]));
    }

    #[test]
    fn a_frame_must_reach_the_report_used_to_date_it() {
        let mut clock = Clock::default();
        let start = Instant::now();
        let now = start + Duration::from_secs(1);
        clock.compare(report(0, 24), start);
        clock.compare(report(1000, 24), now);
        assert!(clock.through(start, 23_999).is_none());
        let through = clock.through(start, 24_000).unwrap();
        assert!(through > start && through <= now);
    }

    #[test]
    #[ignore]
    fn perf_t2_suite_rtp_hevc_reassembly() {
        for mode in ["ordered", "reverse", "loss"] {
            let (mut source, _) = Phone::new();
            let mut packets = vec![source.packet(&[70, 1])];
            source.next_frame();
            for _ in 0..8 {
                for unit in SETS {
                    packets.push(source.packet(&unit));
                }
            }
            for i in 0..128 {
                let mut payload = [42; 1200];
                payload[..3].copy_from_slice(&[
                    PIECE << 1,
                    1,
                    KEY | if i == 0 {
                        128
                    } else if i == 127 {
                        64
                    } else {
                        0
                    },
                ]);
                packets.push(source.packet(&payload));
            }
            packets.last_mut().unwrap()[1] |= 128;
            if mode == "reverse" {
                packets[1..].reverse();
            }
            if mode == "loss" {
                packets.remove(40);
            }
            let mut expected = joined(&[&SETS[0], &SETS[1], &SETS[2], &[KEY << 1, 1]]);
            expected.extend(std::iter::repeat_n(42, 128 * 1197));
            crate::control::picture::bench_t2(mode, || {
                let (mut phone, film) = Phone::new();
                let mut viewer = film.watch();
                for packet in &packets {
                    phone.arrives(std::hint::black_box(packet));
                }
                let got = viewer.frames.try_recv().ok();
                if mode == "loss" {
                    assert!(got.is_none());
                } else {
                    assert_eq!(&*got.unwrap().data, expected);
                }
            });
        }
    }

    #[test]
    fn repeated_sets_and_fragmented_parameters_keep_the_last_complete_value() {
        let (mut phone, film) = Phone::new();
        let mut viewer = film.watch();
        phone.plain(0);
        for unit in SETS {
            phone.sends(&unit);
        }
        let allocated = phone.reel.parameters.0[0].as_deref().unwrap().as_ptr();
        phone.sends(&SETS[0]);
        assert_eq!(
            allocated,
            phone.reel.parameters.0[0].as_deref().unwrap().as_ptr()
        );
        phone.sends(&[PIECE << 1, 1, 128 | 32, 42]);
        phone.sends(&[PIECE << 1, 1, 64 | 32, 43]);
        let mut packet = phone.packet(&[KEY << 1, 1, 99]);
        packet[1] |= 128;
        phone.arrives(&packet);
        assert_eq!(
            frames(&mut viewer),
            vec![(
                true,
                joined(&[&[64, 1, 42, 43], &SETS[1], &SETS[2], &[KEY << 1, 1, 99]])
            )]
        );
    }
}
