//! The video of the iPhone's screen, for people who watch.
//!
//! There is one screen stream, the one that iOS needs for input. While it is open,
//! everybody who watches gets the same frames of it. It stays open while somebody
//! watches, but not while the owner uses the iPhone. Nothing is kept.

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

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
    /// When the last of it came. It was made before, whatever the timestamps say.
    pub came: Instant,
}

/// Where a connection puts the frames. It stays the same over all connections.
#[derive(Clone)]
pub struct Film {
    frames: broadcast::Sender<VideoFrame>,
    /// How many people ever began to watch. Each needs a key frame.
    begun: Arc<watch::Sender<u64>>,
    fronts: Arc<Mutex<Option<Fronts>>>,
    wanted: Arc<watch::Sender<Wanted>>,
    /// Frames were left out, and what comes next needs them.
    has_gap: Arc<AtomicBool>,
    /// How large the last picture of the screen was, in pixels.
    size: Arc<Mutex<Option<(u32, u32)>>>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Wanted {
    /// The owner uses the iPhone.
    pub is_paused: bool,
    /// When somebody last stopped watching.
    pub left: Option<Instant>,
}

impl Default for Film {
    fn default() -> Self {
        Self {
            frames: broadcast::Sender::new(WAITING),
            begun: Arc::default(),
            fronts: Arc::default(),
            wanted: Arc::default(),
            has_gap: Arc::default(),
            size: Arc::default(),
        }
    }
}

impl Film {
    pub fn watch(&self) -> Viewer {
        let frames = self.frames.subscribe();
        self.wants_key();
        self.wanted.send_modify(|_| ());
        Viewer {
            frames,
            film: self.clone(),
        }
    }

    /// Whoever watches needs another key frame.
    pub fn wants_key(&self) {
        self.begun.send_modify(|begun| *begun += 1);
    }

    /// Whether the stream should be open for somebody who watches.
    pub fn is_wanted(&self) -> bool {
        self.is_watched() && !self.is_paused()
    }

    pub fn is_paused(&self) -> bool {
        self.wanted.borrow().is_paused
    }

    /// Nobody gets anything while the owner uses the iPhone.
    pub fn pause(&self, is_paused: bool) {
        self.wanted
            .send_modify(|wanted| wanted.is_paused = is_paused);
        if !is_paused && self.has_gap.load(Ordering::SeqCst) {
            self.wants_key();
        }
    }

    /// Tells whenever [`Film::is_wanted`] may have changed.
    pub fn wanted(&self) -> watch::Receiver<Wanted> {
        self.wanted.subscribe()
    }

    /// What the iPhone tells on its own about the app in front. `None` while it does
    /// not. Ask again when the sender is gone.
    pub fn fronts(&self) -> Option<Fronts> {
        let fronts = self.fronts.lock().unwrap_or_else(PoisonError::into_inner);
        let fronts = fronts.clone();
        fronts.filter(|fronts| fronts.has_changed().is_ok())
    }

    pub fn is_watched(&self) -> bool {
        self.frames.receiver_count() > 0
    }

    pub fn begun(&self) -> u64 {
        *self.begun.borrow()
    }

    /// Leaves out what comes while the owner uses the iPhone, and then everything until
    /// the next key frame.
    pub fn show(&self, frame: VideoFrame) {
        if self.is_paused() {
            self.has_gap.store(true, Ordering::SeqCst);
            return;
        }
        if self.has_gap.load(Ordering::SeqCst) {
            if !frame.is_key {
                return;
            }
            self.has_gap.store(false, Ordering::SeqCst);
        }
        // Fails when nobody watches.
        let _ = self.frames.send(frame);
    }

    /// The size of the screen in pixels, as the last picture had it. A frame of the video can
    /// have more than the screen at its right and lower edges. `None` before any picture.
    pub fn size(&self) -> Option<(u32, u32)> {
        *self.size.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the size from this PNG of the screen.
    pub fn has_size_of(&self, png: &[u8]) {
        // After the signature and the length of the first part, which is always this one.
        if png.get(12..16) != Some(b"IHDR") {
            return;
        }
        let number = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
        if let (Some(width), Some(height)) = (number(16), number(20)) {
            *self.size.lock().unwrap_or_else(PoisonError::into_inner) = Some((width, height));
        }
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
    /// See [`Film::fronts`].
    pub fn fronts(&self) -> Option<Fronts> {
        self.film.fronts()
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        // Otherwise this one still counts when that is heard.
        self.frames = broadcast::Sender::new(1).subscribe();
        let left = Some(Instant::now());
        self.film.wanted.send_modify(|wanted| wanted.left = left);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_gets_what_came_while_the_owner_used_the_iphone() {
        let film = Film::default();
        let mut viewer = film.watch();
        let show = |is_key, number| {
            film.show(VideoFrame {
                is_key,
                data: [number].into(),
                made: None,
                came: Instant::now(),
            });
        };
        show(true, 1);
        film.pause(true);
        show(true, 2);
        let begun = film.begun();
        film.pause(false);
        assert!(film.begun() > begun, "it needs a new key frame");
        show(false, 3);
        show(true, 4);
        show(false, 5);
        let got = std::iter::from_fn(|| viewer.frames.try_recv().ok());
        assert_eq!(
            got.map(|frame| frame.data[0]).collect::<Vec<_>>(),
            [1, 4, 5]
        );
    }

    #[test]
    fn the_size_of_the_screen_comes_from_a_picture_of_it() {
        let film = Film::default();
        let picture = |name: &[u8]| {
            let size = [1284_u32.to_be_bytes(), 2778_u32.to_be_bytes()].concat();
            [b"\x89PNG\r\n\x1a\n\0\0\0\x0d", name, &size].concat()
        };
        for other in [&[][..], &picture(b"IDAT"), &picture(b"IHDR")[..20]] {
            film.has_size_of(other);
            assert_eq!(film.size(), None);
        }
        film.has_size_of(&picture(b"IHDR"));
        assert_eq!(film.size(), Some((1284, 2778)));
    }
}
