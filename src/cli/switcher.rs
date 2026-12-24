//! Leaving the app switcher.
//!
//! While it is open, an iPhone goes on naming the app from before. It also names the
//! app that was opened from it before that one covers the screen. So a picture taken
//! at once could show the cards of protected apps, and a touch could hit one.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use tokio::time::{Instant, timeout_at};

use crate::control::{
    App, Asking, Batch, Button, Changes, Connect, Control, Device, Expect, Fault, Front, Input,
    Launch, Reading, Reason, Say, Shot, Step, Touch,
};

/// How long the app switcher may stay on the screen after something else counts as
/// in front. Not measured well yet.
const LEAVING: Duration = Duration::from_millis(if cfg!(test) { 1500 } else { 2000 });
/// How long to wait for the screen to change after that.
const CHANGE: Duration = Duration::from_millis(if cfg!(test) { 1500 } else { 5000 });
/// How long the app switcher may take to open. Only a still screen shows when it
/// changes.
const OPENS: Duration = Duration::from_secs(1);

/// Notices when the app switcher is left and what the screen does after that.
#[derive(Clone, Default)]
pub struct Watch(Arc<Mutex<Seen>>);

#[derive(Default)]
struct Seen {
    may_be_open: bool,
    /// When the last button or request went out that could leave it, and how to
    /// hear about the screen since.
    left: Option<(Instant, Option<Changes>)>,
}

impl Watch {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Before an input is sent while the app switcher may be open.
    pub fn begin(&self) {
        *self.seen() = Seen {
            may_be_open: true,
            left: None,
        };
    }

    /// Once nobody has to know any more.
    pub fn end(&self) {
        *self.seen() = Seen::default();
    }

    fn is_on(&self) -> bool {
        self.seen().may_be_open
    }

    fn leaves(&self, changes: Option<Changes>) {
        self.seen().left = Some((Instant::now(), changes));
    }

    /// Waits until the app switcher is surely gone: the screen has changed since it
    /// was left, some time has passed, and now it is still. An error means that it
    /// may still be there. The picture is not for anybody. It is only there because
    /// the control module counts it as the newest one.
    pub async fn gone(
        &self,
        control: &Control,
        front: &Front,
        keep_out: Vec<String>,
    ) -> Result<Option<Shot>, Reason> {
        let left = self.seen().left.take();
        let (since, changes) = left.ok_or(Reason::AppSwitcher)?;
        let mut changes = changes.ok_or(Reason::AppSwitcher)?;
        let changed = changes.wait_for(|scene| scene.changed.is_some_and(|at| at >= since));
        let changed = timeout_at(since + CHANGE, changed).await;
        if !changed.is_ok_and(|scene| scene.is_ok()) {
            return Err(Reason::AppSwitcher);
        }
        let expect = match front {
            Front::App(id) => Expect::App(id.clone()),
            _ => Expect::Home,
        };
        // With apps to keep out of, the control module only takes a picture of a
        // screen that stays still.
        let batch = Batch {
            expect: Some(expect),
            keep_out,
            steps: vec![
                Step::Pause(LEAVING.saturating_sub(since.elapsed())),
                Step::Capture,
            ],
            ..Batch::default()
        };
        let mut report = control.batch(batch).await;
        match report.stopped {
            None => Ok(report.done.pop().and_then(|step| step.capture)),
            Some(stopped) => Err(stopped.report.reason.unwrap_or(Reason::ScreenMoved)),
        }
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
        self.inner.arm(input).await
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

    async fn keys(&mut self, down: &[u8]) -> Result<(), Fault> {
        self.inner.keys(down).await
    }

    fn has_emoji_keyboard(&self) -> bool {
        self.inner.has_emoji_keyboard()
    }

    async fn set_clipboard(&mut self, text: &str) -> Result<(), Fault> {
        self.inner.set_clipboard(text).await
    }
}
