//! Notices that the screen changed from the size of the video frames alone.
//!
//! The iPhone sends HEVC over RTP without encryption, about 60 frames a second
//! even when nothing moves. On a phone, frames of a still screen were within a few
//! bytes of each other, and the first ones after a tap were several times larger.
//! So nothing has to be decoded. This says that something changed, never what.
//!
//! While the screen is shared, an iPhone with a notch shows a pill in its status
//! bar that pulses all the time, so its frames never have the same size. How large
//! they are depends on the screen: 950 to 1750 bytes in Calculator and 2450 to 2950
//! on the Home Screen. So the pulse is learned from the screen at rest, and a change
//! has to stand out from it. The first frames after a tap had 3600 bytes and more,
//! and a change between two dark apps had some of 22000 and more.
//!
//! A change goes unnoticed if its frames are not half as large again as the largest
//! of the pulse. That matters for an app that came and went between two answers about
//! the app in front: only this stream can notice it.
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
/// When this many frames in a row are smaller, that is what is normal from now on.
const LOWER_FRAMES: u32 = 8;
/// One pulse of the pill took about 41 frames.
const PULSE: usize = 45;
/// The frames of one pulse are not all closer together than this.
const PULSE_SPREAD: usize = 150;
/// The largest frame that may belong to a pulse.
const PULSE_LARGEST: usize = 4000;
/// Once the pulse is known, this many frames in a row that do not stand out from it
/// are a still screen. With 15, a slow part in the middle of a change of app counted
/// as still.
const PULSE_FRAMES: u32 = 20;
/// A key frame came 0.1 to 0.15 seconds after the request. After this long, it is lost.
const KEY_LATEST: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Motion {
    frame: Option<Frame>,
    /// The size of the last frame, and how many before it had the same.
    size: usize,
    same: u32,
    /// The last frames that were smaller than that, and the largest of them.
    lower: (u32, usize),
    /// The last frames, and how many of them came after the last that rested.
    last: VecDeque<usize>,
    restless: usize,
    /// The largest frame of a pulse, where a still screen has one.
    pulse: Option<usize>,
    /// This many frames in a row fit the pulse.
    fitting: u32,
    scene: Scene,
    /// When a key frame was asked for that has not come yet.
    asked: Option<Instant>,
    /// The frames are not back to normal after that.
    is_unsure: bool,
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
        let packet = RtpPacket::parse(datagram).filter(|p| p.payload_type == VIDEO)?;
        let kind = unit_kind(packet.payload)?;
        let before = self.scene;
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
                    (self.same, self.fitting, self.lower) = (0, 0, (0, 0));
                }
            }
        }
        let frame = self.frame.as_mut()?;
        frame.bytes += packet.payload.len();
        frame.is_key |= matches!(kind, 16..=23 | 32..=34);
        // It counts as soon as enough of it is there.
        let (bytes, is_key) = (frame.bytes, frame.is_key);
        if self.scene.is_still && !is_key && self.stands_out(bytes) {
            self.scene = Scene {
                is_still: false,
                changed: Some(now),
                ..self.scene
            };
            self.same = 0;
            self.lower = (0, 0);
            self.fitting = 0;
        }
        if self.scene.is_still && !before.is_still {
            self.scene.settled = Some(now);
        }
        (self.scene != before).then_some(self.scene)
    }

    /// A key frame is about to be asked for. Gives the scene when it is another one now.
    pub fn asks_for_key(&mut self, now: Instant) -> Option<Scene> {
        let before = self.scene;
        self.asked = Some(now);
        self.is_unsure = true;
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
        let smallest = self.last.iter().min();
        let largest = self.last.iter().max();
        let spread = smallest.zip(largest).map(|(small, large)| large - small);
        self.pulse.is_some() || spread.is_some_and(|spread| spread > PULSE_SPREAD)
    }

    fn stands_out(&self, bytes: usize) -> bool {
        let usual = self.pulse.unwrap_or_default().max(self.size);
        bytes > usual + usual / 2 + SAME
    }

    fn finish(&mut self, bytes: usize, now: Instant) {
        if bytes.abs_diff(self.size) <= SAME {
            self.same += 1;
        } else {
            self.same = 0;
        }
        let rests = self.same >= STILL_FRAMES;
        let is_new = self.learn_pulse(bytes, rests);
        // A pulse that was learned on another screen may be too large. A new one
        // follows as soon as this screen rests.
        if self
            .pulse
            .is_some_and(|pulse| bytes <= (pulse + pulse / 2).min(PULSE_LARGEST))
        {
            self.fitting += 1;
        } else {
            self.fitting = 0;
        }
        let is_coming = self.asked.is_some_and(|asked| now < asked + KEY_LATEST);
        if !is_coming && (rests || is_new || self.fitting >= PULSE_FRAMES) {
            if std::mem::take(&mut self.is_unsure) {
                self.scene.changed = Some(now);
            }
            self.scene.is_still = true;
        }
        self.lower = if bytes + SAME < self.size {
            (self.lower.0 + 1, self.lower.1.max(bytes))
        } else {
            (0, 0)
        };
        // A frame that is a little larger now and then changes nothing. What is
        // normal stays as it was until there is something new to compare with.
        if !self.scene.is_still || self.same > 0 {
            self.size = bytes;
        } else if self.lower.0 >= LOWER_FRAMES {
            self.size = self.lower.1;
            self.lower = (0, 0);
        }
    }

    /// Whether this frame completes the first pulse. A screen that also rests in
    /// between has none.
    fn learn_pulse(&mut self, bytes: usize, rests: bool) -> bool {
        self.restless = if rests { 0 } else { self.restless + 1 };
        self.last.push_back(bytes);
        if self.last.len() > PULSE {
            self.last.pop_front();
        }
        let smallest = self.last.iter().copied().min().unwrap_or_default();
        let largest = self.last.iter().copied().max().unwrap_or_default();
        if self.last.len() < PULSE || largest > PULSE_LARGEST || largest > smallest * 5 / 2 {
            return false;
        }
        if largest - smallest <= PULSE_SPREAD {
            self.pulse = None;
            return false;
        }
        let is_known = self.pulse.is_some();
        if is_known || self.restless >= PULSE {
            self.pulse = Some(largest);
        }
        !is_known && self.pulse.is_some()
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

    /// The Home Screen at rest with the pill.
    const PILL_HOME: [usize; 28] = [
        2871, 2876, 2864, 2865, 2848, 2906, 2591, 2812, 2804, 2823, 2675, 2701, 2600, 2508, 2614,
        2489, 2544, 2608, 2652, 2718, 2772, 2774, 2835, 2846, 2838, 2921, 2880, 2904,
    ];
    /// Calculator with the pill gives way to Clock, which is as dark.
    const PILL_OPEN: [usize; 40] = [
        1034, 1251, 1028, 65117, 43144, 26339, 12087, 3168, 2360, 2574, 2100, 2384, 1795, 1857,
        2723, 2822, 3389, 3414, 3449, 3467, 3764, 3877, 4089, 4278, 4567, 4744, 5222, 5696, 5931,
        7572, 8143, 8550, 9092, 11131, 12211, 10094, 10091, 10843, 10537, 11414,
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
            assert_eq!(count(&mut motion, &PILL_TAP), (1, false));
        }
    }

    #[test]
    fn the_pulse_is_learned_again_on_another_screen() {
        let mut motion = Motion::default();
        for _ in 0..3 {
            count(&mut motion, &PILL);
            assert_eq!(count(&mut motion, &PILL), (0, true));
            assert_eq!(count(&mut motion, &PILL_OPEN).0, 1);
            count(&mut motion, &PILL_HOME);
            count(&mut motion, &PILL_HOME);
            assert_eq!(count(&mut motion, &PILL_HOME), (0, true));
            assert_eq!(count(&mut motion, &PILL_OPEN).0, 1);
        }
    }

    #[test]
    fn without_a_pulse_small_frames_alone_are_no_still_screen() {
        // It fades slowly, and rested before.
        let fade: Vec<usize> = (0..40).map(|i| 1900 - 30 * i).collect();
        let mut motion = Motion::default();
        for _ in 0..3 {
            count(&mut motion, &STILL);
            assert_eq!(count(&mut motion, &TAP), (1, false));
            assert_eq!(count(&mut motion, &fade), (0, false));
            assert_eq!(motion.pulse, None);
            // Right after that, a small change stands out as well as ever.
            assert_eq!(count(&mut motion, &STILL), (0, true));
            assert_eq!(count(&mut motion, &[1100]), (1, false));
        }
    }

    #[test]
    fn a_pulse_that_ended_is_forgotten() {
        let mut motion = Motion::default();
        count(&mut motion, &PILL);
        assert!(motion.pulse.is_some());
        for _ in 0..6 {
            count(&mut motion, &STILL);
        }
        assert_eq!(motion.pulse, None);
        assert!(!motion.is_flickering());
        assert_eq!(count(&mut motion, &[1100]), (1, false));
    }

    #[test]
    fn a_screen_that_calms_down_after_large_frames_shows_smaller_changes_again() {
        let mut motion = Motion::default();
        assert_eq!(count(&mut motion, &[50_000; 7]), (0, true));
        // One smaller frame says nothing yet.
        assert_eq!(count(&mut motion, &[650, 50_000]), (0, true));
        for _ in 0..18 {
            assert_eq!(count(&mut motion, &STILL), (0, true));
        }
        assert_eq!(count(&mut motion, &[1100]), (1, false));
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

    /// With the pill, no frame has the same size as the one before.
    #[test]
    fn a_pulsing_screen_is_still_again_after_a_key_frame() {
        let mut screen = Screen::still();
        for _ in 0..3 {
            screen.shows(&PLAIN, &PILL);
        }
        assert!(screen.motion.pulse.is_some() && screen.motion.scene.is_still);
        let asked = screen.now;
        assert!(screen.motion.asks_for_key(asked).is_some());
        screen.shows(&PLAIN, &PILL[..8]);
        assert!(!screen.motion.scene.is_still, "it is on its way");
        screen.shows(&KEY, &[30_000]);
        screen.shows(&PLAIN, &PILL[..3]);
        assert!(!screen.motion.scene.is_still);
        screen.shows(&PLAIN, &PILL);
        assert!(screen.motion.scene.is_still);
        assert!(screen.motion.scene.changed > Some(asked));
        let tapped = screen.now;
        screen.shows(&PLAIN, &TAP);
        assert!(!screen.motion.scene.is_still);
        assert!(screen.motion.scene.changed > Some(tapped));
    }

    #[test]
    fn a_key_frame_that_never_comes_is_not_waited_for_long() {
        let mut screen = Screen::still();
        screen.motion.asks_for_key(screen.now);
        for _ in 0..5 {
            screen.shows(&PLAIN, &STILL);
            assert!(!screen.motion.scene.is_still);
        }
        for _ in 0..2 {
            screen.shows(&PLAIN, &STILL);
        }
        assert!(screen.motion.scene.is_still);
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
