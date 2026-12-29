//! A private consumer of the input stream. No viewer, file, extra stream or
//! wait on the packet reader. Dropping a reference frame ends the whole chain.

use super::VideoFrame;
use crate::control::TapFrame;
use rusty_h265::Decoder;
use tokio::sync::{mpsc, watch};

/// A new receiver on each restart prevents a late decode from filling a gap.
pub(in crate::control::iphone) type Current = watch::Receiver<Option<watch::Receiver<TapFrame>>>;

#[derive(Default)]
pub(super) struct Decode {
    current: watch::Sender<Option<watch::Receiver<TapFrame>>>,
    queue: Option<mpsc::Sender<VideoFrame>>,
    generation: u64,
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

    pub(super) fn offer(&mut self, frame: &VideoFrame) -> bool {
        if self.queue.as_ref().is_some_and(mpsc::Sender::is_closed) {
            self.reset();
        }
        if self.queue.is_none() && frame.is_key {
            let (send, receive) = mpsc::channel(8);
            let (publish, latest) = watch::channel(TapFrame::Missing);
            self.current.send_replace(Some(latest));
            self.queue = Some(send);
            self.generation = self.generation.wrapping_add(1);
            let generation = self.generation;
            tokio::task::spawn_blocking(move || decode(receive, publish, generation));
        }
        if let Some(queue) = &self.queue
            && queue.try_send(frame.clone()).is_ok()
        {
            return true;
        }
        self.reset();
        false
    }
}

fn decode(
    mut frames: mpsc::Receiver<VideoFrame>,
    latest: watch::Sender<TapFrame>,
    generation: u64,
) {
    let mut decoder = Decoder::new();
    decoder.max_luma_samples = 4096 * 2160;
    let mut start = None;
    while let Some(frame) = frames.blocking_recv() {
        if latest.is_closed() {
            return;
        }
        // Presentation order need not be packet order. Carry the receipt
        // time through the decoder instead of dating a picture on output.
        let origin = *start.get_or_insert(frame.came);
        let pts = frame.came.duration_since(origin).as_nanos() as i64;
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
    }
}
