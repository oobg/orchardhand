//! Leaving the app switcher.
//!
//! While it is open, an iPhone goes on naming the app from before. It also names the
//! app that was opened from it before that one covers the screen. So a picture taken
//! at once could show the cards of protected apps, and a touch could hit one.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use tokio::time::{Instant, sleep_until, timeout_at};

use crate::control::{
    App, Asking, Batch, Button, Changes, Connect, Control, Device, Expect, Fault, Front, Input,
    Launch, Reading, Reason, Say, Scene, Shot, Step, Touch,
};

/// How long the app switcher may stay on the screen after something else counts as
/// in front. Not measured well yet.
const LEAVING: Duration = Duration::from_millis(if cfg!(test) { 1500 } else { 2000 });
/// How long to wait for the screen to change after that.
const CHANGE: Duration = Duration::from_millis(if cfg!(test) { 1500 } else { 5000 });
/// Something small can move before the app covers the screen, such as a banner. So
/// the time begins again with every change, but not longer than this.
const LONGEST: Duration = Duration::from_millis(if cfg!(test) { 3000 } else { 5000 });
/// How long the app switcher may take to open. Only a still screen shows when it
/// changes.
const OPENS: Duration = Duration::from_secs(1);

/// Notices when the app switcher is left and what the screen does after that.
#[derive(Clone, Default)]
pub struct Watch(Arc<Mutex<Seen>>);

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
    /// Whether the screen has changed since.
    changed: bool,
}

impl Left {
    fn has_changed(&self) -> bool {
        let since = |scene: &Scene| scene.changed.is_some_and(|at| at >= self.at);
        self.changed || self.changes.as_ref().is_some_and(|c| since(&c.borrow()))
    }
}

impl Watch {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Before an input that opens the app switcher.
    pub fn opens(&self) {
        *self.seen() = Seen::default();
    }

    /// Before an input is sent while the app switcher may be open.
    pub fn begin(&self) {
        let mut seen = self.seen();
        seen.last = None;
        // Once something covers it, whatever comes next says nothing new.
        seen.is_on = !seen.left.as_ref().is_some_and(Left::has_changed);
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
                at: Instant::now(),
                changes: None,
                changed: true,
            });
        }
    }

    /// The screen can be watched from now on.
    fn hears(&self, changes: impl FnOnce() -> Option<Changes>) {
        if let Some(left) = &mut self.seen().left
            && left.changes.is_none()
        {
            left.changes = changes();
        }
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
        self.seen().last = Some(Left {
            at: Instant::now(),
            changes,
            changed: false,
        });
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
        let left = self.seen().left.clone().ok_or(Reason::AppSwitcher)?;
        let since = left.at;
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
        let mut changes = left.changes;
        if left.changed && changes.is_none() {
            // Taking one is also what starts to watch the screen.
            picture(control, batch.clone()).await?;
            changes = self.seen().left.as_ref().and_then(|l| l.changes.clone());
        }
        if !left.changed {
            let has_changed = match &mut changes {
                Some(changes) => {
                    let new = |scene: &Scene| scene.changed.is_some_and(|at| at >= since);
                    let changed = timeout_at(since + CHANGE, changes.wait_for(new)).await;
                    changed.is_ok_and(|scene| scene.is_ok())
                }
                None => false,
            };
            // Without the sign, a later change could be anything.
            let mut seen = self.seen();
            seen.left = seen.left.take().filter(|_| has_changed);
            let left = seen.left.as_mut().ok_or(Reason::AppSwitcher)?;
            left.changed = true;
        }
        loop {
            let last = changes.as_ref().and_then(|c| c.borrow().changed);
            let last = last.map_or(since, |at| at.max(since));
            let until = (last + LEAVING).min(since + LONGEST);
            if until <= Instant::now() {
                break;
            }
            sleep_until(until).await;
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
        Ok(Watched::new(inner, self.watch.clone()))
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
        self.inner.launch(app).await
    }

    async fn button(&mut self, button: Button, down: bool) -> Result<(), Fault> {
        if button == Button::Home && down && self.watch.is_on() {
            let changes = self.inner.changes();
            self.watch.leaves(changes);
        }
        self.inner.button(button, down).await
    }

    fn ask_front(&mut self) -> Asking {
        self.inner.ask_front()
    }

    fn read(&mut self) -> Reading {
        self.inner.read()
    }

    async fn capture(&mut self) -> Result<Vec<u8>, Fault> {
        self.inner.capture().await
    }

    async fn apps(&mut self) -> Result<Vec<App>, Fault> {
        self.inner.apps().await
    }

    async fn arm(&mut self, input: Input) -> Result<(), Fault> {
        self.inner.arm(input).await?;
        self.watch.hears(|| self.inner.changes());
        Ok(())
    }

    async fn release(&mut self) {
        self.inner.release().await;
    }

    fn changes(&mut self) -> Option<Changes> {
        self.inner.changes()
    }

    async fn touch(&mut self, touch: Touch) -> Result<(), Fault> {
        self.inner.touch(touch).await
    }

    async fn key(&mut self, usage: u8, down: bool) -> Result<(), Fault> {
        self.inner.key(usage, down).await
    }

    async fn set_clipboard(&mut self, text: &str) -> Result<(), Fault> {
        self.inner.set_clipboard(text).await
    }
}
