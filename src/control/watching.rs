//! The video of the iPhone's screen, for people who watch.
//!
//! There is one screen stream, the one that iOS needs for input. While it is open,
//! everybody who watches gets the same frames of it. Watching neither opens nor closes
//! it, and nothing is kept.

use std::sync::{Arc, Mutex, PoisonError};

use tokio::{
    sync::{broadcast, watch},
    time::Instant,
};

use super::Fronts;

/// How many frames wait for somebody who is slow, about two seconds. Older ones are
/// dropped, so nobody holds up the stream or an input.
const WAITING: usize = 120;

/// One whole picture of the video, HEVC with start codes (Annex B).
#[derive(Debug, Clone)]
pub struct VideoFrame {
    /// It can be shown without the frames before it, and brings its own parameter sets.
    pub is_key: bool,
    pub data: Arc<[u8]>,
    /// The iPhone made it before this. How long before is not known: it is the time that
    /// the fastest packet of the stream took. `None` when nobody can tell at all. It is
    /// too early when the timestamps of the iPhone are off.
    pub made: Option<Instant>,
    /// When the first of it came. It was made before, whatever the timestamps say.
    pub came: Instant,
}

/// Where a connection puts the frames. It stays the same over all connections.
#[derive(Clone)]
pub struct Film {
    frames: broadcast::Sender<VideoFrame>,
    /// How many people ever began to watch. Each needs a key frame.
    begun: Arc<watch::Sender<u64>>,
    fronts: Arc<Mutex<Option<Fronts>>>,
}

impl Default for Film {
    fn default() -> Self {
        Self {
            frames: broadcast::Sender::new(WAITING),
            begun: Arc::default(),
            fronts: Arc::default(),
        }
    }
}

impl Film {
    pub fn watch(&self) -> Viewer {
        let frames = self.frames.subscribe();
        self.begun.send_modify(|begun| *begun += 1);
        Viewer {
            frames,
            film: self.clone(),
        }
    }

    pub fn is_watched(&self) -> bool {
        self.frames.receiver_count() > 0
    }

    pub fn begun(&self) -> u64 {
        *self.begun.borrow()
    }

    pub fn show(&self, frame: VideoFrame) {
        // Fails when nobody watches.
        let _ = self.frames.send(frame);
    }

    /// Where the iPhone tells from now on which app is in front.
    pub fn hears(&self, fronts: Option<Fronts>) {
        *self.fronts.lock().unwrap_or_else(PoisonError::into_inner) = fronts;
    }
}

/// Somebody watches, until this is dropped.
pub struct Viewer {
    /// Skip everything until the first key frame, also after frames were lost.
    pub frames: broadcast::Receiver<VideoFrame>,
    film: Film,
}

impl Viewer {
    /// What the iPhone tells on its own about the app in front. `None` while it does
    /// not. Ask again when the sender is gone.
    pub fn fronts(&self) -> Option<Fronts> {
        let fronts = self.film.fronts.lock();
        let fronts = fronts.unwrap_or_else(PoisonError::into_inner).clone();
        fronts.filter(|fronts| fronts.has_changed().is_ok())
    }
}
