//! Tells once when the iPhone cannot be reached any more, and once when it is back.
//! Somebody who does not see the screen would otherwise wait for nothing.

use tokio::time::{Duration, Instant, sleep};

use super::greeting;
use crate::{
    cli::setup::words::Line,
    control::Link,
    notices::{Feed, Kind},
};

/// A break that is over by then is not worth a word.
const SHORT: Duration = Duration::from_secs(10);
const LOOK: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum News {
    Lost,
    Back,
}

#[derive(Default)]
struct Breaks {
    /// Before the first connection nothing can be lost.
    was_up: bool,
    since: Option<Instant>,
    is_told: bool,
}

impl Breaks {
    fn see(&mut self, is_up: bool, now: Instant) -> Option<News> {
        if is_up {
            self.was_up = true;
            self.since = None;
            return std::mem::take(&mut self.is_told).then_some(News::Back);
        }
        if !self.was_up || self.is_told {
            return None;
        }
        let since = *self.since.get_or_insert(now);
        self.is_told = now.duration_since(since) >= SHORT;
        self.is_told.then_some(News::Lost)
    }
}

/// Never ends. `link` is `None` before anyone connected.
pub(super) async fn follow(link: impl Fn() -> Option<Link>, feed: Feed) {
    follow_with(link, feed, |line| greeting::say(&line.into())).await;
}

async fn follow_with(link: impl Fn() -> Option<Link>, feed: Feed, say: impl Fn(Line)) {
    let mut breaks = Breaks::default();
    loop {
        // One that stopped answering is still open, but nothing gets through.
        match breaks.see(link() == Some(Link::Up), Instant::now()) {
            Some(News::Lost) => {
                feed.tell(Kind::Lost);
                say(Line::ConnectionLost);
            }
            Some(News::Back) => say(Line::ConnectionBack),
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

    use tokio_util::sync::CancellationToken;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn says_a_long_break_once_and_its_end_once() {
        let link = Arc::new(Mutex::new(None));
        let said = Arc::new(Mutex::new(Vec::new()));
        let feed = Feed::new(Path::new("/nowhere"), CancellationToken::new());
        let mut notices = feed.listen();
        let (now, heard) = (link.clone(), said.clone());
        let _following = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(follow_with(
            move || now.lock().unwrap().clone(),
            feed,
            move |line| heard.lock().unwrap().push(line),
        )));
        let becomes = async |to: Link, seconds| {
            *link.lock().unwrap() = Some(to);
            sleep(Duration::from_secs(seconds)).await;
            std::mem::take(&mut *said.lock().unwrap())
        };
        let down = || Link::Down {
            error: "gone".into(),
            failures: 1,
            retry_in: Duration::ZERO,
        };
        // It was never there.
        assert_eq!(becomes(down(), 60).await, []);
        assert_eq!(becomes(Link::Up, 60).await, []);
        // Back in time, also when it comes and goes.
        for _ in 0..3 {
            assert_eq!(becomes(Link::Quiet, 8).await, []);
            assert_eq!(becomes(Link::Up, 1).await, []);
        }
        assert!(notices.try_recv().is_err());
        assert_eq!(becomes(Link::Quiet, 8).await, []);
        assert_eq!(becomes(down(), 8).await, [Line::ConnectionLost]);
        assert_eq!(notices.try_recv().unwrap().kind, Kind::Lost);
        assert_eq!(becomes(Link::Connecting, 600).await, []);
        assert_eq!(becomes(Link::Up, 600).await, [Line::ConnectionBack]);
        assert!(notices.try_recv().is_err(), "only the loss is an event");
    }
}
