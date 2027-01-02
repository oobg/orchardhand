//! How long a result and a Clear wait for the screen, and what still counts while
//! they do. The pictures have a sum, a number and keys like those of Calculator,
//! at a quarter of their size. Every run has a clock of its own, which costs no
//! time.
use super::*;
use crate::control::{Change, ClearEnd, ResultIssue, UnsureWhy};
use rusty_h265::Picture;
use std::sync::{Arc, Mutex};

const OLD: &str = "StandardInputView;value:12";
const NEW: &str = "StandardInputView;value:6,912";
const BANK: &str = "com.example.bank";
/// Until after a whole reading.
const LONG: u32 = 2600;

/// What is drawn. Each part is a level of brightness in a few rows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Drawn {
    sum: u16,
    number: u16,
    /// On the key of the Clear, and how far its light reaches beyond it.
    light: u16,
    banner: u16,
}

fn draw(phone: &Fake, drawn: Drawn) {
    let mut picture = Picture::new(324, 704, 1, 8, 8);
    for (rows, level) in [
        (125..140, drawn.sum),
        (200..240, drawn.number),
        (276..360, drawn.light),
        (60..120, drawn.banner),
    ] {
        for row in rows {
            picture.planes[0].row_mut(row)[90..240].fill(level);
        }
    }
    let mut state = phone.state();
    state.burst = Some(Ok(toolbar_frame(Arc::new(picture))));
    if state.pulsing {
        // The last one there is, until the next one.
        state.frozen_frame = Some(Instant::now());
    }
}

/// The detector sees something move, and after `lag` that it stopped.
fn stirs(phone: &Fake, last: &Arc<Mutex<u32>>, lag: u32) {
    let turn = {
        let mut last = last.lock().unwrap();
        *last += 1;
        *last
    };
    moves(phone, false);
    let (phone, last) = (phone.clone(), last.clone());
    tokio::spawn(async move {
        sleep(lag * MS).await;
        if *last.lock().unwrap() == turn {
            moves(&phone, true);
        }
    });
}

fn with_number(phone: &Fake, number: &str) {
    let mut state = phone.state();
    let display = state.tree.as_mut().unwrap().elements.last_mut().unwrap();
    display.identifier = Some(number.into());
}

/// Every key of the sum was tapped, and nothing is drawn yet.
async fn tapped(dir: &Path) -> (Fake, Control, Calls) {
    let (phone, control, calls) = setup(dir);
    toolbar_pad(&phone, false, false);
    draw(&phone, Drawn::default());
    phone.state().list_faults.clear();
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11, "{report:?}");
    {
        // Then the whole screen is read for the result.
        let mut state = phone.state();
        let tree = state.tree.as_mut().unwrap();
        tree.has_ids = true;
        tree.elements.last_mut().unwrap().handle = None;
    }
    with_number(&phone, OLD);
    calls.clear();
    phone.state().actions.clear();
    (phone, control, calls)
}

fn touches(phone: &Fake) -> usize {
    let all = phone.actions();
    all.iter().filter(|a| a.starts_with("down")).count()
}

fn result() -> Read {
    Read {
        reader: "cli".into(),
        is_result: true,
        ..Read::default()
    }
}

/// Every case on a thread of its own, a few at a time.
fn all<C: Copy + Send + Sync, T: Send>(cases: &[C], run: impl Fn(C) -> T + Sync) -> Vec<(C, T)> {
    let size = cases.len().div_ceil(6).max(1);
    std::thread::scope(|scope| {
        let run = &run;
        let parts: Vec<_> = (cases.chunks(size))
            .map(|part| scope.spawn(move || part.iter().map(|c| (*c, run(*c))).collect::<Vec<_>>()))
            .collect();
        let parts = parts.into_iter().map(|part| part.join().unwrap());
        parts.flatten().collect()
    })
}

struct Told {
    number: Option<String>,
    issue: Option<ResultIssue>,
    took: u32,
    first_reading: u64,
    readings: usize,
    skips: crate::cli::calls::Skips,
}

/// The sum is drawn soon after the last tap, and the number at `number` ms.
async fn result_with_number_at(number: u32, lag: u32) -> Told {
    let store = temporary();
    let (phone, control, calls) = tapped(store.dir()).await;
    phone.state().pulsing = true;
    draw(&phone, Drawn::default());
    let began = Instant::now();
    let last = Arc::new(Mutex::new(0));
    for (at, is_number) in [(60, false), (number, true)] {
        let (phone, last) = (phone.clone(), last.clone());
        tokio::spawn(async move {
            sleep(at * MS).await;
            let level = if is_number { 240 } else { 0 };
            let number = if number <= at { 240 } else { level };
            if is_number {
                with_number(&phone, NEW);
            }
            draw(
                &phone,
                Drawn {
                    sum: 120,
                    number,
                    ..Drawn::default()
                },
            );
            // With a long lag it is all one motion to the detector.
            if !is_number || lag < LONG {
                stirs(&phone, &last, lag);
            }
        });
    }
    let (tree, _, issue) = control.read_for_state(result(), false).await;
    let took = began.elapsed().as_millis() as u32;
    assert_eq!(touches(&phone), 0);
    let skips = *calls.skips();
    let trace = calls.since(began);
    let mut reads = trace.iter().filter(|c| c.call == "read elements");
    let first_reading = reads.next().map_or(u64::MAX, |c| c.at_ms);
    Told {
        number: tree
            .ok()
            .and_then(|tree| tree.elements.last()?.identifier.clone()),
        issue,
        took,
        first_reading,
        readings: 1 + reads.count(),
        skips,
    }
}

/// A number that is drawn late is never missed, whenever that is. The reading
/// begins early, and a second one follows only if the number came during it.
#[test]
fn a_result_is_read_early_and_never_with_the_number_from_before() {
    let cases: Vec<_> = [150, 800, LONG]
        .into_iter()
        .flat_map(|lag| (60..=2000).step_by(20).map(move |at| (at, lag)))
        .collect();
    let runs = all(&cases, |(at, lag)| paused(result_with_number_at(at, lag)));
    for ((at, lag), told) in &runs {
        let tag = format!(
            "{at} {lag}: {:?} {:?} after {} ms, {} readings, first at {}, {:?}",
            told.number,
            told.issue,
            told.took,
            told.readings,
            told.first_reading,
            told.skips.unsure
        );
        match told.number.as_deref() {
            Some(NEW) => {}
            // It came too late for anybody to tell.
            Some(OLD) => assert!(told.took <= at + 60, "{tag}"),
            _ => panic!("{tag}"),
        }
        assert!(told.first_reading < 1000, "{tag}");
        if *at < 600 {
            assert_eq!(
                (told.readings, told.number.as_deref()),
                (1, Some(NEW)),
                "{tag}"
            );
        }
        assert!(told.readings <= 2, "{tag}");
    }
    let why = |told: &Told| told.skips.unsure.map(|unsure| unsure.why);
    let late = runs.iter().filter(|(_, told)| told.readings == 2);
    assert!({ late }.any(|(_, told)| why(told) == Some(UnsureWhy::Number)));
}

/// How a Clear ended that changed what is drawn, and then once more.
async fn clear_with(
    steps: &'static [(u32, Drawn)],
    event: Option<(u32, &'static str)>,
) -> (Change, u32, Option<ClearEnd>) {
    let store = temporary();
    let (phone, control, calls) = tapped(store.dir()).await;
    let plain = Drawn {
        sum: 120,
        number: 240,
        ..Drawn::default()
    };
    with_number(&phone, NEW);
    draw(&phone, plain);
    let tree = control.read_tree(result()).await.expect("a result");
    tree.told.set();
    let kept = calls.skips().map.and_then(|map| map.kept);
    assert_eq!(kept, Some(crate::control::MapKept::WithPicture));
    // New pictures go on coming.
    phone.state().stationary = false;
    sleep(300 * MS).await;
    let timed = calls.time();
    calls.clear();
    let device = phone.clone();
    let began = Arc::new(Mutex::new(None));
    let down = began.clone();
    phone.during_input(move || {
        *down.lock().unwrap() = Some(Instant::now());
        let last = Arc::new(Mutex::new(0));
        for (at, drawn) in steps {
            let (phone, last) = (device.clone(), last.clone());
            tokio::spawn(async move {
                sleep(*at * MS).await;
                draw(&phone, *drawn);
                stirs(&phone, &last, 800);
            });
        }
        if let Some((at, event)) = event {
            tokio::spawn(async move {
                sleep(at * MS).await;
                match event {
                    "switch" => device.state().front = Front::App(BANK.into()),
                    "quiet" => device.state().quiet_until = Some(Instant::now() + 700 * MS),
                    event => tells(&device, event),
                }
            });
        }
    });
    let how = Read {
        reader: "cli".into(),
        ..Read::default()
    };
    let done = clear_once(&control, how).await;
    // The first answer after the finger can already name another app.
    let is_told = event == Some((20, "switch"));
    let expected = if is_told {
        Outcome::Unknown
    } else {
        Outcome::Sent
    };
    assert_eq!(done.outcome, expected, "{done:?} {event:?}");
    assert_eq!(touches(&phone), 1);
    let took = began.lock().unwrap().unwrap().elapsed().as_millis() as u32;
    timed.measure();
    let end = calls.skips().pad_clear.and_then(|clear| clear.end);
    (done.change, took, end)
}

const SHOWN: Drawn = Drawn {
    sum: 120,
    number: 240,
    light: 0,
    banner: 0,
};
const LIT: Drawn = Drawn { light: 90, ..SHOWN };
const CLEARED: Drawn = Drawn {
    sum: 0,
    number: 90,
    light: 0,
    banner: 0,
};

#[test]
fn a_clear_answers_once_the_new_number_stays() {
    let (change, took, end) = paused(clear_with(&[(100, CLEARED)], None));
    assert_eq!((change, end), (Change::Changed, Some(ClearEnd::Changed)));
    assert!((400..600).contains(&took), "{took}");
    // The key still fades, and the detector sees more.
    let steps = &[
        (
            100,
            Drawn {
                light: 90,
                ..CLEARED
            },
        ),
        (
            200,
            Drawn {
                light: 50,
                ..CLEARED
            },
        ),
        (350, CLEARED),
    ];
    let (change, took, end) = paused(clear_with(steps, None));
    assert_eq!((change, end), (Change::Changed, Some(ClearEnd::Changed)));
    assert!((400..600).contains(&took), "{took}");
    // The iPhone has to tell first that Calculator is still in front.
    let (change, took, end) = paused(clear_with(&[(100, CLEARED)], Some((0, "quiet"))));
    assert_eq!((change, end), (Change::Changed, Some(ClearEnd::Changed)));
    assert!((700..1100).contains(&took), "{took}");
}

/// Light on a key, and a number that is soon what it was, are no answer. Then it
/// waits for the whole screen as long as ever.
#[test]
fn a_clear_waits_if_only_the_key_lights_up_or_the_number_flashes() {
    let (change, took, end) = paused(clear_with(&[(100, LIT), (250, SHOWN)], None));
    assert_ne!(end, Some(ClearEnd::Changed));
    assert!(took > 1000, "{change:?} {took}");
    let flashes: [&'static [(u32, Drawn)]; 6] = [
        &[(100, CLEARED), (120, SHOWN)],
        &[(100, CLEARED), (180, SHOWN)],
        &[(100, CLEARED), (260, SHOWN)],
        &[(100, CLEARED), (340, SHOWN)],
        &[(100, CLEARED), (390, SHOWN)],
        // Two other numbers, and neither stays.
        &[
            (100, CLEARED),
            (
                300,
                Drawn {
                    number: 180,
                    ..SHOWN
                },
            ),
            (500, SHOWN),
        ],
    ];
    for steps in flashes {
        let (change, took, end) = paused(clear_with(steps, None));
        assert_ne!(end, Some(ClearEnd::Changed), "{steps:?} {change:?} {took}");
        assert!(took > 1000, "{steps:?} {change:?} {took}");
    }
}

/// What the iPhone tells before the new number has stayed long enough.
#[test]
fn a_clear_does_not_answer_early_after_any_news() {
    let events = ["touch", "app", "home", "lock", "protected", "switch"];
    let mut cases = vec![];
    for event in events {
        cases.extend((20..=380).step_by(40).map(|at| (at, event)));
    }
    for ((at, event), (change, took, end)) in all(&cases, |event| {
        paused(clear_with(&[(100, CLEARED)], Some(event)))
    }) {
        assert_ne!(
            end,
            Some(ClearEnd::Changed),
            "{event} {at} {change:?} {took}"
        );
    }
}

/// The picture is not there, or not known to be the last one, for a moment.
async fn clear_without_picture(at: u32, next: bool, event: Option<&'static str>) -> (bool, Calls) {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    phone.state().no_surface = true;
    phone.state().list_faults.clear();
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    let mut how = read_result(&phone, &control, &calls, true).await;
    how.keep_out.clear();
    calls.clear();
    phone.state().actions.clear();
    let device = phone.clone();
    tokio::spawn(async move {
        sleep(at * MS).await;
        let marker = Instant::now();
        {
            let mut state = device.state();
            state.decoding_until = Some(marker + 25 * MS);
            state.pending_marker = next.then_some(marker);
        }
        if let Some(event) = event {
            tells(&device, event);
        }
        sleep(25 * MS).await;
        if next {
            // It is there, but another one has begun.
            {
                let mut state = device.state();
                (state.reel, state.pulsing) = (None, false);
                state.frozen_frame = Some(marker);
            }
            sleep(60 * MS).await;
        }
        let mut state = device.state();
        (state.pending_marker, state.frozen_frame) = (None, None);
    });
    let done = clear_once(&control, how).await;
    let is_sent = done.outcome == Outcome::Sent;
    assert_eq!(touches(&phone), usize::from(is_sent), "{done:?}");
    (is_sent, calls)
}

#[test]
fn a_clear_without_a_finished_picture_is_read_again_or_tells_why_not() {
    let mut cases = vec![];
    for next in [false, true] {
        cases.extend((0..=300).step_by(3).map(|at| (at, next)));
    }
    let (mut again, mut stops) = ([0, 0], [0, 0]);
    for ((at, next), (is_sent, calls)) in all(&cases, |(at, next)| {
        paused(clear_without_picture(at, next, None))
    }) {
        let skips = *calls.skips();
        again[usize::from(next)] += usize::from(skips.read_again == Some(true));
        if !is_sent {
            // While it chooses the key, no reason is known, and that is told.
            assert!(at <= 60, "{at} {next}");
            let stop = skips.map.and_then(|map| map.stop);
            assert_eq!(stop, Some(crate::control::MapStop::Video), "{at} {next}");
            stops[usize::from(next)] += 1;
        }
    }
    assert!(again[0] > 70 && again[1] > 95, "{again:?} {stops:?}");
    assert!(stops[1] <= 2, "{again:?} {stops:?}");
}

/// The same between any two looks at what the iPhone told, which takes no time.
#[test]
fn a_clear_is_read_again_if_the_picture_is_gone_at_any_look() {
    let cases: Vec<usize> = (1..=60).collect();
    let mut again = 0;
    for (look, skips) in all(&cases, |look| paused(clear_without_picture_at_look(look))) {
        let Some((is_sent, skips)) = skips else {
            continue;
        };
        let why = skips.repeat_why;
        if why == Some(crate::control::RepeatWhy::NoPicture) {
            assert!(is_sent, "{look} {skips:?}");
            assert_eq!(skips.read_again, Some(true), "{look}");
            again += 1;
        }
    }
    assert!(again > 3, "{again}");
}

/// `None` if the finger was down by then.
async fn clear_without_picture_at_look(look: usize) -> Option<(bool, crate::cli::calls::Skips)> {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    phone.state().no_surface = true;
    phone.state().list_faults.clear();
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    let how = read_result(&phone, &control, &calls, true).await;
    calls.clear();
    phone.state().actions.clear();
    let was_first = Arc::new(Mutex::new(false));
    let (device, first) = (phone.clone(), was_first.clone());
    phone.at_look(look, move || {
        *first.lock().unwrap() = touches(&device) == 0;
        device.state().decoding_until = Some(Instant::now() + 25 * MS);
    });
    let done = clear_once(&control, how).await;
    let is_sent = done.outcome == Outcome::Sent;
    assert_eq!(touches(&phone), usize::from(is_sent), "{done:?}");
    let was_first = *was_first.lock().unwrap();
    was_first.then(|| (is_sent, *calls.skips()))
}

/// The same with news at that very moment, which always ends it.
#[test]
fn a_clear_without_a_finished_picture_is_not_read_again_after_news() {
    let mut cases = vec![];
    for event in ["touch", "app", "home", "lock", "protected", "layout"] {
        for next in [false, true] {
            cases.extend((0..=240).step_by(12).map(|at| (at, next, event)));
        }
    }
    for ((at, next, event), (is_sent, calls)) in all(&cases, |(at, next, event)| {
        paused(clear_without_picture(at, next, Some(event)))
    }) {
        let count = calls.begun("touch");
        assert!(!is_sent || count > 0, "{at} {next} {event}");
        if is_sent {
            // The finger was down before.
            let skips = *calls.skips();
            assert_ne!(
                skips.read_again,
                Some(true),
                "{at} {next} {event} {skips:?}"
            );
        }
    }
}

/// News of another layout while a result is read, and maybe something else with
/// it or during the second reading. A tree of the fake iPhone is from when its
/// reading begins, so another app that only the tree names cannot come later.
async fn result_with_layout(at: u32, with: &'static str) -> (Result<String, ResultIssue>, Calls) {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    {
        let mut state = phone.state();
        state.list_faults.clear();
        let tree = state.tree.as_mut().unwrap();
        tree.has_ids = true;
        let display = tree.elements.last_mut().unwrap();
        display.handle = None;
        display.identifier = Some(NEW.into());
    }
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    calls.clear();
    phone.state().actions.clear();
    let happens = |phone: &Fake, what: &str| match what {
        "" => {}
        "turn" => {
            phone.state().tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown);
        }
        "root" => phone.state().tree.as_mut().unwrap().app_name = Some("Bank".into()),
        "silent" => {
            let mut state = phone.state();
            state.listener_front = Some(state.front.clone());
            state.front = Front::App(BANK.into());
        }
        event => tells(phone, event),
    };
    let (device, counts) = (phone.clone(), calls.clone());
    tokio::spawn(async move {
        while counts.begun("read elements") < 1 {
            sleep(5 * MS).await;
        }
        sleep(at * MS).await;
        tells(&device, "layout");
        let (what, is_later) = match with.strip_suffix(" later") {
            Some(what) => (what, true),
            None => (with, false),
        };
        if is_later {
            while counts.begun("read elements") < 2 {
                sleep(5 * MS).await;
            }
            sleep(200 * MS).await;
        }
        happens(&device, what);
    });
    let (tree, _, issue) = control.read_for_state(result(), false).await;
    assert_eq!(touches(&phone), 0);
    let number = tree.map(|tree| tree.elements.last().unwrap().identifier.clone().unwrap());
    (
        number.map_err(|_| issue.unwrap_or(ResultIssue::Monitor)),
        calls,
    )
}

#[test]
fn a_result_is_read_once_more_after_news_of_only_another_layout() {
    let times: Vec<u32> = (0..1500).step_by(100).collect();
    for (at, (number, calls)) in all(&times, |at| paused(result_with_layout(at, ""))) {
        let skips = *calls.skips();
        assert_eq!(number.as_deref(), Ok(NEW), "{at} {skips:?}");
        assert_eq!(skips.result_again, Some(true), "{at}");
        assert_eq!(calls.begun("read elements"), 2, "{at}");
    }
}

#[test]
fn a_result_after_another_layout_still_counts_everything_else() {
    let mut cases = vec![];
    for with in [
        "touch",
        "app",
        "home",
        "lock",
        "protected",
        "turn",
        "root",
        "silent",
        "touch later",
        "app later",
        "home later",
        "lock later",
        "protected later",
        "turn later",
        "silent later",
        "layout later",
    ] {
        cases.extend([100, 700, 1400].map(|at| (at, with)));
    }
    for ((at, with), (number, calls)) in
        all(&cases, |(at, with)| paused(result_with_layout(at, with)))
    {
        let skips = *calls.skips();
        assert!(number.is_err(), "{at} {with} {number:?} {skips:?}");
        assert!(calls.begun("read elements") <= 2, "{at} {with}");
    }
}
