//! Waits until one element on the screen changes. It only looks, and each look is a request
//! of its own, so others use the iPhone in between.

use std::time::Duration;

use serde::Serialize;
use tokio::{
    sync::watch,
    time::{Instant, sleep_until, timeout_at},
};

use super::{
    answer::{Glance, GuideSwitch, Why},
    reason::Code,
};

/// The iPhone gets slow when its screen is read often, so the pauses grow.
const FIRST: Duration = Duration::from_secs(2);
const LONGEST: Duration = Duration::from_secs(120);
/// Somebody who was asked to change something does it soon and then waits for the answer.
/// So at first the pauses stay short.
const SOON: Duration = Duration::from_secs(5 * 60);
const LONGEST_SOON: Duration = Duration::from_secs(10);
/// News from the iPhone ends a pause early, but not before this part of it. A screen can
/// move all the time.
const PART: u32 = 2;
const SHORTEST: Duration = Duration::from_secs(1);
/// A last look may take this much longer than the wait.
const LAST_LOOK: Duration = Duration::from_secs(10);
/// So many looks in a row may tell nothing.
const MOST_UNSURE: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// It says something else, or what was waited for.
    Changed,
    /// It said what was waited for from the start.
    Already,
    TimedOut,
    /// It is not on the screen any more, or it is not clear which one it is.
    Left,
    /// Something else ended the wait.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Waited {
    pub outcome: End,
    pub reason: Option<Why>,
}

impl Waited {
    fn new(outcome: End) -> Self {
        let reason = None;
        Self { outcome, reason }
    }

    pub fn stopped(why: Why) -> Self {
        Self {
            outcome: End::Stopped,
            reason: Some(why),
        }
    }

    fn left(why: Why) -> Self {
        Self {
            outcome: End::Left,
            reason: Some(why),
        }
    }

    pub fn exit_code(&self) -> u8 {
        match self.outcome {
            End::Changed | End::Already => 0,
            End::Stopped => 1,
            End::Left => 4,
            End::TimedOut => 6,
        }
    }
}

/// A guided step needs two observations within its deadline. Never take a last
/// look after it, and never carry a missing or uncertain observation forward.
pub async fn until_switched<F>(
    target: bool,
    until: Instant,
    mut look: impl FnMut(Option<Box<GuideSwitch>>) -> F,
    mut ready: Option<impl Future<Output = Result<(), Why>>>,
) -> Waited
where
    F: Future<Output = Result<Box<GuideSwitch>, Why>>,
{
    let mut first: Option<Box<GuideSwitch>> = None;
    let needs_focus = ready.is_some();
    let mut confirming = false;
    let mut pause = FIRST;
    while Instant::now() < until {
        // Only the second look includes a focus request, bound to the first.
        let focus = first.as_ref().filter(|_| ready.is_some()).cloned();
        let seen = timeout_at(until, look(focus)).await;
        // A ready future can win even when the timeout has elapsed.
        let Some(seen) = seen.ok().filter(|_| Instant::now() < until) else {
            return Waited {
                outcome: End::TimedOut,
                reason: Some(Why::new(
                    Code::Timeout,
                    "the reading did not arrive in time",
                )),
            };
        };
        let now = match seen {
            Ok(now) => now,
            Err(why)
                if why.code == Code::AppChanged.as_str()
                    || (first.is_some() && why.code == Code::NotFound.as_str()) =>
            {
                return Waited::left(why);
            }
            Err(why) => return Waited::stopped(why),
        };
        if let Some(before) = &first {
            if before.grant != now.grant {
                return Waited::stopped(Why::new(Code::Protected, "Settings guide access changed"));
            }
            if before.row != now.row
                || before.frame != now.frame
                || (needs_focus && before.focus_mark != now.focus_mark)
            {
                return Waited::left(Why::new(
                    Code::NotFound,
                    "the same switch is no longer in place",
                ));
            }
            // A change during delivery may predate the cue. Do not count it.
            if (ready.is_some() || confirming) && now.on == target {
                return Waited {
                    outcome: End::Already,
                    reason: Some(Why::new(
                        Code::ScreenChanged,
                        "the goal was observed during confirmation. Leave it as it is.",
                    )),
                };
            }
            if let Some(signal) = ready.take() {
                match timeout_at(until, signal).await {
                    Ok(Ok(())) => {
                        confirming = true;
                        continue;
                    }
                    Ok(Err(why)) => return Waited::stopped(why),
                    Err(_) => return Waited::new(End::TimedOut),
                }
            }
            confirming = false;
            if now.on == target {
                return Waited::new(End::Changed);
            }
        } else if now.on == target {
            return Waited::new(End::Already);
        } else {
            if needs_focus && now.focus_mark.is_none() {
                return Waited::stopped(Why::new(Code::NotFound, "cannot track this switch"));
            }
            first = Some(now);
            if ready.is_some() {
                continue;
            }
        }
        sleep_until((Instant::now() + pause).min(until)).await;
        pause = (pause * 3 / 2).min(LONGEST_SOON);
    }
    Waited::new(End::TimedOut)
}

/// What a look without an answer means.
enum Missed {
    /// It is not there. A screen that is being drawn can say so too.
    Gone,
    /// The next look may tell.
    Unsure,
    Ends,
}

impl Missed {
    fn of(why: &Why) -> Self {
        let is = |codes: &[Code]| codes.iter().any(|code| code.as_str() == why.code);
        if is(&[Code::NotFound, Code::Ambiguous, Code::Covered]) {
            Self::Gone
        } else if is(&[Code::AppChanged, Code::Incomplete, Code::Busy, Code::NoData]) {
            Self::Unsure
        } else {
            Self::Ends
        }
    }
}

/// `value`: only this one counts. `news` tells when something on the screen moved, as far as
/// the iPhone says so.
pub async fn until_changed<F>(
    value: Option<&str>,
    at_most: Duration,
    mut news: watch::Receiver<()>,
    mut look: impl FnMut() -> F,
) -> Waited
where
    F: Future<Output = Result<Glance, Why>>,
{
    let began = Instant::now();
    let until = began + at_most;
    let mut first: Option<Glance> = None;
    let (mut is_gone, mut unsure) = (false, 0);
    let mut pause = FIRST;
    loop {
        // What moves from here on may be missing in this look.
        news.mark_unchanged();
        let is_last = Instant::now() >= until;
        let Ok(seen) = timeout_at(until + LAST_LOOK, look()).await else {
            return Waited::new(End::TimedOut);
        };
        match seen {
            Ok(now) => {
                (is_gone, unsure) = (false, 0);
                if first.as_ref().is_some_and(|first| first.app != now.app) {
                    let why = Why::new(Code::WrongApp, "another app is in front");
                    return Waited::left(why);
                }
                // Another page can have something else with this name.
                if first.as_ref().is_some_and(|first| first.kind != now.kind) {
                    let why = Why::new(Code::NotFound, "what has this name now is another type");
                    return Waited::left(why);
                }
                match (&first, value) {
                    (None, Some(value)) if now.says(value) => return Waited::new(End::Already),
                    (Some(_), Some(value)) if now.says(value) => return Waited::new(End::Changed),
                    (Some(first), None) if *first != now => return Waited::new(End::Changed),
                    (None, _) => first = Some(now),
                    _ => {}
                }
            }
            Err(why) => match Missed::of(&why) {
                Missed::Gone if first.is_none() => return Waited::stopped(why),
                Missed::Gone if is_gone => return Waited::left(why),
                Missed::Gone => is_gone = true,
                Missed::Unsure => {
                    unsure += 1;
                    if unsure == MOST_UNSURE {
                        return Waited::stopped(why);
                    }
                }
                Missed::Ends => return Waited::stopped(why),
            },
        }
        if is_last {
            return Waited::new(End::TimedOut);
        }
        let now = Instant::now();
        let at_least = (pause / PART).max(SHORTEST);
        let at_most = if is_gone { SHORTEST } else { pause };
        sleep_until((now + at_least.min(at_most)).min(until)).await;
        let moved = async {
            if news.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            () = sleep_until((now + at_most).min(until)) => {}
            () = moved => {}
        }
        let longest = match began.elapsed() < SOON {
            true => LONGEST_SOON,
            false => LONGEST,
        };
        pause = (pause * 3 / 2).min(longest);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::elements::Kind;

    const LONG: Duration = Duration::from_secs(3600);

    fn glance(on: bool) -> Glance {
        Glance {
            app: Some("com.example.notes".into()),
            kind: Kind::Switch,
            value: None,
            on: Some(on),
            enabled: Some(true),
        }
    }

    fn why(code: Code) -> Why {
        Why::new(code, "")
    }

    /// Looks at these one after the other, and then at the last one again and again. Also
    /// says how often it looked.
    async fn wait(value: Option<&str>, all: Vec<Result<Glance, Why>>) -> (Waited, usize) {
        let (_news, heard) = watch::channel(());
        let looks = Cell::new(0);
        let waited = until_changed(value, LONG, heard, || {
            let now = all[looks.get().min(all.len() - 1)].clone();
            looks.set(looks.get() + 1);
            async { now }
        });
        (waited.await, looks.get())
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_or_the_wanted_value_ends_it() {
        let (on, off) = (|| Ok(glance(true)), || Ok(glance(false)));
        let end = async |value, all| {
            let (waited, looks) = wait(value, all).await;
            (waited.outcome, looks)
        };
        assert_eq!(end(None, vec![off(), off(), on()]).await, (End::Changed, 3));
        assert_eq!(end(Some("on"), vec![on()]).await, (End::Already, 1));
        assert_eq!(end(Some("on"), vec![off(), on()]).await, (End::Changed, 2));
        // Another change is not the wanted one.
        let disabled = Glance {
            enabled: Some(false),
            ..glance(false)
        };
        let all = vec![off(), Ok(disabled), on()];
        assert_eq!(end(Some("on"), all).await, (End::Changed, 3));
    }

    #[tokio::test(start_paused = true)]
    async fn it_has_left_when_two_looks_say_so_or_another_app_is_there() {
        let gone = || Err(why(Code::NotFound));
        let seen = || Ok(glance(false));
        let (waited, looks) = wait(None, vec![seen(), gone(), gone()]).await;
        assert_eq!((waited.outcome, looks), (End::Left, 3));
        assert_eq!(waited.reason.unwrap().code, "not_found");
        // While a screen is drawn, it can be missing once.
        let (waited, looks) = wait(None, vec![seen(), gone(), seen(), gone(), gone()]).await;
        assert_eq!((waited.outcome, looks), (End::Left, 5));
        // Even if something there has the same name and the wanted value.
        let other = Glance {
            app: Some("com.example.other".into()),
            ..glance(true)
        };
        let (waited, _) = wait(Some("on"), vec![seen(), Ok(other)]).await;
        assert_eq!(waited.outcome, End::Left);
        let other = Glance {
            kind: Kind::Button,
            ..glance(false)
        };
        let (waited, _) = wait(None, vec![seen(), Ok(other)]).await;
        assert_eq!(waited.outcome, End::Left);
        let (waited, looks) = wait(None, vec![gone()]).await;
        assert_eq!((waited.outcome, looks), (End::Stopped, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn the_owner_ends_it_at_once_and_a_bad_look_only_after_some() {
        let seen = || Ok(glance(false));
        for code in [
            Code::TakenOver,
            Code::Protected,
            Code::Locked,
            Code::Withheld,
            Code::NotConnected,
        ] {
            let (waited, looks) = wait(None, vec![seen(), Err(why(code))]).await;
            assert_eq!((waited.outcome, looks), (End::Stopped, 2));
            assert_eq!(waited.reason.unwrap().code, code.as_str());
        }
        let bad = || Err(why(Code::Incomplete));
        let (waited, looks) = wait(None, vec![seen(), bad(), bad(), bad()]).await;
        assert_eq!((waited.outcome, looks), (End::Stopped, 4));
        let (waited, _) = wait(None, vec![bad(), seen(), bad(), bad(), Ok(glance(true))]).await;
        assert_eq!(waited.outcome, End::Changed);
    }

    #[tokio::test(start_paused = true)]
    async fn a_guided_change_needs_the_same_row_and_grant_before_the_deadline() {
        let first = GuideSwitch {
            grant: [1; 16],
            row: "first".into(),
            frame: [1, 2, 3, 4],
            focus_mark: None,
            on: true,
        };
        let off = GuideSwitch {
            on: false,
            ..first.clone()
        };
        let check = async |second: GuideSwitch, delay| {
            let mut looks = [first.clone(), second].into_iter();
            let waited = until_switched(
                false,
                Instant::now() + Duration::from_secs(3),
                |_| {
                    let now = looks.next().unwrap();
                    async move {
                        if !now.on {
                            tokio::time::sleep(Duration::from_millis(delay)).await;
                        }
                        Ok(Box::new(now))
                    }
                },
                None::<std::future::Ready<Result<(), Why>>>,
            )
            .await;
            waited.outcome
        };
        assert_eq!(check(off.clone(), 999).await, End::Changed);
        for delay in [1000, 1001] {
            assert_eq!(check(off.clone(), delay).await, End::TimedOut);
        }
        let mut other = off.clone();
        other.row = "another".into();
        assert_eq!(check(other, 0).await, End::Left);
        let mut moved = off.clone();
        moved.frame[1] += 1;
        assert_eq!(check(moved, 0).await, End::Left);
        let mut reopened = off;
        reopened.grant = [2; 16];
        assert_eq!(check(reopened, 0).await, End::Stopped);
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_grant_never_continues_a_focused_wait() {
        for replaced_at in 1..=3 {
            let mut reads = 0;
            let mut signals = 0;
            let waited = until_switched(
                true,
                Instant::now() + Duration::from_secs(5),
                |before| {
                    assert_eq!(before.is_some(), reads == 1);
                    let row = GuideSwitch {
                        grant: if reads < replaced_at {
                            [1; 16]
                        } else {
                            [2; 16]
                        },
                        row: "switch".into(),
                        frame: [1, 2, 3, 4],
                        focus_mark: Some(1),
                        on: reads == replaced_at,
                    };
                    reads += 1;
                    std::future::ready(Ok(Box::new(row)))
                },
                Some(async {
                    signals += 1;
                    Ok(())
                }),
            )
            .await;
            assert_eq!(waited.outcome, End::Stopped);
            assert_eq!(waited.reason.unwrap().code, "protected");
            assert_eq!(signals, usize::from(replaced_at > 1));
            assert_eq!(reads, replaced_at + 1);
        }
    }

    /// How often it looks in this time at something that stays the same.
    async fn looks(at_most: Duration, moves: bool) -> Vec<Duration> {
        let (tell, heard) = watch::channel(());
        let began = Instant::now();
        let looks = RefCell::new(Vec::new());
        let waiting = until_changed(None, at_most, heard, || {
            looks.borrow_mut().push(began.elapsed());
            async { Ok(glance(false)) }
        });
        let moving = async {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if moves {
                    tell.send_replace(());
                }
            }
        };
        tokio::select! {
            waited = waiting => assert_eq!(waited.outcome, End::TimedOut),
            () = moving => {}
        }
        looks.into_inner()
    }

    #[tokio::test(start_paused = true)]
    async fn it_looks_seldom_even_when_the_screen_always_moves() {
        let minute = Duration::from_secs(60);
        let quiet = looks(minute, false).await;
        assert!(quiet.len() <= 10, "{quiet:?}");
        // The last look is at the end, so nothing before it is missed.
        assert_eq!(quiet.last(), Some(&minute));
        let moving = looks(minute, true).await;
        assert!(moving.len() <= 18, "{moving:?}");
        assert!(moving.windows(2).all(|w| w[1] - w[0] >= SHORTEST));
        let moving = looks(LONG, true).await.len();
        assert!(moving <= 125, "{moving}");
    }

    #[tokio::test(start_paused = true)]
    async fn for_five_minutes_no_pause_is_longer_than_ten_seconds() {
        let all = looks(LONG, false).await;
        assert!(all.len() <= 65, "{}", all.len());
        let gaps = |soon: bool| {
            let pairs = all.windows(2).filter(move |w| (w[0] < SOON) == soon);
            pairs.map(|w| w[1] - w[0]).max().unwrap()
        };
        assert_eq!(gaps(true), LONGEST_SOON);
        assert_eq!(gaps(false), LONGEST);
    }

    #[tokio::test(start_paused = true)]
    async fn news_ends_a_pause_early() {
        let (tell, heard) = watch::channel(());
        let began = Instant::now();
        let is_on = Cell::new(false);
        let waiting = until_changed(None, LONG, heard, || {
            let now = glance(is_on.get());
            async { Ok(now) }
        });
        let turning = async {
            tokio::time::sleep(Duration::from_secs(1800)).await;
            is_on.set(true);
            tell.send_replace(());
        };
        let (waited, ()) = tokio::join!(waiting, turning);
        assert_eq!(waited.outcome, End::Changed);
        assert!(began.elapsed() <= Duration::from_secs(1860));
    }

    #[tokio::test(start_paused = true)]
    async fn a_look_that_never_ends_does_not_hold_it_up() {
        let (_tell, heard) = watch::channel(());
        let began = Instant::now();
        let look = std::future::pending::<Result<Glance, Why>>;
        let waited = until_changed(None, Duration::from_secs(5), heard, look).await;
        assert_eq!(waited.outcome, End::TimedOut);
        assert_eq!(began.elapsed(), Duration::from_secs(5) + LAST_LOOK);
    }
}
