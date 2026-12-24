//! Leaving the app switcher.
//!
//! While it is open, an iPhone goes on naming the app from before. It also names the
//! app that was opened from it before that one covers the screen. So a picture taken
//! at once could show the cards of protected apps.

use std::time::Duration;

use tokio::time::Instant;

use crate::control::{Batch, Control, Expect, Front, Reason, Shot, Step};

/// How long the app switcher may stay on the screen after something else counts as
/// in front. Not measured well yet.
const LEAVING: Duration = if cfg!(test) {
    Duration::from_millis(1500)
} else {
    Duration::from_secs(2)
};

/// Steps that end well only when the app switcher is surely gone: that much time has
/// passed since it was left, and then the screen stays still. The picture is not for
/// anybody.
pub fn wait(front: &Front, since: Instant, keep_out: Vec<String>) -> Batch {
    let expect = match front {
        Front::App(id) => Expect::App(id.clone()),
        _ => Expect::Home,
    };
    Batch {
        expect: Some(expect),
        keep_out,
        steps: vec![
            Step::Pause(LEAVING.saturating_sub(since.elapsed())),
            Step::Capture,
        ],
        ..Batch::default()
    }
}

/// Waits until it is gone. The picture is only there because the control module
/// counts it as the newest one.
pub async fn gone(
    control: &Control,
    front: &Front,
    since: Instant,
    keep_out: Vec<String>,
) -> Result<Option<Shot>, Reason> {
    let mut report = control.batch(wait(front, since, keep_out)).await;
    match report.stopped {
        None => Ok(report.done.pop().and_then(|step| step.capture)),
        Some(stopped) => Err(stopped.report.reason.unwrap_or(Reason::ScreenMoved)),
    }
}
