//! Measures every call to the iPhone, to show where the time of an input goes.
//!
//! Only the kind of a call and its times are kept: no app, no text and no point.

use std::{
    borrow::Cow,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::times::Observer;
use crate::control::{
    Asking, BreakThen, Broken, Button, CalculatorSkip, Changes, Connect, Device, Fault, Front,
    Fronts, Input, Launch, Listing, Measure, Naming, PadFile, PadKind, PadTrace, Powering, Reading,
    Say, SkipReason, StopKind, StopStage, TapsStop, Touch, TreeReading, Turning, UnclearKind,
    VideoSkip, watching::Film,
};

/// More than this in one request would only fill the screen.
const KEPT: usize = 100;

/// Calls can overlap, so their times do not add up to that of the request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub call: String,
    /// From the start of the request.
    pub at_ms: u64,
    pub ms: u64,
}

struct Done {
    call: Cow<'static, str>,
    began: Instant,
    ended: Instant,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skips {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_kind: Option<StopKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_stage: Option<StopStage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_skip: Option<VideoSkip>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unclear_kind: Option<UnclearKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_skip: Option<SkipReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_skip: Option<SkipReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_why: Option<crate::control::DisplayWhy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permit_why: Option<crate::control::PermitWhy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_why: Option<crate::control::RowWhy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ac_skip: Option<SkipReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taps_stop: Option<TapsStop>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub front_changed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub front_unclear: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub front_home: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken_by: Option<crate::control::Break>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken_how: Option<crate::control::BreakHow>,
    /// Since the launch was answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken_ms: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken_settled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken_then: Option<BreakThen>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_why: Option<crate::control::RepeatWhy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_again: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_again: Option<bool>,
    /// Why that one was of no use either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_unread: Option<crate::control::ResultUnread>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_result: Option<crate::control::AfterResult>,
    /// Why that is `unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_unknown: Option<crate::control::UnknownWhy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pad_gone: Option<crate::control::PadGone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pad_file: Option<crate::control::PadFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<crate::control::LaunchTrace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<crate::control::MapTrace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pad_saved: Option<PadTrace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pad_settle: Option<PadTrace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pad_clear: Option<PadTrace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsure: Option<crate::control::UnsureTrace>,
    /// The same for the next reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsure_again: Option<crate::control::UnsureTrace>,
}

/// What was asked about the app in front during a request, for [`Skips`].
#[derive(Default)]
struct Answers {
    launched: Option<Instant>,
    /// When each question was sent, and its answer.
    fronts: Vec<(Instant, BreakThen)>,
    broken_at: Option<Instant>,
}

/// What to count once the answer to a request with `--timing` is there.
#[derive(Default)]
struct Looks {
    is_timed: bool,
    list: Vec<(PadKind, Measure)>,
}

/// For one request with `--timing`. Others can use the same connection after it.
pub struct Timed(Calls);

/// What one request kept to be counted. It belongs to nobody else, so a count
/// that goes on after its request was cut off reaches no later one.
pub struct Counting(Vec<(PadKind, Measure)>);

/// What came out of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counted {
    saved: Option<PadTrace>,
    settle: Option<PadTrace>,
    clear: Option<PadTrace>,
}

impl Drop for Timed {
    fn drop(&mut self) {
        *self.0.looks() = Looks::default();
    }
}

impl Timed {
    /// Ends the request for everything that is not counted yet. `None` if there
    /// is nothing to count.
    pub fn end(self) -> Option<Counting> {
        let list = std::mem::take(&mut self.0.looks().list);
        (!list.is_empty()).then_some(Counting(list))
    }

    /// Counts what was kept since the last time.
    #[cfg(test)]
    pub(crate) fn measure(&self) {
        let list = std::mem::take(&mut self.0.looks().list);
        self.0.skips().count(Counting(list).count());
    }
}

impl Counting {
    /// This takes a while, so it should not block anything else.
    pub fn count(self) -> Counted {
        let mut counted = Counted::default();
        for (kind, measure) in self.0 {
            let trace = Some(measure());
            match kind {
                PadKind::Saved => counted.saved = trace,
                PadKind::Settle => counted.settle = trace,
                PadKind::Clear => counted.clear = trace,
            }
        }
        counted
    }
}

impl Skips {
    /// What was not counted stays as it is.
    pub fn count(&mut self, counted: Counted) {
        self.pad_saved = counted.saved.or(self.pad_saved);
        self.pad_settle = counted.settle.or(self.pad_settle);
        self.pad_clear = counted.clear.or(self.pad_clear);
    }
}

#[derive(Clone, Default)]
pub struct Calls(
    Arc<Mutex<Vec<Done>>>,
    Observer,
    Arc<Mutex<Skips>>,
    Arc<Mutex<Answers>>,
    Arc<Mutex<Looks>>,
    #[cfg(test)] Arc<Mutex<Vec<&'static str>>>,
);

impl Calls {
    /// Learns from the same calls how long an app takes.
    pub fn observer(&self) -> &Observer {
        &self.1
    }

    fn list(&self) -> MutexGuard<'_, Vec<Done>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Forgets what came before a request.
    pub fn clear(&self) {
        self.list().clear();
        *self.skips() = Skips::default();
        *self.answers() = Answers::default();
        #[cfg(test)]
        self.5.lock().unwrap().clear();
    }

    fn looks(&self) -> MutexGuard<'_, Looks> {
        self.4.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Until the returned guard is dropped.
    pub fn time(&self) -> Timed {
        self.looks().is_timed = true;
        Timed(self.clone())
    }

    pub(crate) fn skips(&self) -> MutexGuard<'_, Skips> {
        self.2.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn answers(&self) -> MutexGuard<'_, Answers> {
        self.3.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Only the first break of a request, with the answer that came after it.
    fn broken(&self, broken: Option<Broken>) {
        let mut skips = self.skips();
        let Some(broken) = broken.filter(|_| skips.broken_by.is_none()) else {
            return;
        };
        let mut answers = self.answers();
        answers.broken_at = broken.at;
        skips.broken_by = Some(broken.why);
        skips.broken_how = broken.how;
        skips.broken_settled = broken.settled;
        skips.broken_ms = broken.at.zip(answers.launched).and_then(|(at, launched)| {
            let ms = |time: std::time::Duration| i32::try_from(time.as_millis()).ok();
            match at.checked_duration_since(launched) {
                Some(after) => ms(after),
                None => ms(launched - at).map(|ms| -ms),
            }
        });
        skips.broken_then = broken.at.map(|at| {
            let next = answers.fronts.iter().find(|(asked, _)| *asked >= at);
            next.map_or(BreakThen::None, |(_, then)| *then)
        });
    }

    /// An answer that comes later still counts for a break from before.
    fn answered(&self, asked: Instant, front: &Front) {
        let then = match front {
            Front::App(id) if id == crate::elements::CALCULATOR => BreakThen::Calculator,
            Front::Home => BreakThen::Home,
            Front::App(_) | Front::Locked => BreakThen::Other,
            _ => BreakThen::Unclear,
        };
        let mut skips = self.skips();
        let mut answers = self.answers();
        if answers.fronts.len() < KEPT {
            answers.fronts.push((asked, then));
        }
        if skips.broken_then == Some(BreakThen::None)
            && answers.broken_at.is_some_and(|at| asked >= at)
        {
            skips.broken_then = Some(then);
        }
    }

    /// The calls that ended since `start`, in the order in which they began.
    pub fn since(&self, start: Instant) -> Vec<Call> {
        let ms = |time: std::time::Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        let mut list = std::mem::take(&mut *self.list());
        list.sort_by_key(|done| done.began);
        let calls = list.into_iter().map(|done| {
            // One that an earlier input left running only counts from here.
            let began = done.began.max(start);
            Call {
                call: done.call.into_owned(),
                at_ms: ms(began.duration_since(start)),
                ms: ms(done.ended.duration_since(began)),
            }
        });
        calls.collect()
    }

    /// How many calls of this kind began, including the one that still runs.
    #[cfg(test)]
    pub(crate) fn begun(&self, call: &'static str) -> usize {
        self.5
            .lock()
            .unwrap()
            .iter()
            .filter(|c| **c == call)
            .count()
    }

    /// Also counts a call that is dropped halfway.
    fn begin(&self, call: &'static str) -> Running {
        #[cfg(test)]
        self.5.lock().unwrap().push(call);
        Running {
            calls: self.clone(),
            call,
            began: Instant::now(),
        }
    }
}

struct Running {
    calls: Calls,
    call: &'static str,
    began: Instant,
}

impl Drop for Running {
    fn drop(&mut self) {
        let ended = Instant::now();
        let mut list = self.calls.list();
        let is_full = list.len() >= KEPT;
        match list.last_mut() {
            // Many keys, or the points of one swipe, are one line.
            Some(last) if last.call == self.call && matches!(self.call, "touch" | "key") => {
                last.ended = ended;
            }
            _ if is_full => {}
            _ => list.push(Done {
                call: self.call.into(),
                began: self.began,
                ended,
            }),
        }
    }
}

/// A connection, or what opens one, that measures its calls.
pub struct Measured<T> {
    inner: T,
    calls: Calls,
}

impl<T> Measured<T> {
    pub fn new(inner: T, calls: Calls) -> Self {
        Self { inner, calls }
    }
}

impl<C: Connect> Connect for Measured<C> {
    type Device = Measured<C::Device>;

    async fn connect(&mut self, say: Say<'_>) -> Result<Self::Device, Fault> {
        let _running = self.calls.begin("connect");
        let inner = self.inner.connect(say).await?;
        Ok(Measured::new(inner, self.calls.clone()))
    }

    fn film(&self) -> Option<Film> {
        self.inner.film()
    }
}

impl<D: Device> Measured<D> {
    fn tree_call(&mut self, quick: bool, start: impl FnOnce(&mut D) -> TreeReading) -> TreeReading {
        let running = self.calls.begin("read elements");
        let reading = start(&mut self.inner);
        Box::pin(async move {
            let result = reading.await;
            // Durations include preparation and cleanup. Only a fixed status
            // may appear here, never a field, an app or a device error string.
            let note = match &result {
                Ok(tree) if !tree.has_ended => Some("element stop unconfirmed"),
                Ok(tree) if !quick && !tree.has_ids => Some("element identifiers missing"),
                Err(crate::control::tree::Unread::CleanupUnconfirmed) => {
                    Some("element stop unconfirmed")
                }
                Err(crate::control::tree::Unread::NoData(_)) => Some("no element data"),
                Err(_) => Some("element read failed"),
                _ => None,
            };
            if let Some(note) = note {
                drop(running.calls.begin(note));
            }
            result
        })
    }

    fn front_call(&mut self, confirm: bool) -> Asking {
        let running = self.calls.begin(if confirm {
            "check app monitor"
        } else {
            "app in front"
        });
        let asking = if confirm {
            self.inner.confirm_front()
        } else {
            self.inner.ask_front()
        };
        Box::pin(async move {
            let front = asking.await;
            if !confirm {
                let mut stats = running.calls.skips();
                let count = match &front {
                    Ok(crate::control::Front::Home) => Some(&mut stats.front_home),
                    Ok(front @ crate::control::Front::Unclear(_)) => {
                        stats.unclear_kind = front.unclear_kind();
                        Some(&mut stats.front_unclear)
                    }
                    Err(Fault::ForegroundChanged) => Some(&mut stats.front_changed),
                    _ => None,
                };
                if let Some(count) = count {
                    *count.get_or_insert(0) += 1;
                }
            }
            if let Ok(front) = &front {
                if !confirm {
                    running.calls.answered(running.began, front);
                }
                running.calls.observer().front(front);
            }
            front
        })
    }
}

impl<D: Device> Device for Measured<D> {
    fn ask_front(&mut self) -> Asking {
        self.front_call(false)
    }

    fn recent_front(&self, since: tokio::time::Instant) -> Option<crate::control::Front> {
        self.inner.recent_front(since)
    }

    async fn ask_lock(&mut self) -> Result<bool, Fault> {
        let _running = self.calls.begin("ask lock");
        self.inner.ask_lock().await
    }

    fn confirm_front(&mut self) -> Asking {
        self.front_call(true)
    }

    async fn confirm_release(&mut self) -> Result<(), Fault> {
        let _running = self.calls.begin("check release");
        self.inner.confirm_release().await
    }

    fn ask_power(&mut self) -> Powering {
        self.inner.ask_power()
    }

    fn read(&mut self) -> Reading {
        let running = self.calls.begin("read screen");
        let reading = self.inner.read();
        Box::pin(async move {
            let _running = running;
            reading.await
        })
    }

    fn ask_orientation(&mut self, ready: tokio::sync::oneshot::Receiver<()>) -> Turning {
        let running = self.calls.begin("ask orientation");
        let answer = self.inner.ask_orientation(ready);
        Box::pin(async move {
            let _running = running;
            answer.await
        })
    }

    async fn element_identifier(&mut self, handle: &[u8]) -> Option<String> {
        let _running = self.calls.begin("read element identifier");
        self.inner.element_identifier(handle).await
    }

    fn read_tree(&mut self, quick: bool) -> TreeReading {
        self.tree_call(quick, |inner| inner.read_tree(quick))
    }

    fn refresh_tree(&mut self, turned: Arc<OnceLock<Instant>>) -> TreeReading {
        self.tree_call(true, |inner| inner.refresh_tree(turned))
    }

    async fn clear(&mut self) {
        self.inner.clear().await;
    }

    async fn finish(&mut self) {
        self.inner.finish().await;
    }

    async fn capture(&mut self) -> Result<Vec<u8>, Fault> {
        let _running = self.calls.begin("capture");
        self.inner.capture().await
    }

    fn apps(&mut self) -> Listing {
        let running = self.calls.begin("apps");
        let listing = self.inner.apps();
        Box::pin(async move {
            let _running = running;
            listing.await
        })
    }

    fn home_names(&mut self) -> Naming {
        let running = self.calls.begin("names at home");
        let naming = self.inner.home_names();
        Box::pin(async move {
            let _running = running;
            naming.await
        })
    }

    async fn launch(&mut self, app: &Launch) -> Result<(), Fault> {
        let _running = self.calls.begin("launch");
        self.calls.observer().opens(&app.app);
        let launched = self.inner.launch(app).await;
        if launched.is_err() {
            self.calls.observer().input();
        } else {
            self.calls.answers().launched = Some(Instant::now());
        }
        launched
    }

    async fn show(&mut self) -> Result<(), Fault> {
        self.inner.show().await
    }

    async fn arm(&mut self, input: Input) -> Result<(), Fault> {
        let _running = self.calls.begin("get ready");
        self.inner.arm(input).await
    }

    async fn release(&mut self) {
        let _running = self.calls.begin("let go");
        self.inner.release().await;
    }

    async fn focus(&mut self, handle: &[u8]) -> Result<(), Fault> {
        let _running = self.calls.begin("focus");
        self.inner.focus(handle).await
    }

    fn note(&mut self, what: String) {
        let now = Instant::now();
        let mut list = self.calls.list();
        if list.len() < KEPT {
            list.push(Done {
                call: what.clone().into(),
                began: now,
                ended: now,
            });
        }
        drop(list);
        self.inner.note(what);
    }

    async fn unplug_keys(&mut self) -> bool {
        let _running = self.calls.begin("let go of the keys");
        self.inner.unplug_keys().await
    }

    fn launch_frame_start(&self) -> Option<tokio::time::Instant> {
        self.inner.launch_frame_start()
    }

    fn video_skip(&self) -> VideoSkip {
        self.inner.video_skip()
    }

    fn unclear(&self, kind: UnclearKind) {
        self.calls.skips().unclear_kind = Some(kind);
    }

    fn stopped(&self, kind: StopKind, stage: StopStage) {
        let mut stats = self.calls.skips();
        if stats.stop_kind.is_none() {
            stats.stop_kind = Some(kind);
            stats.stop_stage = Some(stage);
        }
    }

    fn calculator_skip(&self, skip: CalculatorSkip) {
        if let CalculatorSkip::Again(broken, _)
        | CalculatorSkip::ResultAgain(broken, _)
        | CalculatorSkip::AfterResult(broken, ..) = &skip
        {
            self.calls.broken(*broken);
        }
        let mut skips = self.calls.skips();
        match skip {
            CalculatorSkip::Frame(reason) => {
                skips.layout_skip.get_or_insert(SkipReason::Frame);
                skips.video_skip.get_or_insert(reason);
            }
            CalculatorSkip::Layout(reason) => {
                skips.layout_skip.get_or_insert(reason);
            }
            CalculatorSkip::Display(reason) => {
                skips.display_skip.get_or_insert(reason);
            }
            CalculatorSkip::Moving(why) => {
                if skips.display_skip.is_none() {
                    skips.display_skip = Some(SkipReason::Moving);
                    skips.display_why = Some(why);
                }
            }
            CalculatorSkip::Row(why) => {
                skips.row_why.get_or_insert(why);
            }
            CalculatorSkip::Permit(why) => {
                if skips.taps_stop.is_none() {
                    skips.taps_stop = Some(TapsStop::Permit);
                    skips.permit_why = Some(why);
                }
            }
            CalculatorSkip::Ac(reason) => {
                skips.ac_skip.get_or_insert(reason);
            }
            CalculatorSkip::Taps(stage) => {
                skips.taps_stop.get_or_insert(stage);
            }
            CalculatorSkip::Again(_, again) => {
                skips.read_again.get_or_insert(again);
            }
            CalculatorSkip::ResultAgain(_, again) => {
                skips.result_again = Some(again);
            }
            CalculatorSkip::ResultUnread(why) => {
                skips.result_unread.get_or_insert(why);
            }
            CalculatorSkip::AfterResult(_, after, why) => {
                (skips.after_result, skips.after_unknown) = (Some(after), why);
            }
            CalculatorSkip::PadLook(kind, measure) => {
                let mut looks = self.calls.looks();
                if looks.is_timed {
                    looks.list.push((kind, measure));
                }
            }
            CalculatorSkip::Repeat(why) => {
                skips.repeat_why.get_or_insert(why);
            }
            CalculatorSkip::Pad(why, file) => {
                // What ended the file matters more than what came before.
                let was_kept = skips.pad_file == Some(PadFile::Kept);
                if skips.pad_gone.is_none() || was_kept && file != PadFile::Kept {
                    (skips.pad_gone, skips.pad_file) = (Some(why), Some(file));
                }
            }
            CalculatorSkip::Launch(trace) => skips.launch = Some(trace),
            CalculatorSkip::Map(trace) => skips.map.get_or_insert_default().add(trace),
            CalculatorSkip::Unsure(trace) => {
                if skips.unsure.is_none() {
                    skips.unsure = Some(trace);
                } else {
                    skips.unsure_again.get_or_insert(trace);
                }
            }
        };
    }

    fn is_timed(&self) -> bool {
        self.calls.looks().is_timed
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
        let changes = self.inner.changes();
        self.calls.observer().changes(changes.as_ref());
        changes
    }

    fn works(&mut self, is_busy: bool) {
        self.inner.works(is_busy);
    }

    fn is_flickering(&mut self) -> bool {
        self.inner.is_flickering()
    }

    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        let _running = self.calls.begin("touch");
        self.calls.observer().input();
        self.inner.touch(touch).await
    }

    async fn key(&mut self, usage: u8, down: bool) -> Result<(), Fault> {
        let _running = self.calls.begin("key");
        self.calls.observer().input();
        self.inner.key(usage, down).await
    }

    async fn keys(&mut self, down: &[u8]) -> Result<(), Fault> {
        let _running = self.calls.begin("key");
        self.calls.observer().input();
        self.inner.keys(down).await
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

    fn is_reading_stuck(&self) -> bool {
        self.inner.is_reading_stuck()
    }

    fn has_emoji_keyboard(&self) -> bool {
        self.inner.has_emoji_keyboard()
    }

    async fn button(&mut self, button: Button, down: bool) -> Result<(), Fault> {
        let _running = self.calls.begin("button");
        self.calls.observer().input();
        self.inner.button(button, down).await
    }

    async fn set_clipboard(&mut self, text: &str) -> Result<(), Fault> {
        self.inner.set_clipboard(text).await
    }
}

/// The answer that counts is the first one to a question from after the break,
/// whether it came before or after the break was looked at.
#[tokio::test(start_paused = true)]
async fn a_break_is_told_with_the_next_answer() {
    use crate::control::{Break, BreakHow};
    let calculator = Front::App(crate::elements::CALCULATOR.into());
    let other = Front::App("example.private".into());
    let wait = || tokio::time::sleep(std::time::Duration::from_millis(30));
    for (next, then) in [
        (Some(calculator.clone()), BreakThen::Calculator),
        (Some(Front::Home), BreakThen::Home),
        (Some(other.clone()), BreakThen::Other),
        (Some(Front::Locked), BreakThen::Other),
        (Some(Front::Hidden), BreakThen::Unclear),
        (None, BreakThen::None),
    ] {
        for is_late in [false, true] {
            for launched in [false, true] {
                let calls = Calls::default();
                if launched {
                    calls.answers().launched = Some(Instant::now());
                }
                let early = Instant::now();
                wait().await;
                let broken = Broken {
                    why: Break::OtherApp,
                    how: Some(BreakHow::Background),
                    at: Some(Instant::now()),
                    settled: Some(true),
                };
                wait().await;
                // Asked before, so it says nothing about the time after.
                calls.answered(early, &other);
                let answer = || {
                    if let Some(next) = &next {
                        calls.answered(Instant::now(), next);
                        calls.answered(Instant::now(), &other);
                    }
                };
                if !is_late {
                    answer();
                }
                calls.broken(None);
                calls.broken(Some(broken));
                calls.broken(Some(Break::Gap.into()));
                if is_late {
                    answer();
                }
                let skips = *calls.skips();
                assert_eq!(skips.broken_by, Some(Break::OtherApp));
                assert_eq!(skips.broken_how, Some(BreakHow::Background));
                assert_eq!(skips.broken_settled, Some(true));
                assert_eq!(skips.broken_ms, launched.then_some(30));
                assert_eq!(skips.broken_then, Some(then), "{next:?} {is_late}");
                calls.clear();
                assert_eq!(*calls.skips(), Skips::default());
                assert!(calls.answers().fronts.is_empty());
            }
        }
    }
}
