//! A private consumer of the input stream. No viewer, file, extra stream or
//! wait on the packet reader. Dropping a reference frame ends the whole chain.

use super::VideoFrame;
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
}

impl Decode {
    pub(super) fn subscribe(&self) -> Current {
        self.current.subscribe()
    }

    pub(super) fn reset(&mut self) {
        if self.queue.take().is_some() {
            self.current.send_replace(None);
        }
    }

    pub(super) fn offer(&mut self, frame: &VideoFrame, began: Instant, marked: bool) -> bool {
        if self.queue.as_ref().is_some_and(mpsc::Sender::is_closed) {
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
            return true;
        }
        self.reset();
        false
    }
}

fn decode(mut frames: mpsc::Receiver<Sample>, latest: watch::Sender<TapFrame>, generation: u64) {
    let mut decoder = Decoder::new();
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
        if decoder.push_annexb(&frame.data, Some(pts)).is_err()
            || decoder.stats.errors != 0
            || decoder.stats.generated_refs != 0
        {
            return;
        }
        while let Ok(decoded) = decoder.next_frame() {
            let Some(pts) = decoded.pts else { return };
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
            if let Some(picture) = drain_stationary(&group, &frames)
                && let Some(last) = group.last()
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
) -> Option<Arc<rusty_h265::Picture>> {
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
