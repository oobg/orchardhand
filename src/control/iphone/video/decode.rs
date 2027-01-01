//! A private consumer of the input stream. No viewer, file, extra stream or
//! wait on the packet reader. Dropping a reference frame ends the whole chain.

use super::{VideoFrame, VideoSkip};
use crate::control::TapFrame;
use rusty_h265::Decoder;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{oneshot, watch},
    time::Instant,
};

#[derive(Clone)]
struct Sample {
    data: Arc<[u8]>,
    began: Instant,
    key: bool,
    marked: bool,
    #[cfg(test)]
    cost: std::time::Duration,
}

impl Sample {
    fn data(&self) -> &[u8] {
        // Occupy the CPU for the cost, as decoding does. A thread sleep can
        // take far longer: in a launchd job on macOS, 11.6 ms became 100 ms.
        #[cfg(test)]
        {
            let began = std::time::Instant::now();
            while began.elapsed() < self.cost {
                std::hint::spin_loop();
            }
        }
        &self.data
    }
}

// Allow the entire five-second launch burst even if decoding stalls.
pub(super) const MAX_FRAMES: usize = 320;
const MAX_BYTES: usize = 16 << 20;

// One consumer per chain. The watch version wakes it and cancels a still
// replay. Neither side holds the queue lock while decoding or waiting.
#[derive(Default)]
struct Pending {
    frames: VecDeque<Sample>,
    bytes: usize,
    restart: bool,
}

impl Pending {
    fn offer(&mut self, frame: Sample, idr: bool) -> bool {
        // Timestamp-only streams need the following picture to release
        // the previous one. Only a marked IDR can stand alone on a still.
        if idr && frame.marked && !self.frames.is_empty() {
            self.frames.clear();
            self.bytes = 0;
            self.restart = true;
        }
        if self.frames.len() == MAX_FRAMES || frame.data.len() > MAX_BYTES - self.bytes {
            return false;
        }
        self.bytes += frame.data.len();
        self.frames.push_back(frame);
        true
    }

    fn pop(&mut self) -> Option<(Sample, bool, bool)> {
        let frame = self.frames.pop_front()?;
        self.bytes -= frame.data.len();
        Some((
            frame,
            std::mem::take(&mut self.restart),
            self.frames.is_empty(),
        ))
    }
}

type Frames = watch::Receiver<Mutex<Pending>>;

/// A new receiver on each restart prevents a late decode from filling a gap.
pub(in crate::control::iphone) type Current = watch::Receiver<Option<watch::Receiver<TapFrame>>>;

#[derive(Default)]
pub(super) struct Decode {
    current: watch::Sender<Option<watch::Receiver<TapFrame>>>,
    queue: Option<watch::Sender<Mutex<Pending>>>,
    suspended: Option<watch::Receiver<TapFrame>>,
    #[cfg(test)]
    pub(super) cost: std::time::Duration,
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
        self.queue.as_ref().is_some_and(watch::Sender::is_closed)
    }

    pub(super) fn offer(
        &mut self,
        frame: &VideoFrame,
        began: Instant,
        marked: bool,
        idr: bool,
    ) -> Result<(), VideoSkip> {
        let failed = self.failed();
        if failed {
            self.reset();
        }
        if self.queue.is_none() && idr {
            let (send, receive) = watch::channel(Mutex::new(Pending::default()));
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
            && queue.send_if_modified(|pending| {
                pending.get_mut().unwrap().offer(
                    Sample {
                        data: frame.data.clone(),
                        key: frame.is_key,
                        marked,
                        began,
                        #[cfg(test)]
                        cost: self.cost,
                    },
                    idr,
                )
            })
        {
            return Ok(());
        }
        let reason = if failed || self.failed() {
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
    let (send, receive) = watch::channel(Mutex::new(Pending::default()));
    let mut decoder = Decode::default();
    assert_eq!(
        decoder.offer(&frame, now, false, false),
        Err(VideoSkip::NoKeyframe)
    );
    decoder.queue = Some(send.clone());
    for _ in 0..MAX_FRAMES {
        assert!(decoder.offer(&frame, now, false, false).is_ok());
    }
    assert_eq!(
        decoder.offer(&frame, now, false, false),
        Err(VideoSkip::QueueReset)
    );
    assert!(decoder.queue.is_none());
    drop(receive);
    decoder.queue = Some(send);
    assert_eq!(
        decoder.offer(&frame, now, false, false),
        Err(VideoSkip::DecodeError)
    );
}

#[test]
fn device553_limit_bytes_and_drop_only_before_a_complete_idr() {
    let mut queue = Pending::default();
    let data: Arc<[u8]> = vec![0; MAX_BYTES / 4].into();
    let sample = |key| Sample {
        data: data.clone(),
        key,
        marked: true,
        cost: Default::default(),
        began: Instant::now(),
    };
    for _ in 0..4 {
        assert!(queue.offer(sample(false), false));
    }
    // A random access picture that is not an IDR cannot reclaim space.
    assert!(!queue.offer(sample(true), false));
    assert_eq!(queue.bytes, MAX_BYTES);
    assert!(queue.pop().is_some());
    assert!(queue.offer(sample(false), false));
    assert!(queue.offer(sample(true), true));
    assert!(queue.offer(sample(false), false));
    assert_eq!(queue.bytes, MAX_BYTES / 2);
    assert!(matches!(
        queue.pop(),
        Some((Sample { key: true, .. }, true, false))
    ));
    assert!(matches!(
        queue.pop(),
        Some((Sample { key: false, .. }, false, true))
    ));
    assert_eq!(queue.bytes, 0);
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

    // rusty_h265 =1.0.0 has no public finish_picture. push_slice finishes
    // the previous picture on the first-slice bit, before reading the PPS
    // id. End the local delimiter there, so it cannot start another picture
    // or consume a timestamp. EOS and flush would change reference state.
    // Only do this for one new slice with no backlog or known reordering.
    fn finish_marked(&self, live: &mut Decoder) -> bool {
        let stats = &live.stats;
        if self.reordered
            || stats.skipped_rasl != 0
            || stats.pictures != self.count
            || stats.slices != self.count + 1
        {
            return false;
        }
        let boundary = live.push_nal(&[2, 1, 0x80], None);
        matches!(boundary, Err(rusty_h265::Error::InvalidData(ref reason))
            if reason == "bit reader ran out of data")
            && live.stats.pictures == self.count + 1
            && live.stats.slices == live.stats.pictures
            && live.stats.errors == 0
            && live.stats.generated_refs == 0
    }

    fn complete(&self, live: &Decoder, pts: i64) -> bool {
        !self.reordered
            && self.last == Some(pts)
            && live.stats.skipped_rasl == 0
            && live.stats.pictures == self.count
            && live.stats.slices == self.count
    }
}

fn decode(mut frames: Frames, latest: watch::Sender<TapFrame>, generation: u64) {
    let mut decoder = Decoder::new();
    let mut output = Output::default();
    let mut max_pts = None;
    decoder.max_luma_samples = 4096 * 2160;
    let mut start = None;
    let replay = Group::start();
    let handle = tokio::runtime::Handle::current();
    loop {
        if latest.is_closed() || frames.has_changed().is_err() {
            return;
        }
        let next = frames.borrow_and_update().lock().unwrap().pop();
        let Some((frame, restart, last_queued)) = next else {
            if handle.block_on(frames.changed()).is_err() {
                return;
            }
            continue;
        };
        if restart {
            // A whole IDR with parameter sets is independent of every
            // pending picture. Never flush the old reference buffer.
            decoder = Decoder::new();
            decoder.max_luma_samples = 4096 * 2160;
            output = Output::default();
            // The stream clock and generation continue across a clean IDR.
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
        if decoder.push_annexb(frame.data(), Some(pts)).is_err()
            || decoder.stats.errors != 0
            || decoder.stats.generated_refs != 0
        {
            return;
        }
        let finished = unique
            && frame.marked
            && (decoder.stats.slices == decoder.stats.pictures
                || output.finish_marked(&mut decoder));
        // Keep native shared planes. Count every PTS, but coalesce
        // outputs released together before notifying the tap observer.
        let mut newest = None;
        while let Ok(decoded) = decoder.next_frame() {
            let Some(pts) = decoded.pts else { return };
            output.record(pts);
            newest = Some(TapFrame::Current {
                came: origin + std::time::Duration::from_nanos(pts as u64),
                generation,
                picture: decoded.picture,
            });
        }

        if let Some(picture) = newest {
            latest.send_replace(picture);
        }

        // Only the live decoder publishes. A new arrival cancels both
        // the quiet interval and any outstanding request for the tail.
        let began = frame.began;
        let complete = finished && output.count > prior && output.complete(&decoder, pts);
        let Some(replay) = &replay else { continue };
        let mut retained = false;
        replay.send_if_modified(|group| {
            let group = group.get_mut().unwrap();
            retained = group.append(frame);
            !complete || group.restart
        });
        if !retained || !last_queued || complete {
            continue;
        }
        let Ok(tail) = wait_for_tail(&handle, frames.clone(), replay.clone()) else {
            return;
        };
        if let Some(picture) = tail
            && matches!(frames.has_changed(), Ok(false))
        {
            latest.send_replace(TapFrame::Current {
                came: began,
                generation,
                picture,
            });
        }
    }
}

// The blocking decoder can outlive the time driver. Let the runtime own
// and cancel the timer task, even if the input sender is still alive.
fn wait_for_tail(
    handle: &tokio::runtime::Handle,
    mut frames: Frames,
    replay: watch::Sender<Mutex<Group>>,
) -> Result<Option<Arc<rusty_h265::Picture>>, tokio::task::JoinError> {
    let until = Instant::now() + super::OVERTAKEN;
    handle.block_on(handle.spawn(async move {
        tokio::select! {
            biased;
            _ = frames.changed() => None,
            picture = async {
                tokio::time::sleep_until(until).await;
                let (reply, result) = oneshot::channel();
                replay.send_modify(|group| group.get_mut().unwrap().finish = Some(reply));
                result.await.ok()
            } => picture,
        }
    }))
}

#[test]
fn device565_shutdown_cancels_the_tail_without_panicking() {
    // A detached spawn_blocking panic does not fail a test. Join the
    // worker and release it only after the time driver has shut down.
    let observer = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for turn in 0..250 {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let (input, frames) = watch::channel(Mutex::new(Pending::default()));
        let (replay, group) = watch::channel(Mutex::new(Group::default()));
        let (started, ready) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let worker = runtime.spawn_blocking(move || {
            started.send(()).unwrap();
            wait.recv().unwrap();
            wait_for_tail(&tokio::runtime::Handle::current(), frames, replay)
        });
        ready.recv().unwrap();
        let _keep_open = (turn % 2 == 0).then_some(input);
        runtime.shutdown_background();
        release.send(()).unwrap();
        let result = observer.block_on(worker).expect("decoder panicked");
        assert!(
            matches!(result, Err(error) if error.is_cancelled()),
            "turn {turn}"
        );
        assert!(group.borrow().lock().unwrap().finish.is_none());
    }
}

// Both decoders share one bounded compressed group. Release its lock
// before decoding, flushing or dropping the old reference pictures.
#[derive(Default)]
struct Group {
    frames: Vec<Sample>,
    bytes: usize,
    restart: bool,
    finish: Option<oneshot::Sender<Arc<rusty_h265::Picture>>>,
}

enum Work {
    Restart,
    Push(Sample),
    Finish(oneshot::Sender<Arc<rusty_h265::Picture>>),
}

impl Group {
    fn clear(&mut self) {
        self.frames.clear();
        self.bytes = 0;
        self.restart = true;
        self.finish = None;
    }

    fn append(&mut self, frame: Sample) -> bool {
        self.finish = None;
        if frame.key {
            self.clear();
        }
        let cost = frame.data.len() + size_of::<Sample>();
        if !frame.marked || cost > super::MOST_BYTES - self.bytes {
            self.clear();
            return false;
        }
        if !frame.key && self.frames.is_empty() {
            return false;
        }
        self.bytes += cost;
        self.frames.push(frame);
        true
    }

    // At 60 Hz two serial 11.6 ms decodes cannot keep up. Waiting for
    // spare time on the live thread leaves most of the GOP to replay
    // after the final marker. Never flush the live reference pictures.
    fn start() -> Option<watch::Sender<Mutex<Self>>> {
        let (send, receive) = watch::channel(Mutex::new(Self::default()));
        let handle = tokio::runtime::Handle::current();
        std::thread::Builder::new()
            .spawn(move || {
                handle.block_on(Replay::run(receive));
            })
            .ok()?;
        Some(send)
    }

    fn work(&mut self, next: usize) -> Option<Work> {
        if std::mem::take(&mut self.restart) {
            return Some(Work::Restart);
        }
        if let Some(frame) = self.frames.get(next) {
            return Some(Work::Push(frame.clone()));
        }
        self.finish.take().map(Work::Finish)
    }
}

struct Replay {
    decoder: Decoder,
    next: usize,
}

impl Replay {
    fn new() -> Self {
        let mut decoder = Decoder::new();
        decoder.max_luma_samples = 4096 * 2160;
        Self { decoder, next: 0 }
    }

    async fn run(mut receive: watch::Receiver<Mutex<Group>>) {
        let mut replay = Self::new();
        while receive.changed().await.is_ok() {
            while receive.has_changed().is_ok() {
                let work = receive
                    .borrow_and_update()
                    .lock()
                    .unwrap()
                    .work(replay.next);
                match work {
                    Some(Work::Restart) => replay = Self::new(),
                    Some(Work::Push(sample)) => {
                        if replay.push(sample.data()).is_err() {
                            let shared = receive.borrow();
                            let mut group = shared.lock().unwrap();
                            // A new key may already have replaced this group.
                            if !group.restart {
                                group.clear();
                            }
                        }
                    }
                    Some(Work::Finish(reply)) => {
                        if !reply.is_closed()
                            && let Some(picture) =
                                std::mem::replace(&mut replay, Self::new()).finish()
                        {
                            let _ = reply.send(picture);
                        }
                        // Resume from the key only when another picture arrives.
                        break;
                    }
                    None => break,
                }
            }
        }
    }

    fn push(&mut self, data: &[u8]) -> Result<(), ()> {
        let tail = &mut self.decoder;
        if tail.push_annexb(data, Some(self.next as i64)).is_err()
            || tail.stats.errors != 0
            || tail.stats.generated_refs != 0
        {
            return Err(());
        }
        while tail.next_frame().is_ok() {}
        self.next += 1;
        Ok(())
    }

    // A trailing B picture can precede an earlier packet in display order.
    fn finish(mut self) -> Option<Arc<rusty_h265::Picture>> {
        self.decoder.flush();
        let last = std::iter::from_fn(|| self.decoder.next_frame().ok()).last()?;
        (last.pts == Some(self.next as i64 - 1)).then_some(last.picture)
    }
}

#[cfg(test)]
fn drain_stationary(
    group: &[Sample],
    frames: &Frames,
    complete: bool,
) -> Option<Arc<rusty_h265::Picture>> {
    if complete {
        return None;
    }
    let mut replay = Replay::new();
    for frame in group {
        if !matches!(frames.has_changed(), Ok(false)) {
            return None;
        }
        replay.push(frame.data()).ok()?;
    }
    replay.finish()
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
    let (_send, queue) = watch::channel(Mutex::new(Pending::default()));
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
                cost: Default::default(),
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
    let (_send, queue) = watch::channel(Mutex::new(Pending::default()));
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
            cost: Default::default(),
        });
        live.push_annexb(unit, Some(pts)).unwrap();
        // Exercise the same marker boundary even before reordering is known.
        output.finish_marked(&mut live);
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
