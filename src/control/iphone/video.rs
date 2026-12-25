//! Puts the packets of the screen stream together to whole frames, without decoding them.
//!
//! HEVC over RTP, as RFC 7798 describes it. When a packet is lost, nothing is handed out
//! until the next key frame, because every frame builds on the one before.

use std::{collections::BTreeMap, time::Duration};

use idevice::core_device::{RtpPacket, build_keyframe_request, is_rtcp};
use tokio::time::Instant;

use super::motion::VIDEO;
use crate::control::watching::{Film, VideoFrame};

/// RFC 7798 sets this for every HEVC stream.
const TICKS: f64 = 90_000.0;
/// A clock may run this much faster than another one.
const DRIFT: f64 = 1e-4;
/// A picture cannot come this much sooner than the first one did. Then the ticks are
/// not what they should be.
const TOO_SOON: f64 = 3.0;
/// How long to wait for a packet that others have overtaken.
const OVERTAKEN: Duration = Duration::from_millis(100);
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

pub struct Reel {
    film: Film,
    /// Who asks, see [`crate::media::Stream::id`].
    id: u32,
    clock: Clock,
    parameters: Parameters,
    order: Order,
    frame: Option<Frame>,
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
            id,
            clock: Clock::default(),
            parameters: Parameters::default(),
            order: Order::default(),
            frame: None,
            is_broken: true,
            sender: None,
            begun: 0,
            wants_key: false,
            asked: None,
            requests: 0,
        }
    }

    /// Take a packet. Gives what to send back, a request for a key frame. Without
    /// anybody who watches, it only remembers how to decode the video.
    pub fn take(&mut self, datagram: &[u8], now: Instant) -> Option<Vec<u8>> {
        if is_rtcp(datagram) {
            return None;
        }
        let packet = RtpPacket::parse(datagram).filter(|p| p.payload_type == VIDEO)?;
        if self.sender.replace(packet.ssrc) != Some(packet.ssrc) {
            self.clock = Clock::default();
            self.starts_anew();
        }
        let made = self.clock.made(packet.timestamp, now);
        // Also when the frame around them is not whole, like the very first one. They may
        // come only once.
        self.parameters.note(packet.payload);
        if !self.film.is_watched() {
            self.starts_anew();
            self.wants_key = false;
            return None;
        }
        let begun = self.film.begun();
        if begun != self.begun {
            (self.begun, self.wants_key, self.asked) = (begun, true, None);
        }
        let piece = Piece {
            timestamp: packet.timestamp,
            made,
            payload: packet.payload.to_vec(),
        };
        if !self.order.put(packet.sequence_number, piece, now) {
            self.starts_anew();
        }
        while let Some(next) = self.order.next(now) {
            match next {
                Next::Lost => {
                    self.breaks();
                    self.frame = None;
                }
                Next::Piece(piece) => self.add(piece),
            }
        }
        self.request(packet.ssrc, now)
    }

    fn starts_anew(&mut self) {
        self.order = Order::default();
        self.frame = None;
        self.breaks();
    }

    fn breaks(&mut self) {
        self.is_broken = true;
        self.wants_key = true;
    }

    fn add(&mut self, piece: Piece) {
        let is_new = |frame: &Frame| frame.timestamp != piece.timestamp;
        if self.frame.as_ref().is_none_or(is_new) {
            // Without an earlier frame, nobody knows if this is the first packet.
            let is_whole = self.frame.is_some();
            if let Some(frame) = self.frame.take() {
                self.finish(frame);
            }
            self.frame = Some(Frame {
                timestamp: piece.timestamp,
                made: piece.made,
                is_whole,
                units: Vec::new(),
                open: None,
                bytes: 0,
            });
        }
        if let Some(frame) = &mut self.frame {
            frame.made = frame.made.min(piece.made);
            frame.is_whole &= frame.add(&piece.payload).is_some();
        }
    }

    fn finish(&mut self, frame: Frame) {
        if !frame.is_whole || frame.open.is_some() {
            self.breaks();
            return;
        }
        for unit in &frame.units {
            self.parameters.keep(unit);
        }
        let is_key = frame.is_key();
        if self.is_broken && !is_key {
            return;
        }
        let mut data = Vec::with_capacity(frame.bytes + 256);
        if is_key {
            let Some(sets) = self.parameters.all() else {
                self.breaks();
                return;
            };
            for set in sets {
                data.extend(START);
                data.extend(set);
            }
            (self.is_broken, self.wants_key, self.asked) = (false, false, None);
        }
        for unit in &frame.units {
            // The key frame has them in front already.
            if !(is_key && Parameters::place(unit).is_some()) {
                data.extend(START);
                data.extend(unit);
            }
        }
        self.film.show(VideoFrame {
            is_key,
            data: data.into(),
            made: frame.made,
        });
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

/// Says when a frame was made, as far as its packets tell.
#[derive(Default)]
struct Clock {
    /// When the first packet came, and its timestamp.
    first: Option<(Instant, u32)>,
    /// The last timestamp, counted from the first without starting over.
    last: i64,
    /// The shortest delay, compared with the first packet, and when it was seen.
    shortest: Option<(f64, Instant)>,
    is_wrong: bool,
}

impl Clock {
    fn made(&mut self, timestamp: u32, now: Instant) -> Option<Instant> {
        let (began, first) = *self.first.get_or_insert((now, timestamp));
        let before = first.wrapping_add(self.last as u32);
        // Signed, because a packet can be overtaken.
        self.last += i64::from(timestamp.wrapping_sub(before).cast_signed());
        let delay = (now - began).as_secs_f64() - self.last as f64 / TICKS;
        self.is_wrong |= delay < -TOO_SOON;
        let known = self
            .shortest
            .map(|(delay, at)| delay + (now - at).as_secs_f64() * DRIFT);
        let shortest = known.map_or(delay, |known| known.min(delay));
        self.shortest = Some((shortest, now));
        let late = Duration::try_from_secs_f64(delay - shortest).ok()?;
        now.checked_sub(late).filter(|_| !self.is_wrong)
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
        if let Some(place) = Self::place(unit) {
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
    is_whole: bool,
    units: Vec<Vec<u8>>,
    /// A unit that came in pieces so far.
    open: Option<Vec<u8>>,
    bytes: usize,
}

impl Frame {
    fn is_key(&self) -> bool {
        let kinds = self.units.iter().filter_map(|unit| unit.first());
        kinds.into_iter().any(|b| (16..=23).contains(&kind_of(*b)))
    }

    /// `None` when something is missing or makes no sense.
    fn add(&mut self, payload: &[u8]) -> Option<()> {
        self.bytes += payload.len();
        if self.bytes > MOST_BYTES {
            self.units = Vec::new();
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
                self.units.extend(units.into_iter().map(<[u8]>::to_vec));
            }
            PIECE => {
                let (&[first, second, about], data) = payload.split_first_chunk()?;
                if about & 0x80 != 0 {
                    if self.open.is_some() {
                        return None;
                    }
                    // The header of the whole unit, with its own type.
                    self.open = Some(vec![first & 0x81 | (about & 0x3f) << 1, second]);
                }
                self.open.as_mut()?.extend(data);
                if about & 0x40 != 0 {
                    self.units.extend(self.open.take());
                }
            }
            // Only marks where a frame begins, or nothing that a decoder knows.
            35 | 50.. => {}
            _ => self.units.push(payload.to_vec()),
        }
        Some(())
    }
}

struct Piece {
    timestamp: u32,
    made: Option<Instant>,
    payload: Vec<u8>,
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

impl Order {
    /// `false` when the numbers make no sense any more.
    fn put(&mut self, number: u16, piece: Piece, now: Instant) -> bool {
        let next = *self.next.get_or_insert(number.into());
        let ahead = number.wrapping_sub(next as u16).cast_signed();
        if usize::from(ahead.unsigned_abs()) > MOST_PACKETS {
            return false;
        }
        // One that comes too late was given up already.
        if ahead >= 0 {
            self.early.insert(next + i64::from(ahead), piece);
        }
        if ahead > 0 {
            self.missing.get_or_insert(now);
        }
        true
    }

    fn next(&mut self, now: Instant) -> Option<Next> {
        let next = self.next.as_mut()?;
        if let Some(piece) = self.early.remove(next) {
            *next += 1;
            // Another one may be missing, for less time than this one was.
            self.missing = (!self.early.is_empty()).then_some(now);
            return Some(Next::Piece(piece));
        }
        if now < self.missing? + OVERTAKEN {
            return None;
        }
        *next = *self.early.first_key_value()?.0;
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
            };
            (phone, film)
        }

        fn packet(&mut self, payload: &[u8]) -> Vec<u8> {
            let mut packet = vec![0x80, VIDEO];
            packet.extend(self.number.to_be_bytes());
            packet.extend(self.time.to_be_bytes());
            packet.extend([0, 0, 0, 5]);
            packet.extend(payload);
            self.number = self.number.wrapping_add(1);
            packet
        }

        fn arrives(&mut self, packet: &[u8]) {
            self.asked += usize::from(self.reel.take(packet, self.now).is_some());
        }

        fn sends(&mut self, payload: &[u8]) {
            let packet = self.packet(payload);
            self.arrives(&packet);
        }

        /// A sixtieth of a second later.
        fn next_frame(&mut self) {
            self.time = self.time.wrapping_add(1500);
            self.now += Duration::from_micros(16_667);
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
        let request = phone.reel.take(&packet, phone.now).unwrap();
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

    #[test]
    fn a_frame_that_came_late_was_made_earlier() {
        let mut clock = Clock::default();
        let began = Instant::now();
        let mut made = |ms: u32, late: u64| {
            let made = began + Duration::from_millis(ms.into());
            let come = made + Duration::from_millis(late);
            let said = clock.made(ms.wrapping_mul(90), come)?;
            Some(said.saturating_duration_since(made).as_millis())
        };
        // The first ones were slow themselves.
        assert_eq!(made(0, 200), Some(200));
        assert!(made(100, 80).unwrap() <= 81);
        for late in [80, 300, 2000, 90] {
            assert!(made(5000, late).unwrap() <= 81, "{late}");
        }
        // Long after, clocks may have drifted a little apart.
        assert!(made(600_000, 900).unwrap() <= 81 + 60);
    }

    #[test]
    fn with_another_clock_nobody_can_tell() {
        let mut clock = Clock::default();
        let began = Instant::now();
        let mut made = |second: u32| {
            let come = began + Duration::from_secs(second.into());
            clock.made(second * 600_000, come)
        };
        made(0);
        assert_eq!(made(1), None);
        assert_eq!(made(2), None);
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
}
