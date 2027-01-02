//! Where a request spends its time. Only durations are kept, nothing about what was
//! asked for or what is on the screen.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use serde::Serialize;
use tokio::time::{Duration, Instant};

use crate::control::{
    Asking, Button, Changes, Connect, Device, Fault, Fronts, Input, Launch, Listing, Naming,
    Powering, Reading, Say, Touch, TreeReading, Turning, watching::Film,
};

/// What the iPhone is doing for a request. When two happen at once, the first in
/// this order counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Input,
    Picture,
    Ready,
    Front,
    Shrink,
    Other,
}

/// Milliseconds. The parts add up to the total, apart from rounding. An agent only gets the
/// total, because nothing it does depends on the parts.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Times {
    /// From the arrival of the request until its answer was ready. The rest of what
    /// you measure is the network.
    pub total: u64,
    /// Until it was its turn.
    #[serde(skip)]
    pub queue: u64,
    /// Asking the iPhone which app is in front.
    #[serde(skip)]
    pub front: u64,
    /// Getting the iPhone ready for touches or keys.
    #[serde(skip)]
    pub ready: u64,
    /// Touches, keys and opening apps.
    #[serde(skip)]
    pub input: u64,
    /// Pauses, such as between two taps or until the screen is still.
    #[serde(skip)]
    pub wait: u64,
    /// Taking pictures.
    #[serde(skip)]
    pub picture: u64,
    /// Making pictures smaller.
    #[serde(skip)]
    pub shrink: u64,
    /// Everything else that the iPhone was asked: mostly reading the screen, also to see where
    /// text goes, and the list of apps.
    #[serde(skip)]
    pub other: u64,
}

fn ms(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

impl Times {
    /// Until the answer was ready for the agent.
    pub fn finish(&mut self, total: Duration) {
        self.total = ms(total);
    }

    /// For answers that are only text.
    pub fn line(&self) -> String {
        format!("Time: {} ms", self.total)
    }
}

#[derive(Default)]
struct Log {
    /// Between requests nobody wants to know.
    is_on: bool,
    spans: Vec<(Phase, Instant, Instant)>,
    launched: Option<Instant>,
    /// When the iPhone last answered, also between requests.
    answered: Option<Instant>,
}

/// Hears from [`Timed`] what the iPhone is asked to do.
#[derive(Clone, Default)]
pub struct Clock(Arc<Mutex<Log>>);

impl Clock {
    fn log(&self) -> MutexGuard<'_, Log> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For the next request.
    pub fn start(&self) {
        *self.log() = Log {
            is_on: true,
            answered: self.answered(),
            ..Log::default()
        };
    }

    /// When this request last opened an app.
    pub fn launched(&self) -> Option<Instant> {
        self.log().launched
    }

    /// When the iPhone last answered anything, for whomever it was asked.
    pub fn answered(&self) -> Option<Instant> {
        self.log().answered
    }

    fn hears<T>(&self, answer: Result<T, Fault>) -> Result<T, Fault> {
        if answer.is_ok() {
            self.log().answered = Some(Instant::now());
        }
        answer
    }

    /// Ends the request that came at `came` and had its turn at `began`.
    pub fn stop(&self, came: Instant, began: Instant) -> Times {
        let spans = {
            let mut log = self.log();
            log.is_on = false;
            std::mem::take(&mut log.spans)
        };
        split(came, began, Instant::now(), &spans)
    }

    /// Pictures are being made smaller until what this gives is dropped.
    pub fn shrinking(&self) -> impl Drop + use<> {
        self.begin(Phase::Shrink)
    }

    fn begin(&self, phase: Phase) -> Running {
        Running {
            clock: self.clone(),
            phase,
            from: Instant::now(),
        }
    }
}

/// Counts until it is dropped, also when the call is given up.
struct Running {
    clock: Clock,
    phase: Phase,
    from: Instant,
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut log = self.clock.log();
        if log.is_on {
            log.spans.push((self.phase, self.from, Instant::now()));
        }
    }
}

/// Gives every moment of the request to one phase.
fn split(
    came: Instant,
    began: Instant,
    end: Instant,
    spans: &[(Phase, Instant, Instant)],
) -> Times {
    let clip = |at: Instant| at.clamp(began, end);
    let mut edges: Vec<_> = spans
        .iter()
        .flat_map(|(_, from, to)| [clip(*from), clip(*to)])
        .chain([began, end])
        .collect();
    edges.sort_unstable();
    edges.dedup();
    let mut sums = [Duration::ZERO; 7];
    for edge in edges.windows(2) {
        let (from, to) = (edge[0], edge[1]);
        let running = spans.iter().filter(|(_, a, b)| *a <= from && *b >= to);
        let phase = running.map(|(phase, ..)| *phase).min();
        sums[phase.map_or(6, |phase| phase as usize)] += to - from;
    }
    let [input, picture, ready, front, shrink, other, wait] = sums.map(ms);
    Times {
        total: ms(end - came),
        queue: ms(began - came),
        front,
        ready,
        input,
        wait,
        picture,
        shrink,
        other,
    }
}

/// A connection, or what opens one, that tells a [`Clock`] what takes how long.
pub struct Timed<T> {
    inner: T,
    clock: Clock,
    /// While a finger or key is down.
    held: Option<Running>,
}

impl<T> Timed<T> {
    pub fn new(inner: T, clock: Clock) -> Self {
        Self {
            inner,
            clock,
            held: None,
        }
    }

    fn hold(&mut self) {
        if self.held.is_none() {
            self.held = Some(self.clock.begin(Phase::Input));
        }
    }
}

impl<C: Connect> Connect for Timed<C> {
    type Device = Timed<C::Device>;

    async fn connect(&mut self, say: Say<'_>) -> Result<Self::Device, Fault> {
        let inner = self.inner.connect(say).await?;
        Ok(Timed::new(inner, self.clock.clone()))
    }

    fn film(&self) -> Option<Film> {
        self.inner.film()
    }
}

impl<D: Device> Timed<D> {
    fn tree_call(&mut self, start: impl FnOnce(&mut D) -> TreeReading) -> TreeReading {
        let tree = start(&mut self.inner);
        let running = self.clock.begin(Phase::Other);
        Box::pin(async move {
            let _running = running;
            tree.await
        })
    }

    fn front_call(&mut self, confirm: bool) -> Asking {
        let answer = if confirm {
            self.inner.confirm_front()
        } else {
            self.inner.ask_front()
        };
        let running = self.clock.begin(Phase::Front);
        Box::pin(async move {
            let running = running;
            running.clock.hears(answer.await)
        })
    }
}

impl<D: Device> Device for Timed<D> {
    fn ask_front(&mut self) -> Asking {
        self.front_call(false)
    }

    fn recent_front(&self, since: tokio::time::Instant) -> Option<crate::control::Front> {
        self.inner.recent_front(since)
    }

    async fn ask_lock(&mut self) -> Result<bool, Fault> {
        let _running = self.clock.begin(Phase::Other);
        self.inner.ask_lock().await
    }

    fn confirm_front(&mut self) -> Asking {
        self.front_call(true)
    }

    async fn confirm_release(&mut self) -> Result<(), Fault> {
        let _running = self.clock.begin(Phase::Other);
        self.inner.confirm_release().await
    }

    /// Nobody waits for it, so it takes no time.
    fn ask_power(&mut self) -> Powering {
        self.inner.ask_power()
    }

    fn read(&mut self) -> Reading {
        let screen = self.inner.read();
        let running = self.clock.begin(Phase::Other);
        Box::pin(async move {
            let _running = running;
            screen.await
        })
    }

    fn ask_orientation(&mut self, ready: tokio::sync::oneshot::Receiver<()>) -> Turning {
        let answer = self.inner.ask_orientation(ready);
        let running = self.clock.begin(Phase::Other);
        Box::pin(async move {
            let _running = running;
            answer.await
        })
    }

    async fn element_identifier(&mut self, handle: &[u8]) -> Option<String> {
        let _running = self.clock.begin(Phase::Other);
        self.inner.element_identifier(handle).await
    }

    fn read_tree(&mut self, quick: bool) -> TreeReading {
        self.tree_call(|inner| inner.read_tree(quick))
    }

    fn refresh_tree(&mut self, turned: Arc<OnceLock<Instant>>) -> TreeReading {
        self.tree_call(|inner| inner.refresh_tree(turned))
    }

    async fn clear(&mut self) {
        self.inner.clear().await;
    }

    async fn finish(&mut self) {
        self.inner.finish().await;
    }

    async fn capture(&mut self) -> Result<Vec<u8>, Fault> {
        let _running = self.clock.begin(Phase::Picture);
        self.clock.hears(self.inner.capture().await)
    }

    fn apps(&mut self) -> Listing {
        let running = self.clock.begin(Phase::Other);
        let listing = self.inner.apps();
        Box::pin(async move {
            let _running = running;
            listing.await
        })
    }

    fn home_names(&mut self) -> Naming {
        let running = self.clock.begin(Phase::Other);
        let naming = self.inner.home_names();
        Box::pin(async move {
            let _running = running;
            naming.await
        })
    }

    async fn launch(&mut self, app: &Launch) -> Result<(), Fault> {
        let _running = self.clock.begin(Phase::Input);
        let result = self.inner.launch(app).await;
        self.clock.log().launched = Some(Instant::now());
        result
    }

    async fn show(&mut self) -> Result<(), Fault> {
        self.inner.show().await
    }

    async fn arm(&mut self, input: Input) -> Result<(), Fault> {
        let _running = self.clock.begin(Phase::Ready);
        self.inner.arm(input).await
    }

    async fn release(&mut self) {
        let _running = self.clock.begin(Phase::Ready);
        self.inner.release().await;
    }

    async fn focus(&mut self, handle: &[u8]) -> Result<(), Fault> {
        self.inner.focus(handle).await
    }

    fn note(&mut self, what: String) {
        self.inner.note(what);
    }

    async fn unplug_keys(&mut self) -> bool {
        let _running = self.clock.begin(Phase::Ready);
        self.inner.unplug_keys().await
    }

    fn stationary_frame(&self, came: tokio::time::Instant) -> bool {
        self.inner.stationary_frame(came)
    }

    fn video_span(&self) -> Option<(tokio::time::Instant, tokio::time::Instant)> {
        self.inner.video_span()
    }

    fn input_surface(&self) -> Option<(crate::control::Front, crate::control::tree::Size)> {
        self.inner.input_surface()
    }

    fn launch_frame_start(&self) -> Option<tokio::time::Instant> {
        self.inner.launch_frame_start()
    }

    fn video_skip(&self) -> crate::control::VideoSkip {
        self.inner.video_skip()
    }

    fn tap_frame(&self) -> crate::control::TapFrame {
        self.inner.tap_frame()
    }

    fn tap_observer(&self) -> Option<crate::control::TapObserver> {
        self.inner.tap_observer()
    }

    fn needs_tap_frame(&self) -> bool {
        self.inner.needs_tap_frame()
    }

    fn key_asked(&self) -> Option<(tokio::time::Instant, crate::control::KeyBy)> {
        self.inner.key_asked()
    }

    fn request_tap_frame(&mut self, until: tokio::time::Instant) {
        self.inner.request_tap_frame(until);
    }

    fn changes(&mut self) -> Option<Changes> {
        self.inner.changes()
    }

    fn works(&mut self, is_busy: bool) {
        self.inner.works(is_busy);
    }

    fn is_flickering(&mut self) -> bool {
        self.inner.is_flickering()
    }

    fn resume_screen_events(&mut self) {
        self.inner.resume_screen_events();
    }

    fn protect_apps(&mut self, apps: &[String]) {
        self.inner.protect_apps(apps);
    }

    fn front_revision(&self) -> Option<crate::control::FrontRevision> {
        self.inner.front_revision()
    }

    fn fronts(&mut self) -> Option<Fronts> {
        self.inner.fronts()
    }

    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        self.hold();
        let result = self.inner.touch(touch).await;
        if touch.is_up() {
            self.held = None;
        }
        result
    }

    async fn key(&mut self, usage: u8, down: bool) -> Result<(), Fault> {
        self.hold();
        let result = self.inner.key(usage, down).await;
        if !down {
            self.held = None;
        }
        result
    }

    fn is_reading_stuck(&self) -> bool {
        self.inner.is_reading_stuck()
    }

    fn has_emoji_keyboard(&self) -> bool {
        self.inner.has_emoji_keyboard()
    }

    async fn keys(&mut self, down: &[u8]) -> Result<(), Fault> {
        self.hold();
        let result = self.inner.keys(down).await;
        if down.is_empty() {
            self.held = None;
        }
        result
    }

    async fn button(&mut self, button: Button, down: bool) -> Result<(), Fault> {
        self.hold();
        let result = self.inner.button(button, down).await;
        if !down {
            self.held = None;
        }
        result
    }

    async fn set_clipboard(&mut self, text: &str) -> Result<(), Fault> {
        let _running = self.clock.begin(Phase::Input);
        self.inner.set_clipboard(text).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_moment_counts_once() {
        let came = Instant::now();
        let at = |ms| came + Duration::from_millis(ms);
        let spans = [
            // From before its turn, such as a check of the connection.
            (Phase::Front, at(50), at(150)),
            // Both at once.
            (Phase::Ready, at(200), at(500)),
            (Phase::Front, at(200), at(700)),
            // A question while a finger is down.
            (Phase::Input, at(800), at(850)),
            (Phase::Front, at(840), at(900)),
            (Phase::Picture, at(900), at(1400)),
            (Phase::Shrink, at(1420), at(1490)),
        ];
        let times = split(came, at(100), at(1500), &spans);
        let expected = Times {
            total: 1500,
            queue: 100,
            front: 50 + 200 + 50,
            ready: 300,
            input: 50,
            wait: 50 + 100 + 20 + 10,
            picture: 500,
            shrink: 70,
            other: 0,
        };
        assert_eq!(times, expected);
        // An agent only gets the total.
        assert_eq!(times.line(), "Time: 1500 ms");
        assert_eq!(
            serde_json::json!(times),
            serde_json::json!({ "total": 1500 })
        );
        assert_eq!(Times::default().line(), "Time: 0 ms");
    }
}
