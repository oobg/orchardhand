//! Tells once when the iPhone cannot be reached any more, and once when it is back.
//! Somebody who does not see the screen would otherwise wait for nothing.

use std::fmt::Write as _;

use tokio::time::{Duration, Instant, sleep};

use super::greeting;
use crate::{
    cli::{
        cause::{Cause, by_line},
        setup::words::{Language, Line, Words},
        way::Way,
    },
    control::Link,
    notices::{Feed, Kind, Source},
};

/// A break that is over by then is not worth a word.
const SHORT: Duration = Duration::from_secs(10);
/// The same while the connection is still open, but nothing comes back. An iPhone that
/// sleeps may do that, and to say so again and again would be worse than to say it late.
/// Not measured with a real iPhone yet.
const ASLEEP: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum News {
    Lost(Cause),
    /// It answers, and waits for something that only the owner can do.
    Waits(Cause),
    Back,
}

#[derive(Default)]
struct Breaks {
    /// Before the first connection nothing can be lost.
    was_up: bool,
    /// Since when nothing comes back, with or without a connection.
    silent: Option<Instant>,
    /// Since when there is no connection.
    down: Option<Instant>,
    is_told: bool,
    /// Since when there is no connection, also while the iPhone answers.
    gone: Option<Instant>,
    /// It answers, but there is no connection for longer than a short break.
    is_held_up: bool,
    /// What the owner was asked to do.
    asked: Option<Cause>,
}

impl Breaks {
    fn see(&mut self, link: &Link, now: Instant) -> Option<News> {
        let cause = match link {
            Link::Up => {
                let was_told = self.is_told || self.asked.is_some();
                *self = Self {
                    was_up: true,
                    ..Self::default()
                };
                return was_told.then_some(News::Back);
            }
            Link::Preparing(what) => Cause::of(what),
            Link::Down { error, .. } => Cause::of(error),
            Link::Connecting | Link::Quiet => Cause::NoAnswer,
        };
        self.gone = match link {
            Link::Quiet => None,
            _ => self.gone.or(Some(now)),
        };
        let is_gone = self.gone.is_some_and(|at| now.duration_since(at) >= SHORT);
        self.is_held_up = self.was_up && !self.is_told && is_gone;
        if matches!(link, Link::Preparing(_)) || is_for_the_owner(cause) {
            // It answers, so it is not lost.
            (self.silent, self.down) = (None, None);
            if !is_for_the_owner(cause) || self.asked == Some(cause) {
                return None;
            }
            self.asked = Some(cause);
            return Some(News::Waits(cause));
        }
        if !self.was_up || self.is_told {
            return None;
        }
        let silent = *self.silent.get_or_insert(now);
        let down = match link {
            Link::Quiet => None,
            _ => Some(*self.down.get_or_insert(now)),
        };
        self.down = down;
        self.is_told = now.duration_since(silent) >= ASLEEP
            || down.is_some_and(|down| now.duration_since(down) >= SHORT);
        self.is_held_up &= !self.is_told;
        self.is_told.then_some(News::Lost(match cause {
            // That it broke is told already, and nothing answered since.
            Cause::Lost | Cause::Connecting => Cause::NoAnswer,
            cause => cause,
        }))
    }
}

/// Tells the feed what became of the connection, and whether it could tell at all.
fn note(breaks: &Breaks, news: Option<News>, feed: &Feed) {
    feed.is_lost(breaks.is_told);
    feed.is_held_up(breaks.is_held_up);
    if let Some(News::Lost(_)) = news {
        feed.tell(Kind::Lost);
    }
    // Before the first connection, after a loss, or while the iPhone lets nobody in, there is
    // none that could be lost.
    let is_there = breaks.was_up && !breaks.is_told && !breaks.is_held_up;
    feed.hears(Source::Link, is_there);
}

/// The same as [`follow`] without a word, for a process that nobody listens to.
pub(crate) async fn follow_quietly(link: impl Fn() -> Link, feed: Feed) {
    let mut breaks = Breaks::default();
    loop {
        let news = breaks.see(&link(), Instant::now());
        note(&breaks, news, &feed);
        sleep(LOOK).await;
    }
}

fn is_for_the_owner(cause: Cause) -> bool {
    matches!(
        cause,
        Cause::Locked | Cause::DeveloperMode | Cause::Asks | Cause::AsksLocation
    )
}

/// What to do. The reason comes before it, unless there are several possible ones: those
/// are long to hear, and the steps go through them anyway.
fn with_steps(line: Line, cause: Cause) -> Words {
    Words::of(line, |language| {
        let (means, next) = match language {
            Language::English => cause.without_message(),
            Language::Korean => cause.without_message_in_korean(),
        };
        let mut text = String::new();
        let _ = match next.starts_with("1. ") {
            true => write!(text, "\n{}", by_line(next)),
            false => write!(text, "{means} {next}"),
        };
        text
    })
}

/// Never ends. `link` is `None` before anyone connected. `way` is what Tailscale knows
/// about the iPhone.
pub(super) async fn follow<W: Future<Output = Way>>(
    link: impl Fn() -> Option<Link>,
    way: impl Fn() -> W,
    feed: Feed,
) {
    follow_with(link, way, feed, |words| greeting::say(&words)).await;
}

async fn follow_with<W: Future<Output = Way>>(
    link: impl Fn() -> Option<Link>,
    way: impl Fn() -> W,
    feed: Feed,
    say: impl Fn(Words),
) {
    let mut breaks = Breaks::default();
    loop {
        let link = link();
        let news = link
            .as_ref()
            .and_then(|link| breaks.see(link, Instant::now()));
        // A voice session cannot wait for the public warning or resume after a short break.
        feed.link_down(match link {
            Some(Link::Up) => false,
            Some(Link::Down { .. }) => true,
            Some(Link::Quiet) => breaks.is_told,
            _ => breaks.was_up,
        });
        note(&breaks, news, &feed);
        match news {
            Some(News::Lost(cause)) => {
                let cause = cause.with(&way().await);
                say(with_steps(Line::ConnectionLost, cause));
            }
            Some(News::Waits(cause)) => say(with_steps(Line::IphoneWaits, cause)),
            Some(News::Back) => say(Line::ConnectionBack.into()),
            None => {}
        }
        sleep(LOOK).await;
    }
}

#[cfg(test)]
mod tests {
    use std::{
        path::Path,
        sync::{Arc, Mutex},
    };

    use tokio::sync::broadcast;
    use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

    use super::*;
    use crate::{
        cli::way::Peer,
        notices::{HELD_UP, Waited},
    };

    struct Server {
        link: Arc<Mutex<Option<Link>>>,
        said: Arc<Mutex<Vec<Words>>>,
        notices: broadcast::Receiver<crate::notices::Notice>,
        _following: AbortOnDropHandle<()>,
    }

    impl Server {
        fn new(peer: Peer) -> Self {
            let link = Arc::new(Mutex::new(None));
            let said = Arc::new(Mutex::new(Vec::new()));
            let feed = Feed::new(Path::new("/nowhere"), CancellationToken::new());
            let notices = feed.listen();
            let (now, heard) = (link.clone(), said.clone());
            let following = tokio::spawn(follow_with(
                move || now.lock().unwrap().clone(),
                move || async move {
                    Way {
                        peer,
                        ..Way::default()
                    }
                },
                feed,
                move |words| heard.lock().unwrap().push(words),
            ));
            Self {
                link,
                said,
                notices,
                _following: AbortOnDropHandle::new(following),
            }
        }

        /// What is said while it stays so.
        async fn becomes(&self, link: Link, seconds: u64) -> Vec<Words> {
            *self.link.lock().unwrap() = Some(link);
            sleep(Duration::from_secs(seconds)).await;
            std::mem::take(&mut *self.said.lock().unwrap())
        }

        fn told(&mut self) -> usize {
            std::iter::from_fn(|| self.notices.try_recv().ok())
                .inspect(|notice| assert_eq!(notice.kind, Kind::Lost))
                .count()
        }
    }

    fn down(error: &str) -> Link {
        Link::Down {
            error: error.into(),
            failures: 1,
            retry_in: Duration::ZERO,
        }
    }

    const REFUSED: &str = "connecting to port 1: connection refused";
    const LOCKED: &str = "The iPhone is locked. Unlock it to continue.";
    const MOUNTING: &str = "Mounting Apple's developer disk image, needed after every restart...";

    fn lines(said: &[Words]) -> Vec<Line> {
        said.iter().map(|words| words.line).collect()
    }

    // A refusal and silence can each have several causes. Start with what is known.
    fn first_steps(lost: &[Words], english: &str, korean: &str) {
        assert_eq!(lines(lost), [Line::ConnectionLost]);
        for (language, reason, step) in [
            (
                Language::English,
                "The iPhone cannot be reached, and ohand keeps trying.",
                english,
            ),
            (
                Language::Korean,
                "아이폰과 통신할 수 없습니다. ohand가 계속 시도합니다.",
                korean,
            ),
        ] {
            let said = lost[0].told_in(language, "ohand");
            let mut lines = said.lines();
            assert_eq!(lines.next().unwrap().trim_end(), reason);
            assert_eq!(lines.next(), Some(step));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn even_a_short_break_changes_the_link_generation() {
        let feed = Feed::new(Path::new("/nowhere"), CancellationToken::new());
        let link = Arc::new(Mutex::new(Some(Link::Up)));
        let current = link.clone();
        let _following = AbortOnDropHandle::new(tokio::spawn(follow_with(
            move || current.lock().unwrap().clone(),
            || async { Way::default() },
            feed.clone(),
            |_| panic!("no public warning for a short break"),
        )));
        sleep(LOOK * 2).await;
        let first = feed.link_generation().unwrap();
        *link.lock().unwrap() = Some(down(REFUSED));
        sleep(LOOK * 2).await;
        assert!(feed.link_generation().is_none());
        *link.lock().unwrap() = Some(Link::Up);
        sleep(LOOK * 2).await;
        assert_ne!(feed.link_generation().unwrap(), first);
    }

    #[tokio::test(start_paused = true)]
    async fn says_a_long_break_once_and_its_end_once() {
        let mut server = Server::new(Peer::Unknown);
        // It was never there.
        assert_eq!(server.becomes(down(REFUSED), 60).await, []);
        assert_eq!(server.becomes(Link::Up, 60).await, []);
        // Back in time, also when it comes and goes.
        for _ in 0..3 {
            assert_eq!(server.becomes(down(REFUSED), 8).await, []);
            assert_eq!(server.becomes(Link::Up, 1).await, []);
        }
        assert_eq!(server.becomes(Link::Connecting, 8).await, []);
        assert_eq!(server.told(), 0);
        let lost = server.becomes(down(REFUSED), 8).await;
        first_steps(&lost, "1. Unlock the iPhone.", "1. 아이폰의 잠금을 푸세요.");
        assert_eq!(server.told(), 1);
        assert_eq!(server.becomes(Link::Connecting, 600).await, []);
        let back = server.becomes(Link::Up, 600).await;
        assert_eq!(lines(&back), [Line::ConnectionBack]);
        assert_eq!(
            back[0].told_in(Language::English, "ohand"),
            "The iPhone is responding again. Before repeating an action, check whether it worked."
        );
        assert_eq!(
            back[0].told_in(Language::Korean, "ohand"),
            "아이폰이 다시 응답합니다. 같은 작업을 반복하기 전에 결과를 확인하세요."
        );
        assert_eq!(server.told(), 0, "only the loss is an event");
    }

    #[tokio::test(start_paused = true)]
    async fn an_iphone_that_may_sleep_gets_a_minute() {
        let mut server = Server::new(Peer::Unknown);
        assert_eq!(server.becomes(Link::Up, 1).await, []);
        assert_eq!(server.becomes(Link::Quiet, 58).await, []);
        assert_eq!(server.becomes(Link::Up, 1).await, []);
        // Without a connection it is no longer only asleep.
        assert_eq!(server.becomes(Link::Quiet, 40).await, []);
        assert_eq!(server.becomes(down(REFUSED), 8).await, []);
        assert_eq!(server.becomes(down(REFUSED), 4).await.len(), 1);
        assert_eq!(server.becomes(Link::Up, 1).await.len(), 1);
        assert_eq!(server.becomes(Link::Quiet, 58).await, []);
        let quiet = server.becomes(Link::Quiet, 4).await;
        first_steps(
            &quiet,
            "1. Press the side button of the iPhone briefly once and unlock it.",
            "1. 아이폰의 옆 버튼을 짧게 한 번 눌러 깨우고 잠금을 푸세요.",
        );
        assert_eq!(server.told(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_restart_only_the_owner_is_asked_to_unlock() {
        let mut server = Server::new(Peer::Unknown);
        assert_eq!(server.becomes(Link::Up, 1).await, []);
        assert_eq!(server.becomes(down(REFUSED), 5).await, []);
        let asked = server.becomes(Link::Preparing(LOCKED.into()), 300).await;
        assert_eq!(lines(&asked), [Line::IphoneWaits]);
        for (language, first) in [
            (Language::English, "The iPhone is locked. Unlock the iPhone"),
            (
                Language::Korean,
                "아이폰이 잠겨 있습니다. 아이폰의 잠금을 직접 푸세요.",
            ),
        ] {
            let said = asked[0].told_in(language, "ohand");
            assert!(said.contains(first), "{said}");
        }
        assert_eq!(server.becomes(down("it stayed locked"), 300).await, []);
        let preparing = Link::Preparing(MOUNTING.into());
        assert_eq!(server.becomes(preparing.clone(), 300).await, []);
        let back = server.becomes(Link::Up, 60).await;
        assert_eq!(lines(&back), [Line::ConnectionBack]);
        // Nothing to do, and nothing to say.
        assert_eq!(server.becomes(preparing, 300).await, []);
        assert_eq!(server.becomes(Link::Up, 60).await, []);
        assert_eq!(server.told(), 0);
    }

    /// It is not lost, but whoever waits hears at once that nobody can tell.
    #[tokio::test(start_paused = true)]
    async fn a_locked_iphone_that_lets_nobody_in_ends_the_wait() {
        let store = crate::serve::state::temporary();
        let link = Arc::new(Mutex::new(Link::Up));
        let feed = Feed::new(store.dir(), CancellationToken::new()).with_the_connection();
        let now = link.clone();
        let link_now = move || now.lock().unwrap().clone();
        let following = follow_quietly(link_now, feed.clone());
        let _following = AbortOnDropHandle::new(tokio::spawn(following));
        sleep(Duration::from_secs(1)).await;
        for broken in [down("it stayed locked"), Link::Preparing(LOCKED.into())] {
            let began = Instant::now();
            let (told, ()) = tokio::join!(feed.wait(Kind::Lost, Duration::from_secs(300)), async {
                *link.lock().unwrap() = broken
            });
            assert_eq!(told, Waited::Unknown(HELD_UP));
            let after = began.elapsed();
            assert!(after >= SHORT && after < 2 * SHORT, "{after:?}");
            assert!(!feed.may_be_lost());
            let told = feed.wait(Kind::Lost, Duration::from_secs(300)).await;
            assert_eq!(told, Waited::Unknown(HELD_UP));
            *link.lock().unwrap() = Link::Up;
            sleep(Duration::from_secs(1)).await;
            assert!(feed.may_be_lost());
            let told = feed.wait(Kind::Lost, Duration::from_secs(2)).await;
            assert_eq!(told, Waited::TimedOut);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn says_what_helps_against_this_reason() {
        for (peer, error, cause) in [
            (Peer::Unknown, REFUSED, Cause::Refused),
            (Peer::Offline, "it timed out", Cause::Offline),
            (Peer::Unknown, "the connection was lost", Cause::NoAnswer),
            (
                Peer::Unknown,
                "Tailscale is not running here",
                Cause::NoTailscale,
            ),
            (Peer::Unknown, "something new", Cause::Unknown),
        ] {
            let server = Server::new(peer);
            server.becomes(Link::Up, 1).await;
            let lost = server.becomes(down(error), 20).await;
            assert_eq!(lines(&lost), [Line::ConnectionLost]);
            let english = lost[0].told_in(Language::English, "ohand");
            let korean = lost[0].told_in(Language::Korean, "ohand");
            let next = (
                cause.without_message().1,
                cause.without_message_in_korean().1,
            );
            assert!(english.contains(&by_line(next.0)), "{error}: {english}");
            assert!(korean.contains(&by_line(next.1)), "{error}: {korean}");
        }
    }
}
