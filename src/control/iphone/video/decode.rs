//! A private consumer of the input stream. No viewer, file, extra stream or
//! wait on the packet reader. Dropping a reference frame ends the whole chain.

use super::{VideoFrame, VideoSkip};
use crate::control::TapFrame;
use rusty_h265::Decoder;
use std::sync::Arc;
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};

struct Sample {
    data: Arc<[u8]>,
    began: Instant,
    key: bool,
    marked: bool,
}

/// A new receiver on each restart prevents a late decode from filling a gap.
pub(in crate::control::iphone) type Current = watch::Receiver<Option<watch::Receiver<TapFrame>>>;

#[derive(Default)]
pub(super) struct Decode {
    current: watch::Sender<Option<watch::Receiver<TapFrame>>>,
    queue: Option<mpsc::Sender<Sample>>,
    suspended: Option<watch::Receiver<TapFrame>>,
}

impl Decode {
    pub(super) fn subscribe(&self) -> Current {
        self.current.subscribe()
    }

    // Keep the decoder's references during reordering, but never let
    // a tap observe the previous picture through an outstanding hole.
    pub(super) fn suspend(&mut self) {
        if self.suspended.is_none() && self.queue.is_some() {
            self.suspended = self.current.send_replace(None);
        }
    }

    pub(super) fn resume(&mut self) {
        if let Some(latest) = self.suspended.take() {
            self.current.send_replace(Some(latest));
        }
    }

    pub(super) fn reset(&mut self) {
        self.suspended = None;
        if self.queue.take().is_some() {
            self.current.send_replace(None);
        }
    }

    pub(super) fn failed(&self) -> bool {
        self.queue.as_ref().is_some_and(mpsc::Sender::is_closed)
    }

    pub(super) fn offer(
        &mut self,
        frame: &VideoFrame,
        began: Instant,
        marked: bool,
    ) -> Result<(), VideoSkip> {
        let failed = self.failed();
        if failed {
            self.reset();
        }
        if self.queue.is_none() && frame.is_key {
            let (send, receive) = mpsc::channel(8);
            let (publish, latest) = watch::channel(TapFrame::Missing);
            self.current.send_replace(Some(latest));
            self.queue = Some(send);
            // A replacement stream can restart its own counters at one.
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let generation = NEXT.fetch_add(1, Ordering::Relaxed);
            tokio::task::spawn_blocking(move || decode(receive, publish, generation));
        }
        if let Some(queue) = &self.queue
            && queue
                .try_send(Sample {
                    data: frame.data.clone(),
                    key: frame.is_key,
                    marked,
                    began,
                })
                .is_ok()
        {
            return Ok(());
        }
        let reason = if failed || self.queue.as_ref().is_some_and(mpsc::Sender::is_closed) {
            VideoSkip::DecodeError
        } else if self.queue.is_some() {
            VideoSkip::QueueReset
        } else {
            VideoSkip::NoKeyframe
        };
        self.reset();
        Err(reason)
    }
}

#[test]
fn device27_decoder_loss_and_backpressure_have_distinct_reasons() {
    let now = Instant::now();
    let frame = VideoFrame {
        is_key: false,
        data: Arc::from([0u8]),
        made: None,
        came: now,
    };
    let (send, receive) = mpsc::channel(1);
    let mut decoder = Decode::default();
    assert_eq!(
        decoder.offer(&frame, now, false),
        Err(VideoSkip::NoKeyframe)
    );
    decoder.queue = Some(send.clone());
    assert!(decoder.offer(&frame, now, false).is_ok());
    assert_eq!(
        decoder.offer(&frame, now, false),
        Err(VideoSkip::QueueReset)
    );
    assert!(decoder.queue.is_none());
    drop(receive);
    decoder.queue = Some(send);
    assert_eq!(
        decoder.offer(&frame, now, false),
        Err(VideoSkip::DecodeError)
    );
}

// One completed slice per finished picture rules out a picture still in
// flight. Counting every output since decoder creation also rules out any
// picture waiting in the reorder buffer. Multi-slice or ambiguous streams
// conservatively use the separate replay decoder.
#[derive(Default)]
struct Output {
    count: u64,
    last: Option<i64>,
    reordered: bool,
}

impl Output {
    fn record(&mut self, pts: i64) {
        self.count += 1;
        self.reordered |= self.last.is_some_and(|previous| previous >= pts);
        self.last = Some(pts);
    }

    fn complete(&self, live: &Decoder, pts: i64) -> bool {
        !self.reordered
            && self.last == Some(pts)
            && live.stats.skipped_rasl == 0
            && live.stats.pictures == self.count
            && live.stats.slices == self.count
    }
}

fn decode(mut frames: mpsc::Receiver<Sample>, latest: watch::Sender<TapFrame>, generation: u64) {
    let mut decoder = Decoder::new();
    let mut output = Output::default();
    let mut max_pts = None;
    decoder.max_luma_samples = 4096 * 2160;
    let mut start = None;
    let mut group = Vec::new();
    let mut bytes = 0;
    let mut next = frames.blocking_recv();
    while let Some(frame) = next {
        if latest.is_closed() {
            return;
        }
        // Presentation order need not be packet order. Carry the receipt
        // of the earliest packet through the decoder. Fail closed if
        // reordering would clamp an older sample to a later origin.
        let origin = *start.get_or_insert(frame.began);
        let Some(age) = frame.began.checked_duration_since(origin) else {
            return;
        };
        let pts = age.as_nanos() as i64;
        let unique = max_pts.is_none_or(|last| pts > last);
        max_pts = Some(max_pts.map_or(pts, |last: i64| last.max(pts)));
        let prior = output.count;
        if decoder.push_annexb(&frame.data, Some(pts)).is_err()
            || decoder.stats.errors != 0
            || decoder.stats.generated_refs != 0
        {
            return;
        }
        while let Ok(decoded) = decoder.next_frame() {
            let Some(pts) = decoded.pts else { return };
            output.record(pts);
            latest.send_replace(TapFrame::Current {
                came: origin + std::time::Duration::from_nanos(pts as u64),
                generation,
                picture: decoded.picture,
            });
        }

        // flush() would discard the live decoder's references. Keep only
        // a bounded group of compressed access units for a separate drain
        // when a marker is followed by silence. Never hold up the reader.
        if frame.key {
            group.clear();
            bytes = 0;
        }
        if !frame.marked || bytes + frame.data.len() > super::MOST_BYTES || group.len() >= 240 {
            group.clear();
        } else if frame.key || !group.is_empty() {
            bytes += frame.data.len();
            group.push(frame);
        }
        if !group.is_empty() {
            let idle = tokio::time::timeout(super::OVERTAKEN, frames.recv());
            if let Ok(received) = tokio::runtime::Handle::current().block_on(idle) {
                next = received;
                continue;
            }
            if let Some(picture) = drain_stationary(
                &group,
                &frames,
                unique && output.count > prior && output.complete(&decoder, pts),
            ) && let Some(last) = group.last()
                && frames.is_empty()
                && !frames.is_closed()
            {
                latest.send_replace(TapFrame::Current {
                    came: last.began,
                    generation,
                    picture,
                });
            }
        }
        next = frames.blocking_recv();
    }
}

// Interrupted, incomplete and reordered tails cannot attest to the last
// packet. The main decoder stays intact for the next inter-coded picture.
fn drain_stationary(
    group: &[Sample],
    frames: &mpsc::Receiver<Sample>,
    complete: bool,
) -> Option<Arc<rusty_h265::Picture>> {
    if complete {
        return None;
    }
    let mut tail = Decoder::new();
    tail.max_luma_samples = 4096 * 2160;
    for (i, sample) in group.iter().enumerate() {
        if !frames.is_empty() || frames.is_closed() {
            return None;
        }
        tail.push_annexb(&sample.data, Some(i as i64)).ok()?;
        if tail.stats.errors != 0 || tail.stats.generated_refs != 0 {
            return None;
        }
        while tail.next_frame().is_ok() {}
    }
    tail.flush();
    let last = std::iter::from_fn(|| tail.next_frame().ok()).last()?;
    (last.pts == Some(group.len() as i64 - 1)).then_some(last.picture)
}

#[test]
#[ignore]
fn perf_t2_suite_decode_still_gop() {
    // A gray 32x32 IDR followed by low-delay P pictures with consecutive POC.
    let key = &[
        0, 0, 0, 1, 64, 1, 12, 1, 255, 255, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30, 186,
        2, 64, 0, 0, 0, 1, 66, 1, 1, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30, 160, 66, 8,
        89, 110, 174, 76, 175, 1, 104, 8, 0, 0, 3, 0, 8, 0, 0, 3, 0, 240, 64, 0, 0, 0, 1, 68, 1,
        193, 115, 208, 137, 0, 0, 0, 1, 40, 1, 175, 8, 96, 241, 36, 205, 242, 248,
    ];
    let (_send, queue) = mpsc::channel(8);
    for (length, closed) in [(1, true), (30, true), (240, true), (30, false)] {
        let mut group = Vec::new();
        let mut live = Decoder::new();
        let mut emitted = 0;
        let mut output = Output::default();
        for i in 0..length {
            let mut data = match i {
                0 => key.to_vec(),
                1 => vec![0, 0, 0, 1, 2, 1, 208, 9, 126, 16, 198, 16, 192, 251, 140],
                _ => vec![
                    0,
                    0,
                    0,
                    1,
                    2,
                    1,
                    208 + (i >> 5) as u8,
                    ((i << 3) | 1) as u8,
                    255,
                    132,
                    49,
                    132,
                    16,
                    251,
                    140,
                ],
            };
            if closed && i + 1 == length {
                data.extend([0, 0, 0, 1, 72, 1, 128]);
            }
            live.push_annexb(&data, Some(i)).unwrap();
            while let Ok(out) = live.next_frame() {
                assert_eq!(out.pts, Some(emitted));
                output.record(emitted);
                emitted += 1;
            }
            group.push(Sample {
                data: data.into(),
                began: Instant::now(),
                key: i == 0,
                marked: true,
            });
        }
        assert_eq!(emitted, length - i64::from(!closed));
        assert_eq!(live.stats.pictures, emitted as u64);
        assert_eq!(live.stats.generated_refs, 0);
        assert_eq!(output.complete(&live, length - 1), closed);
        crate::control::picture::bench_t2(&format!("gop{length}-{closed}"), || {
            assert_eq!(
                drain_stationary(
                    std::hint::black_box(&group),
                    &queue,
                    std::hint::black_box(&output).complete(&live, length - 1)
                )
                .is_none(),
                closed
            );
        });
    }
}

#[test]
fn only_ordered_and_fully_emitted_pictures_can_skip_replay() {
    let mut live = Decoder::new();
    let mut output = Output::default();
    live.stats.slices = 1;
    assert!(!output.complete(&live, 42));
    live.stats.pictures = 1;
    assert!(!output.complete(&live, 42));
    output.record(42);
    assert!(output.complete(&live, 42));
    assert!(!output.complete(&live, 43));
    live.stats.slices = 2;
    assert!(!output.complete(&live, 42));
    live.stats.pictures = 2;
    output.record(41);
    assert!(!output.complete(&live, 41));
}

#[test]
fn b_pictures_replay_only_when_the_last_packet_is_last_in_display_order() {
    // 32x32 I P B P B P in decode order, with distinct luma for each POC.
    let units: [&[u8]; 6] = [
        &[
            0, 0, 0, 1, 64, 1, 12, 1, 255, 255, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30,
            145, 48, 36, 0, 0, 0, 1, 66, 1, 1, 1, 96, 0, 0, 3, 0, 144, 0, 0, 3, 0, 0, 3, 0, 30,
            160, 66, 8, 89, 100, 78, 228, 202, 240, 22, 128, 128, 0, 0, 3, 0, 128, 0, 0, 15, 4, 0,
            0, 0, 1, 68, 1, 193, 115, 208, 137, 0, 0, 0, 1, 40, 1, 175, 8, 96, 242, 227, 149, 127,
            253, 77, 161, 248, 95, 30, 135, 128,
        ],
        &[
            0, 0, 0, 1, 2, 1, 208, 17, 87, 132, 49, 132, 16, 246, 233, 192, 222, 127, 241, 19, 124,
            197, 232, 120,
        ],
        &[0, 0, 0, 1, 0, 1, 224, 36, 191, 134, 20, 192, 200, 32],
        &[
            0, 0, 0, 1, 2, 1, 208, 33, 213, 120, 67, 24, 67, 246, 233, 192, 177, 169, 197, 164,
            159, 101, 251, 10, 224,
        ],
        &[0, 0, 0, 1, 0, 1, 224, 102, 181, 248, 97, 68, 200, 32],
        &[
            0, 0, 0, 1, 2, 1, 208, 40, 157, 87, 132, 49, 132, 16, 240, 78, 11, 26, 156, 4, 73, 224,
            222, 182, 224,
        ],
    ];
    let (_send, queue) = mpsc::channel(8);
    let mut group = Vec::new();
    let mut live = Decoder::new();
    let mut output = Output::default();
    let mut emitted = Vec::new();
    for (i, unit) in units.into_iter().enumerate() {
        let pts = i as i64;
        group.push(Sample {
            data: unit.into(),
            began: Instant::now(),
            key: i == 0,
            marked: true,
        });
        live.push_annexb(unit, Some(pts)).unwrap();
        while let Ok(frame) = live.next_frame() {
            let stamp = frame.pts.unwrap();
            emitted.push(stamp);
            output.record(stamp);
        }
        assert_eq!((live.stats.errors, live.stats.generated_refs), (0, 0));
        let skip = output.complete(&live, pts);
        assert!(!skip);
        let replay = drain_stationary(&group, &queue, skip);
        // A trailing B belongs before the previous P, so it cannot attest
        // to the newest packet. The next P must still decode on the live chain.
        match [Some(0), Some(2), None, Some(4), None, Some(5)][i] {
            None => assert!(replay.is_none()),
            Some(poc) => {
                let picture = replay.unwrap();
                assert_eq!(picture.poc, poc);
                assert_eq!(picture.planes[0].row(0)[0], (40 + 30 * poc) as u16);
            }
        }
    }
    assert_eq!(emitted, [0, 2, 1, 4]);
    assert!(output.reordered);
}
