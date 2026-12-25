//! While `ohand setup` talks with the owner, the server in the same process does not.
//! What the owner has to hear anyway is then said by the setup, in its words and in the
//! owner's language.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::cli::setup::words::{Line, Words};

type Say = Box<dyn Fn(&Words) + Send>;

struct Voice {
    say: Say,
    /// What someone else could make it say again and again.
    told: Vec<Line>,
}

static VOICE: Mutex<Option<Voice>> = Mutex::new(None);

fn voice() -> MutexGuard<'static, Option<Voice>> {
    VOICE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn is_quiet() -> bool {
    voice().is_some()
}

/// From now on `say` says only what matters.
pub(crate) fn through(say: impl Fn(&Words) + Send + 'static) {
    *voice() = Some(Voice {
        say: Box::new(say),
        told: Vec::new(),
    });
}

/// From now on the server talks by itself again.
pub(crate) fn no_more() {
    *voice() = None;
}

/// Says `words` in the setup. Without one, `otherwise` says it.
pub(crate) fn warn(words: impl Into<Words>, otherwise: impl FnOnce()) {
    if let Some(voice) = &*voice() {
        return (voice.say)(&words.into());
    }
    otherwise();
}

/// The same, but the setup says each line only once, with the first detail.
pub(crate) fn warn_once(words: impl Into<Words>, otherwise: impl FnOnce()) {
    if let Some(voice) = &mut *voice() {
        let words = words.into();
        if !voice.told.contains(&words.line) {
            voice.told.push(words.line);
            (voice.say)(&words);
        }
        return;
    }
    otherwise();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// The only test that turns it on, because it is there once for the whole process.
    #[tokio::test]
    async fn the_setup_says_what_matters_and_nothing_else() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let all = heard.clone();
        warn(Line::Reused, || all.lock().unwrap().push("server".into()));
        assert_eq!(*heard.lock().unwrap(), ["server"]);

        let all = heard.clone();
        through(move |words| all.lock().unwrap().push(format!("{:?}", words.line)));
        assert!(is_quiet());
        for _ in 0..2 {
            warn_once(Line::RefusedAway, || panic!("the setup says it"));
        }
        crate::serve::tests::invite::a_used_invitation_comes_back().await;
        crate::hooks::tests::hooks_fail_twice().await;
        // It comes a little later, with the name of the device.
        let used = format!("{:?}", Line::InvitationUsed);
        wait_while!(!heard.lock().unwrap().contains(&used));
        no_more();
        assert!(!is_quiet());

        let heard = heard.lock().unwrap();
        let count = |line: Line| heard.iter().filter(|h| **h == format!("{line:?}")).count();
        assert_eq!(count(Line::RefusedAway), 1, "{heard:?}");
        assert!(count(Line::Reused) >= 1, "{heard:?}");
        assert!(count(Line::InvitationUsed) >= 1, "{heard:?}");
        assert_eq!(count(Line::HookFailed), 1, "{heard:?}");
    }
}
