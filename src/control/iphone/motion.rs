//! Notices that the screen changed from the size of the video frames alone.
//!
//! The iPhone sends HEVC over RTP without encryption, about 60 frames a second
//! even when nothing moves. On a phone, frames of a still screen were within a few
//! bytes of each other, and the first ones after a tap were several times larger.
//! So nothing has to be decoded. This says that something changed, never what.
//!
//! While the screen is shared, an iPhone with a notch shows a pill in its status
//! bar that pulses all the time. Its frames were between 950 and 1750 bytes, and the
//! first ones after a tap at least 3600. So small frames count as still too, and a
//! change has to stand out from the largest of them.
//!
//! After a key frame that was asked for, the frames of a still screen are larger for a
//! moment, as if something had changed. So until they are small again nobody can tell,
//! and whatever really changed meanwhile counts as changed at the end of it.

use std::{collections::VecDeque, time::Duration};

use idevice::core_device::{RtpPacket, is_rtcp};
use tokio::time::Instant;

use crate::control::Scene;

/// The type of the video packets.
pub const VIDEO: u8 = 100;
/// This many frames of the same size in a row are a still screen.
const STILL_FRAMES: u32 = 5;
/// Sizes this close are the same. Seen on a still screen: 646 to 657 bytes.
const SAME: usize = 16;
/// A frame up to this size shows no more than the pulsing pill.
const SMALL: usize = 2000;
/// This many small frames in a row are a still screen too. The first time it takes
/// longer, because the frames are also small while the pill fades in.
const SMALL_FRAMES: u32 = 8;
const SMALL_FRAMES_FIRST: u32 = 30;
/// Small frames that differ by more are not from a still screen without the pill.
/// Without it, a single one was up to 100 bytes larger now and then.
const FLICKER: usize = 150;
/// One pulse took about 41 frames.
const PULSE: usize = 45;
/// A key frame came 0.1 to 0.15 seconds after the request. After this long, it is lost.
const KEY_LATEST: Duration = Duration::from_secs(1);

/// A packet still missing after this long is lost to the video assembler.
/// A short interval alone never proves that the sequence is complete.
pub(super) const VIDEO_GAP: Duration = super::video::OVERTAKEN;

/// Separate from the movement detector. Doubt here must never trigger a key
/// request, delay an input or change how a normal tap settles.
#[derive(Default)]
struct Coverage {
    sender: u32,
    sequence: u16,
    stamp: u32,
    frame: Option<Instant>,
    fragment: Option<(u8, u8, u8)>,
    picture: bool,
    ended: bool,
    bytes: usize,
    previous: usize,
    steady: u32,
    since: Option<Instant>,
}

impl Coverage {
    /// No buffering. Even a reorder starts a new interval for comparisons.
    /// Only a marked, complete frame after a known boundary can extend it.
    fn packet(
        &mut self,
        sender: u32,
        sequence: u16,
        stamp: u32,
        payload: &[u8],
        marker: bool,
        now: Instant,
    ) -> Option<(Instant, Instant)> {
        let advance = stamp.wrapping_sub(self.stamp).cast_signed();
        let new = advance != 0;
        if self
            .frame
            .is_none_or(|at| now.duration_since(at) >= VIDEO_GAP)
            || sender != self.sender
            || sequence != self.sequence.wrapping_add(1)
            || !(0..super::video::MAX_FRAME_TICKS).contains(&advance)
            || new != self.ended
        {
            *self = Self::default();
        }
        if new || self.frame.is_none() {
            self.frame = Some(now);
            self.bytes = 0;
            self.picture = false;
            self.ended = false;
        }
        self.sender = sender;
        self.sequence = sequence;
        self.stamp = stamp;
        if !self.add(payload) || (marker && self.fragment.is_some()) {
            *self = Self::default();
            return None;
        }
        self.bytes = self.bytes.saturating_add(payload.len());
        self.ended = marker;
        if !marker {
            return None;
        }
        if !self.picture {
            *self = Self::default();
            return None;
        }
        // Do not inherit a still scene from before a gap. The first frame
        // may itself have started before we began listening.
        if self.since.is_none() {
            self.steady = if self.bytes.abs_diff(self.previous) <= SAME {
                self.steady + 1
            } else {
                0
            };
            self.previous = self.bytes;
            if self.steady <= STILL_FRAMES {
                return None;
            }
        }
        Some((*self.since.get_or_insert(now), now))
    }

    fn add(&mut self, payload: &[u8]) -> bool {
        let Some(&[first, second]) = payload.first_chunk::<2>() else {
            return false;
        };
        if first & 0x80 != 0 || second & 7 == 0 || payload.len() < 3 {
            return false;
        }
        let kind = (first >> 1) & 0x3f;
        if kind == 49 {
            let header = payload[2];
            let (start, end, unit) = (header & 128 != 0, header & 64 != 0, header & 63);
            if payload.len() < 4 || unit >= 48 || (start && end) {
                return false;
            }
            // Every piece repeats the layer and temporal ID as well as the unit type.
            let identity = (first, second, unit);
            if start {
                if self.fragment.replace(identity).is_some() {
                    return false;
                }
            } else if self.fragment != Some(identity) {
                return false;
            }
            if end {
                self.fragment = None;
                self.picture |= unit < 32;
            }
            return true;
        }
        if self.fragment.is_some() || kind > 48 {
            return false;
        }
        if kind == 48 {
            let mut rest = &payload[2..];
            while !rest.is_empty() {
                let Some((length, data)) = rest.split_first_chunk::<2>() else {
                    return false;
                };
                let size = usize::from(u16::from_be_bytes(*length));
                if size < 3 || size > data.len() || (data[0] >> 1) & 63 >= 48 {
                    return false;
                }
                if !self.add(&data[..size]) {
                    return false;
                }
                rest = &data[size..];
            }
        } else {
            self.picture |= kind < 32;
        }
        true
    }
}

#[derive(Default)]
pub struct Motion {
    frame: Option<Frame>,
    /// Only advancing video frames count, even if control packets keep arriving.
    pub(super) video_span: Option<(Instant, Instant)>,
    coverage: Coverage,
    /// The size of the last frame, and how many before it had the same.
    size: usize,
    same: u32,
    /// The last small frames, and how many of them came in a row.
    small: VecDeque<usize>,
    small_in_a_row: u32,
    scene: Scene,
    // Only a scene inferred from a matching sender report is revoked
    // on the first fragment, even if it is too small to show a spike.
    silent: bool,
    /// When a key frame was asked for that has not come yet.
    asked: Option<Instant>,
    /// The frames are not back to normal after that.
    is_unsure: bool,
    /// A request interrupted a still scene. Until the key frame actually
    /// arrives, the first larger non-key frame can still show a new onset.
    awaiting_spike: bool,
}

struct Frame {
    timestamp: u32,
    bytes: usize,
    /// Complete in itself, so it is large even when nothing has changed.
    is_key: bool,
}

impl Motion {
    /// Take a video packet. Gives the scene when it is another one now.
    pub fn take(&mut self, datagram: &[u8], now: Instant) -> Option<Scene> {
        if is_rtcp(datagram) {
            return None;
        }
        let Some(packet) = RtpPacket::parse(datagram).filter(|p| p.payload_type == VIDEO) else {
            self.break_coverage();
            return None;
        };
        let before = self.scene;
        self.silent_since(None, now);
        self.video_span = self.coverage.packet(
            packet.ssrc,
            packet.sequence_number,
            packet.timestamp,
            packet.payload,
            datagram[1] & 0x80 != 0,
            now,
        );
        let Some(kind) = unit_kind(packet.payload) else {
            return (before != self.scene).then_some(self.scene);
        };
        if self
            .frame
            .as_ref()
            .is_none_or(|f| f.timestamp != packet.timestamp)
        {
            let new = Frame {
                timestamp: packet.timestamp,
                bytes: 0,
                is_key: false,
            };
            if let Some(old) = self.frame.replace(new) {
                if !old.is_key {
                    self.finish(old.bytes, now);
                } else if self.asked.take().is_some() {
                    self.awaiting_spike = false;
                    (self.same, self.small_in_a_row) = (0, 0);
                }
            }
        }
        let frame = self.frame.as_mut()?;
        frame.bytes += packet.payload.len();
        frame.is_key |= matches!(kind, 16..=23 | 32..=34);
        // It counts as soon as enough of it is there.
        let usual = self.small.iter().copied().fold(self.size, usize::max);
        if (self.scene.is_still || self.awaiting_spike)
            && !frame.is_key
            && frame.bytes > usual + usual / 2 + SAME
        {
            self.awaiting_spike = false;
            self.scene = Scene {
                is_still: false,
                changed: Some(now),
                ..self.scene
            };
            self.same = 0;
            self.small_in_a_row = 0;
        }
        if self.scene.is_still && !before.is_still {
            self.scene.settled = Some(now);
        }
        (self.scene != before).then_some(self.scene)
    }

    fn break_coverage(&mut self) {
        self.coverage = Coverage::default();
        self.video_span = None;
    }

    /// A key frame is about to be asked for. Gives the scene when it is another one now.
    pub fn asks_for_key(&mut self, now: Instant) -> Option<Scene> {
        let before = self.scene;
        self.break_coverage();
        self.silent = false;
        self.asked = Some(now);
        self.is_unsure = true;
        self.awaiting_spike = self.scene.is_still;
        if self.scene.is_still {
            self.scene = Scene {
                is_still: false,
                changed: Some(now),
                ..self.scene
            };
        }
        (self.scene != before).then_some(self.scene)
    }

    /// The frames of a still screen are not all about the same size, so a small
    /// change does not stand out.
    pub fn is_flickering(&self) -> bool {
        let smallest = self.small.iter().min();
        let largest = self.small.iter().max();
        smallest
            .zip(largest)
            .is_some_and(|(smallest, largest)| largest - smallest > FLICKER)
    }

    pub(super) fn silent_since(&mut self, proof: Option<Instant>, now: Instant) -> Option<Scene> {
        if self.silent && proof.is_none() {
            self.silent = false;
            self.scene.is_still = false;
            self.scene.changed = Some(now);
            return Some(self.scene);
        }
        let began = proof?;
        if self.scene.is_still
            || now < began + crate::control::PAD_QUIET
            || self.scene.last_moved().is_some_and(|at| at > began)
            || self
                .asked
                .is_some_and(|at| at > began || !self.frame.as_ref().is_some_and(|f| f.is_key))
        {
            return None;
        }
        // Do not finish this frame a second time on the next timestamp,
        // or carry its run of small frames across a break in coverage.
        self.frame = None;
        self.same = 0;
        self.small_in_a_row = 0;
        self.asked = None;
        self.awaiting_spike = false;
        self.is_unsure = false;
        self.silent = true;
        self.scene = Scene {
            is_still: true,
            changed: Some(began),
            settled: Some(began),
        };
        Some(self.scene)
    }

    fn finish(&mut self, bytes: usize, now: Instant) {
        if bytes.abs_diff(self.size) <= SAME {
            self.same += 1;
        } else {
            self.same = 0;
        }
        if bytes <= SMALL {
            self.small_in_a_row += 1;
            self.small.push_back(bytes);
            if self.small.len() > PULSE {
                self.small.pop_front();
            }
        } else {
            self.small_in_a_row = 0;
        }
        let enough = if self.scene.changed.is_none() {
            SMALL_FRAMES_FIRST
        } else {
            SMALL_FRAMES
        };
        // A frame that is a little larger now and then changes nothing. What is
        // normal stays as it was until there is something new to compare with.
        let is_coming = self.asked.is_some_and(|asked| now < asked + KEY_LATEST);
        if !is_coming && (self.same >= STILL_FRAMES || self.small_in_a_row >= enough) {
            if std::mem::take(&mut self.is_unsure) {
                self.awaiting_spike = false;
                self.scene.changed = Some(now);
            }
            self.scene.is_still = true;
        }
        if !self.scene.is_still || self.same > 0 {
            self.size = bytes;
        }
    }
}

/// The type of the HEVC unit in a packet (RFC 7798). Key frames are 16 to 23 and
/// come with parameter sets, 32 to 34.
fn unit_kind(payload: &[u8]) -> Option<u8> {
    let kind = |byte: u8| (byte >> 1) & 0x3f;
    match kind(*payload.first()?) {
        // Several units in one packet, each after its length. The first tells enough.
        48 => payload.get(4).map(|b| kind(*b)),
        // A piece of a unit. Its header holds the type in the low bits.
        49 => payload.get(2).map(|b| b & 0x3f),
        other => Some(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(timestamp: u32, header: &[u8], size: usize) -> Vec<u8> {
        let mut packet = vec![0x80, 100, 0, 0];
        packet.extend(timestamp.to_be_bytes());
        packet.extend([0, 0, 0, 1]);
        packet.extend(header);
        packet.resize(12 + size, 0);
        packet
    }

    const PLAIN: [u8; 2] = [1 << 1, 1];

    #[test]
    fn video_coverage_requires_new_frames_and_restarts_after_a_gap() {
        let mut motion = Motion::default();
        let start = Instant::now();
        let feed = |motion: &mut Motion, seq: u16, now| {
            let mut bytes = packet(u32::from(seq) * 400, &PLAIN, 600);
            bytes[1] |= 128;
            bytes[2..4].copy_from_slice(&seq.to_be_bytes());
            motion.take(&bytes, now);
        };
        for i in 0..10 {
            feed(
                &mut motion,
                i,
                start + Duration::from_millis(u64::from(i) * 17),
            );
        }
        assert!(motion.video_span.is_some());
        let resumed = start + Duration::from_millis(9 * 17) + VIDEO_GAP;
        feed(&mut motion, 10, resumed);
        assert!(motion.video_span.is_none());
        for i in 1..10 {
            feed(
                &mut motion,
                10 + i,
                resumed + Duration::from_millis(u64::from(i) * 17),
            );
        }
        assert!(motion.video_span.unwrap().0 >= resumed);
        motion.asks_for_key(resumed + Duration::from_millis(170));
        assert!(motion.video_span.is_none());
    }

    /// Counts the changes in frames of these sizes, and says if it ends still.
    fn count(motion: &mut Motion, sizes: &[usize]) -> (usize, bool) {
        let from = motion.frame.as_ref().map_or(0, |f| f.timestamp + 1);
        let mut changes = 0;
        for (t, size) in (from..).zip(sizes) {
            let scene = motion.take(&packet(t, &PLAIN, *size), Instant::now());
            changes += usize::from(scene.is_some_and(|s| !s.is_still));
        }
        (changes, motion.scene.is_still)
    }

    /// Sizes from a phone: a still calculator, and the start of a tap on it.
    const STILL: [usize; 10] = [647, 647, 646, 646, 647, 657, 656, 650, 649, 649];
    const TAP: [usize; 9] = [743, 1427, 3465, 4006, 2781, 3530, 2910, 1485, 2284];

    #[test]
    fn a_report_can_settle_a_stopped_animation_or_requested_key_until_the_next_fragment() {
        for key in [false, true] {
            let mut motion = Motion::default();
            count(&mut motion, &STILL);
            if key {
                motion.asks_for_key(Instant::now());
                let mut idr = packet(900_000, &[19 << 1, 1], 30_000);
                idr[1] |= 128;
                motion.take(&idr, Instant::now());
            } else {
                count(&mut motion, &TAP.repeat(5));
                count(&mut motion, &[647; 3]);
            }
            let began = Instant::now();
            let later = began + Duration::from_millis(900);
            assert!(!motion.scene.is_still);
            assert!(
                motion
                    .silent_since(Some(began), began + Duration::from_millis(100))
                    .is_none()
            );
            assert!(motion.silent_since(None, later).is_none());
            let still = motion.silent_since(Some(began), later).unwrap();
            assert!(still.is_still);
            assert_eq!(still.last_moved(), Some(began));
            let changed = motion.take(&packet(900_001, &PLAIN, 3), later).unwrap();
            assert!(!changed.is_still);
            assert_eq!(changed.changed, Some(later));
            assert!(motion.silent_since(Some(began), later).is_none());
        }
    }

    #[test]
    fn a_tap_on_a_still_screen_is_one_change() {
        let mut motion = Motion::default();
        assert_eq!(count(&mut motion, &STILL), (0, true));
        assert_eq!(count(&mut motion, &TAP), (1, false));
        assert_eq!(count(&mut motion, &STILL), (0, true));
        assert_eq!(count(&mut motion, &TAP), (1, false));
    }

    #[test]
    fn a_screen_that_moves_for_long_was_last_seen_moving_when_it_settled() {
        let mut motion = Motion::default();
        let start = Instant::now();
        let mut now = start;
        let mut shows = |motion: &mut Motion, from: u32, sizes: &[usize]| {
            for (t, size) in (from..).zip(sizes) {
                now += std::time::Duration::from_millis(16);
                motion.take(&packet(t, &PLAIN, *size), now);
            }
            now
        };
        shows(&mut motion, 1, &STILL);
        let moves = shows(&mut motion, 100, &TAP.repeat(20));
        assert!(!motion.scene.is_still);
        shows(&mut motion, 1000, &STILL);
        assert!(motion.scene.is_still);
        assert!(motion.scene.changed.unwrap() < start + std::time::Duration::from_secs(1));
        assert!(motion.scene.settled.unwrap() > moves);
        assert_eq!(motion.scene.last_moved(), motion.scene.settled);
    }

    #[test]
    fn frames_that_are_only_a_little_larger_are_no_change() {
        let mut motion = Motion::default();
        count(&mut motion, &STILL);
        let sizes = [717, 669, 648, 743, 648, 726, 717, 649];
        assert_eq!(count(&mut motion, &sizes), (0, true));
        assert!(!motion.is_flickering());
        assert_eq!(count(&mut motion, &TAP), (1, false));
        for _ in 0..5 {
            count(&mut motion, &STILL);
        }
        assert!(!motion.is_flickering());
    }

    #[test]
    fn a_stream_that_just_started_or_never_rests_shows_no_change() {
        let mut motion = Motion::default();
        let start = [297, 285, 379, 511, 666, 751, 1027, 1478, 2226, 2490, 3302];
        assert_eq!(count(&mut motion, &start), (0, false));
        for _ in 0..5 {
            assert_eq!(count(&mut motion, &TAP), (0, false));
        }
    }

    /// Sizes from a phone with the pill: the start of the stream, a still calculator,
    /// and a tap on it.
    const PILL_START: [usize; 45] = [
        435, 422, 567, 705, 982, 1174, 1438, 2071, 2604, 2832, 3461, 4524, 4612, 5501, 5965, 5861,
        7772, 7433, 7363, 8634, 8601, 11660, 25570, 6530, 3346, 2476, 2138, 1574, 1399, 1220, 1170,
        1048, 1015, 1059, 1107, 1132, 1250, 1250, 1290, 1327, 1325, 1338, 1422, 1397, 1386,
    ];
    const PILL: [usize; 48] = [
        1160, 1115, 1207, 1094, 1272, 1326, 1392, 1365, 1437, 1438, 1460, 1671, 1492, 1494, 1455,
        1257, 1298, 1371, 1301, 1282, 1147, 1099, 1237, 1250, 1275, 1306, 1275, 1378, 1477, 1450,
        1467, 1206, 1472, 1215, 1443, 1727, 1540, 1572, 1498, 1332, 1396, 1455, 1371, 1329, 1205,
        1178, 1126, 1020,
    ];
    const PILL_TAP: [usize; 40] = [
        3649, 5945, 5198, 4022, 3628, 2310, 1962, 2631, 2986, 3207, 3428, 3117, 3089, 3272, 3133,
        3156, 3177, 3021, 2876, 2604, 2461, 2495, 2546, 2054, 2039, 2014, 1934, 1908, 2011, 1946,
        1570, 1986, 1385, 1810, 1333, 1365, 1179, 1679, 1201, 1547,
    ];

    #[test]
    fn a_pulsing_pill_is_a_still_screen_and_a_tap_stands_out() {
        let mut motion = Motion::default();
        assert_eq!(count(&mut motion, &PILL_START), (0, false));
        for _ in 0..3 {
            for _ in 0..5 {
                assert_eq!(count(&mut motion, &PILL), (0, true));
                assert!(motion.is_flickering());
            }
            assert_eq!(count(&mut motion, &PILL_TAP), (1, true));
        }
    }

    #[test]
    fn a_key_frame_is_no_change() {
        // Alone, as a piece, and behind parameter sets.
        let sets = [48 << 1, 1, 0, 2, 32 << 1, 1];
        for header in [&[19 << 1, 1][..], &[49 << 1, 1, 0x80 | 19], &sets] {
            let mut motion = Motion::default();
            count(&mut motion, &STILL);
            let now = Instant::now();
            assert_eq!(motion.take(&packet(100, header, 1400), now), None);
            assert_eq!(motion.take(&packet(100, &PLAIN, 1400), now), None);
            assert_eq!(count(&mut motion, &TAP), (1, false));
        }
    }

    /// A frame every sixtieth of a second, from this time on.
    struct Screen {
        motion: Motion,
        time: u32,
        now: Instant,
    }

    impl Screen {
        fn still() -> Self {
            let mut screen = Self {
                motion: Motion::default(),
                time: 0,
                now: Instant::now(),
            };
            screen.shows(&PLAIN, &STILL);
            assert!(screen.motion.scene.is_still);
            screen
        }

        fn shows(&mut self, header: &[u8], sizes: &[usize]) {
            for size in sizes {
                self.time += 400;
                self.now += Duration::from_micros(16_667);
                self.motion
                    .take(&packet(self.time, header, *size), self.now);
            }
        }
    }

    const KEY: [u8; 2] = [20 << 1, 1];

    #[test]
    fn nobody_can_tell_while_a_key_frame_that_was_asked_for_comes() {
        // Also when the frames after it are not larger.
        for after in [&TAP[..], &STILL[..2]] {
            let mut screen = Screen::still();
            let asked = screen.now;
            let scene = screen.motion.asks_for_key(asked).unwrap();
            assert!(!scene.is_still);
            assert_eq!(scene.changed, Some(asked));
            screen.shows(&PLAIN, &STILL);
            assert!(!screen.motion.scene.is_still, "it is on its way");
            screen.shows(&KEY, &[30_000]);
            screen.shows(&PLAIN, after);
            assert!(!screen.motion.scene.is_still);
            assert_eq!(screen.motion.scene.changed, Some(asked));
            screen.shows(&PLAIN, &STILL);
            assert!(screen.motion.scene.is_still);
            let settled = screen.motion.scene.changed.unwrap();
            assert!(settled > asked && settled < screen.now);
            // A change after that is one like any other.
            let tapped = screen.now;
            screen.shows(&PLAIN, &TAP);
            assert!(!screen.motion.scene.is_still);
            assert!(screen.motion.scene.changed > Some(tapped));
        }
    }

    #[test]
    fn a_real_change_right_when_the_key_frame_comes_is_not_missed() {
        for before_key in [true, false] {
            let mut screen = Screen::still();
            screen.motion.asks_for_key(screen.now);
            screen.shows(&PLAIN, &STILL[..3]);
            if before_key {
                screen.shows(&PLAIN, &TAP);
            }
            screen.shows(&KEY, &[30_000]);
            if !before_key {
                screen.shows(&PLAIN, &TAP);
            }
            // Whatever was read by now may be from before the change.
            let changed = screen.now;
            assert!(!screen.motion.scene.is_still);
            screen.shows(&PLAIN, &STILL);
            assert!(screen.motion.scene.is_still);
            assert!(screen.motion.scene.changed > Some(changed));
        }
    }

    #[test]
    fn a_change_while_the_screen_moves_already_is_not_missed_either() {
        let mut screen = Screen::still();
        screen.shows(&PLAIN, &TAP);
        let began = screen.motion.scene.changed;
        assert!(!screen.motion.scene.is_still);
        assert_eq!(screen.motion.asks_for_key(screen.now), None);
        screen.shows(&KEY, &[30_000]);
        screen.shows(&PLAIN, &TAP);
        let changed = screen.now;
        screen.shows(&PLAIN, &STILL);
        assert!(screen.motion.scene.is_still);
        assert!(screen.motion.scene.changed > Some(changed));
        assert!(screen.motion.scene.changed > began);
    }

    #[test]
    fn a_lost_key_request_still_reports_a_later_non_key_spike() {
        let mut screen = Screen::still();
        let asked = screen.now;
        screen.motion.asks_for_key(asked);
        for _ in 0..3 {
            screen.shows(&PLAIN, &STILL);
        }
        assert!(!screen.motion.scene.is_still);
        assert_eq!(screen.motion.scene.changed, Some(asked));
        let down = screen.now;
        screen.shows(&PLAIN, &STILL[..7]);
        screen.shows(&PLAIN, &TAP);
        assert!(!screen.motion.scene.is_still);
        assert!(screen.motion.scene.changed > Some(down));
        let moved = screen.motion.scene.changed;
        screen.shows(&PLAIN, &TAP);
        assert_eq!(screen.motion.scene.changed, moved);
    }

    #[test]
    fn a_key_frame_that_never_comes_is_not_waited_for_long() {
        let mut screen = Screen::still();
        let asked = screen.now;
        screen.motion.asks_for_key(asked);
        for _ in 0..5 {
            screen.shows(&PLAIN, &STILL);
            assert!(!screen.motion.scene.is_still);
        }
        for _ in 0..2 {
            screen.shows(&PLAIN, &STILL);
        }
        assert!(screen.motion.scene.is_still);
        assert!(screen.motion.scene.changed >= Some(asked + KEY_LATEST));
        assert_eq!(screen.motion.scene.changed, screen.motion.scene.settled);
    }

    #[test]
    fn other_packets_do_not_split_a_frame() {
        let mut motion = Motion::default();
        count(&mut motion, &STILL);
        let now = Instant::now();
        assert_eq!(motion.take(&packet(100, &PLAIN, 600), now), None);
        for kind in [200, 72, 101] {
            let mut other = packet(7, &PLAIN, 1400);
            other[1] = kind;
            assert_eq!(motion.take(&other, now), None);
        }
        assert_eq!(motion.take(&[], now), None);
        assert_eq!(motion.take(&[0; 2000], now), None);
        assert!(motion.take(&packet(100, &PLAIN, 600), now).is_some());
    }
}
