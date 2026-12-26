//! Tells `ohand events` that a command waits for the owner's answer in a terminal.
//!
//! Only that, and no more: not what is asked, not about which app, not how it ended. So
//! nobody can take it for an answer. It goes to no hook and to no agent of `ohand serve`.
//!
//! The command holds a lock on an empty file. The system lets go of it however the command
//! ends, and it needs neither a connection to the iPhone nor another process.

use std::{fs, path::Path, time::Duration};

use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::time::sleep;

use super::saved;
use crate::phone::Result;

const FILE: &str = "question.lock";
/// How often to look whether there is a question.
const LOOK: Duration = Duration::from_millis(300);
/// How soon to try again after somebody only looked at that moment.
const AGAIN: Duration = Duration::from_millis(20);
/// The type of the event.
pub(super) const ASKED: &str = "question.asked";

/// Waits for this answer and lets `ohand events` know meanwhile. That can never hold up
/// the question, nor fail.
pub async fn waiting<T>(dir: &Path, answer: impl Future<Output = T>) -> T {
    let telling = async {
        let _asked = Asked::tell(dir).await;
        std::future::pending().await
    };
    tokio::select! {
        biased;
        answer = answer => answer,
        never = telling => never,
    }
}

/// There is a question until this is dropped.
struct Asked(fs::File);

impl Asked {
    async fn tell(dir: &Path) -> Option<Self> {
        let file = saved::open_lock(dir, FILE).ok()?;
        loop {
            // Several commands can ask at once.
            match file.try_lock_shared() {
                Ok(()) => return Some(Self(file)),
                Err(fs::TryLockError::WouldBlock) => sleep(AGAIN).await,
                Err(fs::TryLockError::Error(_)) => return None,
            }
        }
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        // A program that starts at this moment can have the file open too.
        let _ = self.0.unlock();
    }
}

fn is_asked(dir: &Path) -> bool {
    let Ok(file) = fs::File::open(dir.join(FILE)) else {
        return false;
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(fs::TryLockError::WouldBlock) => true,
        Err(fs::TryLockError::Error(_)) => false,
    }
}

/// Calls `each` whenever there is a question after there was none, also for one that is
/// there already. Only ends when `each` fails.
pub async fn follow(dir: &Path, mut each: impl FnMut(&Value) -> Result<()>) -> Result<()> {
    let mut was_asked = false;
    loop {
        let is_asked = is_asked(dir);
        if is_asked && !was_asked {
            let at = OffsetDateTime::now_utc().format(&Rfc3339);
            each(&json!({"v": 1, "at": at.unwrap_or_default(), "type": ASKED}))?;
        }
        was_asked = is_asked;
        sleep(LOOK).await;
    }
}

#[cfg(test)]
mod tests {
    use tokio::{sync::oneshot, time::timeout};

    use super::*;

    #[tokio::test]
    async fn is_there_only_while_somebody_waits() {
        let dir = std::env::temp_dir().join(format!("ohand-question-{}", uuid::Uuid::new_v4()));
        // Without a folder it still asks.
        assert_eq!(waiting(&dir.join("none"), async { 7 }).await, 7);
        assert!(!is_asked(&dir));
        fs::create_dir(&dir).unwrap();

        let ask = || {
            let (answer, answered) = oneshot::channel::<()>();
            let dir = dir.clone();
            let asking = tokio::spawn(async move { waiting(&dir, answered).await });
            (answer, asking)
        };
        let becomes = async |wanted: bool| {
            let until = async {
                while is_asked(&dir) != wanted {
                    sleep(AGAIN).await;
                }
            };
            timeout(Duration::from_secs(10), until).await.unwrap();
        };
        let ((first, one), (second, two)) = (ask(), ask());
        becomes(true).await;
        first.send(()).unwrap();
        one.await.unwrap().unwrap();
        // The other one still waits.
        becomes(true).await;
        second.send(()).unwrap();
        two.await.unwrap().unwrap();
        becomes(false).await;

        // Whoever leaves the question ends it too.
        let (_answer, left) = ask();
        becomes(true).await;
        left.abort();
        becomes(false).await;
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn is_told_once_and_says_nothing_else() {
        let dir = std::env::temp_dir().join(format!("ohand-question-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let mut told = Vec::new();
        let following = follow(&dir, |event| {
            told.push(event.clone());
            Ok(())
        });
        let long = sleep(LOOK * 5);
        tokio::select! {
            _ = following => unreachable!(),
            () = waiting(&dir, long) => {}
        }
        assert_eq!(told.len(), 1, "{told:?}");
        let fields: Vec<_> = told[0].as_object().unwrap().keys().collect();
        assert_eq!(fields.len(), 3, "{fields:?}");
        assert_eq!(
            (&told[0]["v"], &told[0]["type"]),
            (&json!(1), &json!(ASKED))
        );
        assert_eq!(fs::read(dir.join(FILE)).unwrap(), b"");
        fs::remove_dir_all(dir).unwrap();
    }
}
