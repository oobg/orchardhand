//! The video of the iPhone's screen, for people who watch.
//!
//! There is one screen stream, the one that iOS needs for input. While it is open,
//! everybody who watches gets the same frames of it. It stays open while somebody
//! watches, but not while the owner uses the iPhone. Nothing is kept.

use std::sync::{
    Arc, Mutex, PoisonError, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use tokio::{
    sync::{broadcast, watch},
    time::Instant,
};

use super::{Fronts, iphone::Listener};

pub(crate) type Start = dyn Fn() -> Option<Listener> + Send + Sync;
pub(crate) type Lease = Arc<Mutex<Option<Listener>>>;

#[derive(Default)]
struct Events {
    start: Option<Weak<Start>>,
    active: Weak<Mutex<Option<Listener>>>,
}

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
    events: Arc<Mutex<Events>>,
    frames: broadcast::Sender<VideoFrame>,
    /// Key requests are sampled on every RTP packet. No receiver waits
    /// for this generation, so reading it need not take a watch lock.
    begun: Arc<AtomicU64>,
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
    /// Views that need foreground reports even between frame subscriptions.
    reports: usize,
}

/// Keep the stream's foreground listener alive without queuing any frames.
pub struct Reports(Arc<watch::Sender<Wanted>>);

impl Drop for Reports {
    fn drop(&mut self) {
        self.0.send_modify(|wanted| {
            wanted.reports -= 1;
            wanted.left = Some(Instant::now());
        });
    }
}

impl Default for Film {
    fn default() -> Self {
        Self {
            events: Arc::default(),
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
    #[cfg(test)]
    pub(crate) fn idle_offered(&self) -> bool {
        self.events
            .lock()
            .unwrap()
            .start
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some()
    }

    pub(crate) fn offer(&self, start: &Arc<Start>) {
        self.events.lock().unwrap().start = Some(Arc::downgrade(start));
    }

    pub(super) fn withdraw_idle_offer(&self) -> bool {
        let mut events = self.events.lock().unwrap();
        if events.active.upgrade().is_some() {
            return false;
        }
        events.start = None;
        true
    }

    // No viewer, frame subscription or request to open video. The last waiter
    // drops the listener and closes its stop channel, including on cancellation.
    pub(super) fn app_events(&self) -> Option<(Lease, Fronts)> {
        let mut events = self.events.lock().unwrap();
        if self.is_paused() {
            return None;
        }
        let start = events.start.as_ref()?.upgrade()?;
        // A caller can still be waiting when its service has ended. Check the
        // sender too, not just the reference count of that caller's lease.
        if let Some(lease) = events.active.upgrade() {
            let heard = lease.lock().unwrap().as_ref().and_then(Listener::heard);
            if let Some(heard) = heard {
                return Some((lease, heard));
            }
        }
        let listener = start()?;
        let heard = listener.channel();
        let lease = Arc::new(Mutex::new(Some(listener)));
        events.active = Arc::downgrade(&lease);
        Some((lease, heard))
    }

    pub(super) async fn end_events(&self) {
        let active = {
            let mut events = self.events.lock().unwrap();
            events.start = None;
            std::mem::take(&mut events.active).upgrade()
        };
        let listener = active.and_then(|lease| lease.lock().unwrap().take());
        if let Some(listener) = listener {
            listener.stop().await;
        }
    }

    pub fn watch(&self) -> Viewer {
        let frames = self.frames.subscribe();
        self.wants_key();
        self.wanted.send_modify(|_| ());
        Viewer {
            frames,
            film: self.clone(),
        }
    }

    pub(crate) fn keep_reports(&self) -> Reports {
        self.wanted.send_modify(|wanted| wanted.reports += 1);
        Reports(self.wanted.clone())
    }

    /// Whoever watches needs another key frame.
    pub fn wants_key(&self) {
        self.begun.fetch_add(1, Ordering::Release);
    }

    /// Whether the stream should be open for somebody who watches.
    pub fn is_wanted(&self) -> bool {
        let wanted = self.wanted.borrow();
        !wanted.is_paused && (wanted.reports > 0 || self.is_watched())
    }

    pub fn is_paused(&self) -> bool {
        self.wanted.borrow().is_paused
    }

    /// Nobody gets anything while the owner uses the iPhone.
    pub fn pause(&self, is_paused: bool) {
        self.wanted
            .send_modify(|wanted| wanted.is_paused = is_paused);
        if is_paused {
            let active = std::mem::take(&mut self.events.lock().unwrap().active);
            if let Some(lease) = active.upgrade() {
                lease.lock().unwrap().take();
            }
        }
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
        self.begun.load(Ordering::Acquire)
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
    fn foreground_reports_need_no_frames_and_end_with_the_last_view() {
        let film = Film::default();
        let one = film.keep_reports();
        let two = film.keep_reports();
        assert!(film.is_wanted());
        assert!(!film.is_watched());
        assert_eq!(film.begun(), 0);
        drop(one);
        assert!(film.is_wanted());
        film.pause(true);
        assert!(!film.is_wanted());
        film.pause(false);
        assert!(film.is_wanted());
        drop(two);
        assert!(!film.is_wanted());
    }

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
