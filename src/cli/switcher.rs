//! Leaving the app switcher.
//!
//! While it is open, an iPhone goes on naming the app from before. It also names the
//! app that was opened from it before that one covers the screen. So a picture taken
//! at once could show the cards of protected apps, and a touch could hit one.

use std::{
    fmt, io,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::{
    sync::watch,
    time::{Instant, sleep, sleep_until, timeout, timeout_at},
};

use super::{
    rules::{Policy, Rules},
    saved,
    screen_state::{ScreenState, Shown, When},
};
use crate::control::{
    Asking, Batch, Button, Changes, Connect, Control, Device, Expect, Fault, Front, Fronts, Gate,
    Go, Input, Launch, Listing, Naming, Next, Powering, Reading, Reason, Report, Say, Scene, Shot,
    Step, Touch, TreeReading, Turning,
    tree::{Overlay, Tree, Unread},
    watching::Film,
};

/// How long the app switcher may stay on the screen after something else counts as
/// in front. Not measured well yet.
const LEAVING: Duration = Duration::from_millis(if cfg!(test) { 1500 } else { 2000 });
/// How long to wait for the screen to change after that.
const CHANGE: Duration = Duration::from_millis(if cfg!(test) { 1500 } else { 5000 });
/// Something small can move before the app covers the screen, such as a banner. So
/// the time begins again with every change, but not longer than this.
const LONGEST: Duration = Duration::from_millis(if cfg!(test) { 3000 } else { 5000 });
/// How often to look at the owner's rules for whoever waits for news.
const RULES: Duration = Duration::from_millis(200);
const NOTES: Duration = Duration::from_millis(20);
/// How often to look for another change meanwhile.
const NOTICE: Duration = Duration::from_millis(100);
/// How long the app switcher may take to open. Only a still screen shows when it
/// changes.
const OPENS: Duration = Duration::from_secs(1);

/// How long after a press of the Home button the next one waits. Two presses that
/// follow each other soon open the app switcher. How soon is not measured yet.
const HOME_APART: Duration = Duration::from_secs(1);

/// Whether the app switcher may be open. No service of the iPhone says so. Whoever
/// uses the same iPhone has to have the same one, and the next process finds it in
/// the folder.
#[derive(Clone)]
pub struct Memory {
    pub watch: Watch,
    /// Said instead of what is known. See [`Memory::stands_still`].
    still: Arc<Mutex<Option<Said>>>,
}

#[derive(Default)]
struct Guard {
    folder: Option<PathBuf>,
    is_open: AtomicBool,
}

struct Said {
    state: ScreenState,
    /// Of the rules at that time, see [`Policy::stamp`].
    rules: Option<u64>,
}

/// Until this is dropped, [`Memory::state`] stands still.
pub(crate) struct Still(Memory);

impl Drop for Still {
    fn drop(&mut self) {
        *self.0.still() = None;
        self.0.watch.shown.has_news();
    }
}

impl Memory {
    pub fn new(folder: Option<PathBuf>) -> Self {
        let is_open = folder.as_deref().is_some_and(saved::in_switcher);
        let watch = Watch {
            shown: Shown::under(folder.clone().map(Rules::in_folder)),
            guard: Arc::new(Guard {
                folder,
                is_open: AtomicBool::new(is_open),
            }),
            ..Watch::default()
        };
        if is_open {
            watch.shown.switcher_may_be_open();
        }
        Self {
            watch,
            still: Arc::default(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.watch.guard.is_open.load(Ordering::SeqCst)
    }

    /// What is known about the screen, as far as the rules allow to say it.
    pub fn state(&self, rules: &Rules) -> ScreenState {
        match rules.permit() {
            Ok(policy) => {
                let now = self.state_under(&policy);
                // Looked at last, or it could have begun to stand still meanwhile.
                match &*self.still() {
                    None => now,
                    Some(said) if said.rules.is_some() && said.rules == policy.stamp() => {
                        said.state.clone()
                    }
                    // What was known under other rules may be the owner's own business.
                    Some(_) => ScreenState::nothing(None),
                }
            }
            Err(why) => ScreenState::nothing(Some(why)),
        }
    }

    fn state_under(&self, policy: &Policy) -> ScreenState {
        let front = self.watch.shown.front_since();
        let has_left = front.is_some_and(|asked| self.watch.has_left_before(asked));
        self.watch.shown.state(policy, self.is_open(), has_left)
    }

    fn still(&self) -> MutexGuard<'_, Option<Said>> {
        self.still.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// From now on [`Self::state`] says what is known now, with the same time and age,
    /// whatever happens on the screen. Only the owner's rules still count.
    pub(crate) fn stands_still(&self) -> Still {
        let rules = self.watch.guard.folder.clone().map(Rules::in_folder);
        let policy = rules.and_then(|rules| rules.permit().ok());
        let state = policy.as_ref().map(|policy| self.state_under(policy));
        *self.still() = Some(Said {
            state: state.unwrap_or_else(|| ScreenState::nothing(None)),
            rules: policy.as_ref().and_then(Policy::stamp),
        });
        Still(self.clone())
    }

    /// Comes back as soon as something else is known than `last`. It asks the iPhone
    /// nothing. The owner can change the rules without anything else happening.
    pub(crate) async fn other_than(&self, last: &ScreenState, rules: &Rules) -> ScreenState {
        let mut news = self.watch.shown.news();
        loop {
            let now = self.state(rules);
            if !now.is_like(last) {
                return now;
            }
            if let Ok(Ok(())) = timeout(RULES, news.changed()).await {
                // One input notes several things.
                sleep(NOTES).await;
            }
        }
    }

    pub(crate) fn shown(&self) -> &Shown {
        &self.watch.shown
    }

    /// See [`Shown::moved`].
    pub(crate) async fn moved(&self, since: Instant) {
        self.watch.shown.moved(since).await;
    }

    /// [`Self::state`] by the rules in its own folder. Without one, nothing is known.
    pub fn known(&self) -> ScreenState {
        let rules = self.watch.guard.folder.clone().map(Rules::in_folder);
        rules.map_or_else(|| ScreenState::nothing(None), |rules| self.state(&rules))
    }

    /// Right before a reading that goes to [`Self::was_told`].
    pub(crate) fn asks(&self) -> When {
        self.watch.shown.asks()
    }

    /// A reading that nothing speaks against, for somebody who may see it.
    pub(crate) fn was_told(&self, tree: &Tree, asked: When) {
        if let Some(surface) = tree.surface() {
            let turned = tree.screen.orientation;
            self.watch.shown.was_read(surface, turned, asked);
        }
    }

    /// The root changed, but the same allowed app stayed in front.
    pub(crate) fn was_refused(&self, cover: Option<(Front, Overlay)>, after: &Front, asked: When) {
        if let Some((before, cover)) = cover
            && before == *after
        {
            self.shown().saw_cover(cover, asked);
        }
    }

    /// Before an input that can open it. After an error nothing may be sent.
    pub fn opens(&self) -> io::Result<()> {
        self.watch.mark_open()
    }

    /// Once it is surely gone from the screen.
    pub fn is_gone(&self) {
        self.watch.guard.is_open.store(false, Ordering::SeqCst);
        self.watch.end();
        self.watch.shown.switcher_is_gone();
        if let Some(folder) = &self.watch.guard.folder {
            saved::left_switcher(folder);
        }
    }
}

/// Notices when the app switcher is left and what the screen does after that.
#[derive(Clone, Default)]
pub struct Watch {
    guard: Arc<Guard>,
    seen: Arc<Mutex<Seen>>,
    home: Arc<Mutex<Option<Pressed>>>,
    shown: Shown,
}

/// The Home button last went down or up, or may have before this process connected.
#[derive(Clone, Copy)]
struct Pressed {
    /// When this was sent, or later, when an answer showed that it had arrived.
    at: Instant,
    has_arrived: bool,
}

#[derive(Default)]
struct Seen {
    is_on: bool,
    /// The last button or request that could leave it.
    last: Option<Left>,
    /// The one that did leave it, when the iPhone says so.
    left: Option<Left>,
}

#[derive(Clone)]
struct Left {
    at: Instant,
    changes: Option<Changes>,
    /// Whether the screen changed soon after. `None` until that is known.
    sign: Sign,
    /// The owner opened another app, and nobody saw how the screen changed.
    by_hand: bool,
}

type Sign = watch::Receiver<Option<bool>>;

impl Left {
    fn new(changes: Option<Changes>) -> Self {
        let at = Instant::now();
        let (tell, sign) = watch::channel(None);
        let mut heard = changes.clone();
        // Also when nobody asks. A change that comes much later could be anything,
        // such as a clock.
        tokio::spawn(async move {
            let new = |scene: &Scene| scene.changed.is_some_and(|changed| changed >= at);
            let has_changed = match &mut heard {
                Some(changes) => timeout_at(at + CHANGE, changes.wait_for(new)).await,
                None => return tell.send_replace(Some(false)),
            };
            let has_changed = has_changed.is_ok_and(|scene| scene.is_ok());
            tell.send_replace(Some(has_changed))
        });
        Self {
            at,
            changes,
            sign,
            by_hand: false,
        }
    }

    /// The end of the wait, as far as it is known now.
    fn until(&self) -> Instant {
        let last = self.changes.as_ref().and_then(|c| c.borrow().changed);
        match last.filter(|last| *last >= self.at) {
            Some(last) => (last + LEAVING).min(self.at + LONGEST),
            None if self.by_hand => self.at + LONGEST,
            None => self.at + LEAVING,
        }
    }
}

impl fmt::Debug for Watch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Watch")
    }
}

impl Watch {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn home(&self) -> MutexGuard<'_, Option<Pressed>> {
        self.home.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Before anything that presses the Home button, whoever pressed it last. Opening
    /// the app switcher on purpose is one such thing.
    pub async fn home_rested(&self) {
        let last = *self.home();
        if let Some(last) = last {
            sleep_until(last.at + HOME_APART).await;
        }
    }

    /// The iPhone answered something that it was asked after `pressed`.
    fn has_arrived(&self, pressed: Option<Pressed>) {
        if let (Some(home), Some(pressed)) = (&mut *self.home(), pressed)
            && home.at == pressed.at
            && !home.has_arrived
            && !pressed.has_arrived
        {
            *home = Pressed {
                at: Instant::now(),
                has_arrived: true,
            };
        }
    }

    /// Before an input that opens the app switcher.
    pub fn opens(&self) {
        *self.seen() = Seen::default();
    }

    /// A finger can open the same list as two Home presses. A later AX
    /// reading with missing traits cannot prove that the list went away.
    fn mark_open(&self) -> io::Result<()> {
        self.guard.is_open.store(true, Ordering::SeqCst);
        self.opens();
        self.guard
            .folder
            .as_deref()
            .map_or(Ok(()), saved::opens_switcher)
    }

    /// Before an input is sent while the app switcher may be open.
    pub fn begin(&self) {
        let mut seen = self.seen();
        seen.last = None;
        // Once something covers it, whatever comes next says nothing new.
        let covered = |left: &Left| *left.sign.borrow() == Some(true);
        seen.is_on = !seen.left.as_ref().is_some_and(covered);
    }

    /// After an input that left it, as far as the iPhone says.
    pub fn has_left(&self) {
        let mut seen = self.seen();
        if let Some(last) = seen.last.take() {
            seen.left = Some(last);
        }
    }

    /// The iPhone names another app than while it was open, so its owner opened
    /// that one by hand. When it did is not known, only that it is so now.
    pub fn was_left_by_hand(&self) {
        let mut seen = self.seen();
        if seen.left.is_none() {
            seen.left = Some(Left {
                by_hand: true,
                ..Left::new(None)
            });
        }
    }

    /// The app from before is named again. Its owner may be back in it, or in the
    /// app switcher.
    pub fn may_be_back(&self) {
        let mut seen = self.seen();
        seen.left = seen.left.take().filter(|left| !left.by_hand);
    }

    /// The screen can be watched from now on.
    fn hears(&self, changes: impl FnOnce() -> Option<Changes>) {
        if let Some(left) = &mut self.seen().left
            && left.changes.is_none()
        {
            left.changes = changes();
        }
    }

    /// Whether it had surely left the screen at this moment.
    fn has_left_before(&self, at: Instant) -> bool {
        let seen = self.seen();
        let left = seen.left.as_ref();
        left.is_some_and(|left| *left.sign.borrow() == Some(true) && at >= left.until())
    }

    /// Whether it is worth asking again if it is gone.
    pub fn is_leaving(&self) -> bool {
        self.seen().left.is_some()
    }

    /// Once nobody has to know any more.
    pub fn end(&self) {
        *self.seen() = Seen::default();
    }

    fn is_on(&self) -> bool {
        self.seen().is_on
    }

    fn leaves(&self, changes: Option<Changes>) {
        self.seen().last = Some(Left::new(changes));
    }

    /// Waits until the app switcher is surely gone: the screen has changed since it
    /// was left, some time has passed, and now it is still. An error means that it
    /// may still be there. On a screen that keeps moving, this can be asked again.
    /// The picture is not for anybody. It is only there because the control module
    /// counts it as the newest one.
    pub async fn gone(
        &self,
        control: &Control,
        front: &Front,
        keep_out: Vec<String>,
    ) -> Result<Option<Shot>, Reason> {
        let mut left = self.seen().left.clone().ok_or(Reason::AppSwitcher)?;
        let expect = match front {
            Front::App(id) => Expect::App(id.clone()),
            _ => Expect::Home,
        };
        // With apps to keep out of, the control module only takes a picture of a
        // screen that stays still.
        let batch = Batch {
            expect: Some(expect),
            keep_out,
            steps: vec![Step::Capture],
            ..Batch::default()
        };
        if left.by_hand {
            if left.changes.is_none() {
                // Taking one is also what starts to watch the screen.
                picture(control, batch.clone()).await?;
                left = self.seen().left.clone().ok_or(Reason::AppSwitcher)?;
            }
        } else {
            let sign = left.sign.wait_for(Option::is_some).await;
            if !sign.is_ok_and(|sign| *sign == Some(true)) {
                self.seen().left = None;
                return Err(Reason::AppSwitcher);
            }
        }
        // It can become later meanwhile.
        while left.until() > Instant::now() {
            sleep((left.until() - Instant::now()).min(NOTICE)).await;
        }
        picture(control, batch).await
    }
}

async fn picture(control: &Control, batch: Batch) -> Result<Option<Shot>, Reason> {
    let mut report = control.batch(batch).await;
    match report.stopped {
        None => Ok(report.done.pop().and_then(|step| step.capture)),
        Some(stopped) => Err(stopped.report.reason.unwrap_or(Reason::ScreenMoved)),
    }
}

/// Keeps the steps of a batch that press the Home button apart.
#[derive(Debug)]
pub struct Apart(pub Watch);

impl Apart {
    pub async fn before(watch: &Watch, step: &Step) {
        if matches!(step, Step::Go(Go::Home | Go::Recents)) {
            watch.home_rested().await;
        }
    }
}

impl Gate for Apart {
    fn before<'a>(
        &'a self,
        next: Next<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            Self::before(&self.0, next.action).await;
            Ok(())
        })
    }

    fn after(&self, _step: usize, _report: &Report) {}
}

/// A connection, or what opens one, that tells a [`Watch`] what it needs.
pub struct Watched<T> {
    inner: T,
    watch: Watch,
}

impl<T> Watched<T> {
    pub fn new(inner: T, watch: Watch) -> Self {
        Self { inner, watch }
    }
}

impl<C: Connect> Connect for Watched<C> {
    type Device = Watched<C::Device>;

    async fn connect(&mut self, say: Say<'_>) -> Result<Self::Device, Fault> {
        let inner = self.inner.connect(say).await?;
        self.watch.shown.is_unwatched();
        self.watch.shown.hears(None);
        // Another process may have pressed it right before.
        *self.watch.home() = Some(Pressed {
            at: Instant::now(),
            has_arrived: true,
        });
        Ok(Watched::new(inner, self.watch.clone()))
    }

    fn film(&self) -> Option<Film> {
        self.inner.film()
    }
}

impl<D: Device> Watched<D> {
    fn tree_call(&mut self, start: impl FnOnce(&mut D) -> TreeReading) -> TreeReading {
        let watch = self.watch.clone();
        let asked = watch.shown.asks();
        // Notes it when a change can go unnoticed.
        self.is_flickering();
        let reading = start(&mut self.inner);
        Box::pin(async move {
            let tree = reading.await?;
            if !asked.is_open && tree.is_app_list() {
                // Latch before any further await, even on an unattended
                // scan or if the caller leaves during the foreground check.
                let saved = watch.mark_open();
                if tree.has_ended {
                    watch.shown.saw_cover(Overlay::AppSwitcher, asked);
                    saved.map_err(|_| {
                        Unread::Refused(Reason::Refused(
                            "cannot remember that the app switcher is open".into(),
                        ))
                    })?;
                }
            } else if asked.is_open
                && let Some(surface) = tree.surface()
            {
                watch.shown.was_read(surface, tree.orientation, asked);
            }
            Ok(tree)
        })
    }

    fn front_call(&mut self, confirm: bool) -> Asking {
        let (watch, pressed) = (self.watch.clone(), *self.watch.home());
        let asked = self.watch.shown.asks();
        // Notes it when a change can go unnoticed.
        self.is_flickering();
        let asking = if confirm {
            self.inner.confirm_front()
        } else {
            self.inner.ask_front()
        };
        Box::pin(async move {
            let front = asking.await;
            if let Ok(front) = &front {
                watch.has_arrived(pressed);
                watch.shown.is_in_front(front, asked);
            }
            front
        })
    }
}

impl<D: Device> Device for Watched<D> {
    async fn launch(&mut self, app: &Launch) -> Result<(), Fault> {
        if self.watch.is_on() {
            // The screen can only be watched while the iPhone is ready for input.
            let changes = match self.inner.arm(Input::Touch).await {
                Ok(()) => self.inner.changes(),
                Err(_) => None,
            };
            if let Some(mut changes) = changes.clone() {
                let still = changes.wait_for(|scene| scene.is_still);
                let _ = timeout_at(Instant::now() + OPENS, still).await;
            }
            self.watch.leaves(changes);
        }
        self.watch.shown.sending();
        let result = self.inner.launch(app).await;
        self.watch.shown.sending();
        result
    }

    async fn button(&mut self, button: Button, down: bool) -> Result<(), Fault> {
        if button == Button::Home && down && self.watch.is_on() {
            let changes = self.inner.changes();
            self.watch.leaves(changes);
        }
        self.watch.shown.sending();
        if button == Button::Home && down {
            self.watch.shown.home_goes_down();
        }
        let result = self.inner.button(button, down).await;
        self.watch.shown.sending();
        if button == Button::Home {
            // Also after an error, because it may have arrived.
            *self.watch.home() = Some(Pressed {
                at: Instant::now(),
                has_arrived: false,
            });
        }
        result
    }

    fn ask_front(&mut self) -> Asking {
        self.front_call(false)
    }

    fn recent_front(&self, since: tokio::time::Instant) -> Option<crate::control::Front> {
        self.inner.recent_front(since)
    }

    async fn ask_lock(&mut self) -> Result<bool, Fault> {
        self.inner.ask_lock().await
    }

    fn confirm_front(&mut self) -> Asking {
        self.front_call(true)
    }

    async fn confirm_release(&mut self) -> Result<(), Fault> {
        // A reply proves connectivity only. It cannot establish which app arrived.
        self.inner.confirm_release().await
    }

    fn ask_power(&mut self) -> Powering {
        self.inner.ask_power()
    }

    fn read(&mut self) -> Reading {
        self.inner.read()
    }

    fn ask_orientation(&mut self, ready: tokio::sync::oneshot::Receiver<()>) -> Turning {
        let shown = self.watch.shown.clone();
        let asked = shown.asks();
        let answer = self.inner.ask_orientation(ready);
        Box::pin(async move {
            let way = answer.await?;
            shown.was_turned(way, asked);
            Some(way)
        })
    }

    async fn element_identifier(&mut self, handle: &[u8]) -> Option<String> {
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
        self.inner.capture().await
    }

    fn apps(&mut self) -> Listing {
        self.inner.apps()
    }

    fn home_names(&mut self) -> Naming {
        self.inner.home_names()
    }

    async fn arm(&mut self, input: Input) -> Result<(), Fault> {
        if input == Input::Keys {
            self.watch.shown.keyboard_changes();
        }
        self.inner.arm(input).await?;
        self.watch.hears(|| self.inner.changes());
        self.watch.shown.is_watched(self.inner.changes());
        self.watch.shown.hears(self.inner.fronts());
        Ok(())
    }

    async fn show(&mut self) -> Result<(), Fault> {
        let result = self.inner.show().await;
        if result.is_ok() {
            self.watch.shown.hears(self.inner.fronts());
        }
        self.watch.shown.keyboard_changes();
        self.watch.shown.is_watched(self.inner.changes());
        result
    }

    async fn release(&mut self) {
        self.watch.shown.is_unwatched();
        self.watch.shown.hears(None);
        self.inner.release().await;
        self.watch.shown.keyboard_changes();
    }

    async fn focus(&mut self, handle: &[u8]) -> Result<(), Fault> {
        self.inner.focus(handle).await
    }

    fn note(&mut self, what: String) {
        self.inner.note(what);
    }

    async fn unplug_keys(&mut self) -> bool {
        let is_gone = self.inner.unplug_keys().await;
        self.watch.shown.keyboard_changes();
        is_gone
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
        let is_flickering = self.inner.is_flickering();
        if is_flickering {
            self.watch.shown.flickers();
        }
        is_flickering
    }

    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        self.watch.shown.sending();
        let result = self.inner.touch(touch).await;
        self.watch.shown.sending();
        result
    }

    async fn key(&mut self, usage: u8, down: bool) -> Result<(), Fault> {
        self.watch.shown.sending();
        let result = self.inner.key(usage, down).await;
        self.watch.shown.sending();
        result
    }

    async fn keys(&mut self, down: &[u8]) -> Result<(), Fault> {
        self.watch.shown.sending();
        let result = self.inner.keys(down).await;
        self.watch.shown.sending();
        result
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

    async fn set_clipboard(&mut self, text: &str) -> Result<(), Fault> {
        self.inner.set_clipboard(text).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, Pace};

    /// It may have been on its way until then.
    #[tokio::test(start_paused = true)]
    async fn the_next_press_of_home_waits_from_when_the_last_one_surely_arrived() {
        let front = Duration::from_millis(400);
        let pace = Pace {
            front,
            ready: Duration::ZERO,
            touch: Duration::ZERO,
            launch: Duration::ZERO,
            picture: Duration::ZERO,
            change: Duration::ZERO,
            settle: Duration::ZERO,
        };
        let watch = Watch::default();
        let mut connect = Watched::new(Fake::at_pace(pace), watch.clone());
        let mut phone = connect.connect(&|_| {}).await.unwrap();
        let begin = Instant::now();
        // This one says nothing about what comes after it.
        let earlier = phone.ask_front();
        phone.button(Button::Home, true).await.unwrap();
        phone.button(Button::Home, false).await.unwrap();
        earlier.await.unwrap();
        assert_eq!(begin.elapsed(), front);
        watch.home_rested().await;
        assert_eq!(begin.elapsed(), HOME_APART);

        phone.button(Button::Home, false).await.unwrap();
        let begin = Instant::now();
        phone.ask_front().await.unwrap();
        // Later ones change nothing.
        phone.ask_front().await.unwrap();
        watch.home_rested().await;
        assert_eq!(begin.elapsed(), front + HOME_APART);
    }

    /// Nobody knows what the process before it did.
    #[tokio::test(start_paused = true)]
    async fn the_first_press_of_home_waits_after_every_new_connection() {
        let watch = Watch::default();
        let mut connect = Watched::new(Fake::default(), watch.clone());
        for _ in 0..2 {
            let _phone = connect.connect(&|_| {}).await.unwrap();
            let begin = Instant::now();
            watch.home_rested().await;
            assert_eq!(begin.elapsed(), HOME_APART);
            watch.home_rested().await;
            assert_eq!(begin.elapsed(), HOME_APART);
        }
    }
}
