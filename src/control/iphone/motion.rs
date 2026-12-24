//! Notices that the screen changed from the size of the video frames alone.
//!
//! The iPhone sends HEVC over RTP without encryption. A frame that repeats the one
//! before it is small and a frame with something new in it is larger, so nothing
//! has to be decoded. This says that something changed, never what.

use std::collections::VecDeque;

use idevice::core_device::RtpPacket;

/// How many frames show what is normal at the moment.
const RECENT: usize = 30;
/// A changed frame is at least this large. Not measured on a phone yet.
const LEAST_BYTES: usize = 1000;
/// A changed frame has this many times the usual size. Not measured yet either.
const TIMES_USUAL: usize = 4;

#[derive(Default)]
pub struct Motion {
    frame: Option<Frame>,
    /// Sizes of the frames before, without key frames.
    recent: VecDeque<usize>,
}

struct Frame {
    timestamp: u32,
    bytes: usize,
    /// Complete in itself, so it is large even when nothing has changed.
    is_key: bool,
    told: bool,
}

impl Motion {
    /// Take a video packet. True once for each frame that shows a change.
    pub fn is_change(&mut self, datagram: &[u8]) -> bool {
        let Some(packet) = RtpPacket::parse(datagram) else {
            return false;
        };
        let Some(kind) = unit_kind(packet.payload) else {
            return false;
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
                told: false,
            };
            if let Some(old) = self.frame.replace(new)
                && !old.is_key
            {
                if self.recent.len() == RECENT {
                    self.recent.pop_front();
                }
                self.recent.push_back(old.bytes);
            }
        }
        let limit = self.limit();
        let Some(frame) = &mut self.frame else {
            return false;
        };
        frame.bytes += packet.payload.len();
        frame.is_key |= matches!(kind, 16..=23 | 32..=34);
        let is_change = !frame.is_key && !frame.told && frame.bytes >= limit;
        frame.told |= is_change;
        is_change
    }

    fn limit(&self) -> usize {
        let mut sizes: Vec<usize> = self.recent.iter().copied().collect();
        sizes.sort_unstable();
        let usual = sizes.get(sizes.len() / 2).copied().unwrap_or_default();
        LEAST_BYTES.max(usual * TIMES_USUAL)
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

    fn still(motion: &mut Motion, bytes: usize) {
        for t in 0..40 {
            assert!(!motion.is_change(&packet(t, &PLAIN, bytes)), "{t}");
        }
    }

    #[test]
    fn a_large_frame_after_small_ones_is_a_change_and_is_told_once() {
        let mut motion = Motion::default();
        still(&mut motion, 80);
        // It counts as soon as enough of it is there.
        assert!(!motion.is_change(&packet(100, &PLAIN, 900)));
        assert!(motion.is_change(&packet(100, &PLAIN, 900)));
        assert!(!motion.is_change(&packet(100, &PLAIN, 900)));
        assert!(motion.is_change(&packet(101, &PLAIN, 1100)));
    }

    #[test]
    fn a_key_frame_is_no_change() {
        let mut motion = Motion::default();
        still(&mut motion, 80);
        // Alone, as a piece, and behind parameter sets.
        let sets = [48 << 1, 1, 0, 2, 32 << 1, 1];
        for (t, header) in [
            (100, &[19 << 1, 1][..]),
            (101, &[49 << 1, 1, 0x80 | 19]),
            (102, &sets),
        ] {
            assert!(!motion.is_change(&packet(t, header, 1400)));
            assert!(!motion.is_change(&packet(t, &PLAIN, 1400)));
        }
        assert!(motion.is_change(&packet(103, &PLAIN, 1400)));
    }

    #[test]
    fn a_screen_that_always_moves_shows_no_change() {
        let mut motion = Motion::default();
        for t in 0..40 {
            motion.is_change(&packet(t, &PLAIN, 1300));
        }
        assert!(!motion.is_change(&packet(100, &PLAIN, 1300)));
        assert!(!motion.is_change(&packet(100, &PLAIN, 1300)));
    }

    #[test]
    fn anything_that_is_not_video_is_left_out() {
        let mut motion = Motion::default();
        assert!(!motion.is_change(&[]));
        assert!(!motion.is_change(&packet(1, &[], 0)));
        assert!(!motion.is_change(&[0; 2000]));
    }
}
