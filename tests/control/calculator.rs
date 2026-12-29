//! Paused-clock timings. Record the actual contact order, independent of the selector.
use super::*;
use orchardhand::control::TapRow;

const CALC: &str = "com.apple.calculator";
const KEYS: &str = "0123456789+=-*/%.";
const SUM: &str = "1234+5678=";

fn expect() -> Expect {
    Expect::App(CALC.into())
}

async fn keypad() -> (Shared, Control, Read) {
    let (phone, control, how) = monitored_phone(false).await;
    {
        let mut p = at(&phone);
        p.front = Front::App(CALC.into());
        let heard = p.heard.as_ref().unwrap();
        tell(heard, p.front.clone());
        heard.log.reconciled();
        show_keys(&mut p);
    }
    (phone, control, how)
}

fn show_keys(p: &mut Phone) {
    p.readable = false;
    let tree = tree_of(p);
    tree.app_name = Some("Calculator".into());
    tree.elements = KEYS
        .chars()
        .enumerate()
        .map(|(i, key)| RawElement {
            name: Some(key.to_string()),
            frame: Some([
                100.0 * (i % 4) as f64,
                200.0 + 100.0 * (i / 4) as f64,
                80.0,
                80.0,
            ]),
            traits: Some(1),
            ..RawElement::default()
        })
        .collect();
}

fn id(tree: &Tree, key: char) -> String {
    tree.elements[KEYS.find(key).unwrap()].id.clone()
}

fn row(how: Read) -> TapRow {
    TapRow {
        how,
        expect: Some(expect()),
        count: SUM.len(),
        retry_after: false,
        halt: Halt::default(),
    }
}

fn steps() -> Vec<Step> {
    SUM.chars()
        .map(|key| Step::TapRead {
            pick: Picker::new(move |tree| Ok(id(tree, key))),
            press: Press::Once,
        })
        .collect()
}

async fn sequence(control: &Control, how: Read, batch: bool) -> BatchReport {
    if batch {
        control
            .batch(Batch {
                expect: Some(expect()),
                steps: steps(),
                keep_out: how.keep_out,
                ..Batch::default()
            })
            .await
    } else {
        let report = control
            .tap_row(row(how), |tree, _| {
                Ok(SUM.chars().map(|key| id(tree, key)).collect())
            })
            .await;
        assert_eq!(report.unsure, None);
        report.taps
    }
}

fn check_sum(p: &Phone) {
    assert_eq!(p.events, [Event::Down, Event::Up].repeat(10));
    let mut display = 0;
    let mut left = 0;
    let mut entered = String::new();
    for (point, contact) in p.downs.iter().zip(p.times.as_chunks::<2>().0) {
        assert!(contact[1] - contact[0] >= Duration::from_millis(50));
        let column = (point.x() * 4.0) as usize;
        let row = (point.y() * 8.0) as usize - 2;
        let key = KEYS.chars().nth(row * 4 + column).unwrap();
        entered.push(key);
        match key {
            '+' => left = std::mem::take(&mut display),
            '=' => display += left,
            _ => display = 10 * display + key.to_digit(10).unwrap(),
        }
    }
    assert_eq!(entered, SUM);
    assert_eq!(display, 6912);
    assert_eq!(p.captures, 0);
}

#[tokio::test(start_paused = true)]
async fn timed_calculator_taps() {
    for mode in ["row", "batch", "single"] {
        let (phone, control, how) = keypad().await;
        let start = Instant::now();
        control.read_tree(how.clone()).await.unwrap().told.set();
        let screen = start.elapsed();
        let start = Instant::now();
        match mode {
            "row" => {
                let before = at(&phone).orientation_requests;
                let result = control
                    .tap_row(row(how), |tree, _| {
                        Ok(SUM.chars().map(|key| id(tree, key)).collect())
                    })
                    .await;
                assert_eq!(result.taps.done.len(), SUM.len(), "{result:?}");
                assert_eq!(result.unsure, None);
                assert_eq!(at(&phone).orientation_requests - before, 1);
                println!("{:?}", result.times);
            }
            "batch" => {
                let result = control
                    .batch(Batch {
                        expect: Some(expect()),
                        steps: steps(),
                        keep_out: how.keep_out,
                        ..Batch::default()
                    })
                    .await;
                assert_eq!(result.done.len(), SUM.len(), "{result:?}");
            }
            _ => {
                let tap = TapRead {
                    expect: Some(expect()),
                    how,
                    ..reading()
                };
                for key in SUM.chars() {
                    assert_eq!(control.front().await.unwrap(), Front::App(CALC.into()));
                    let sent = control
                        .tap_read(tap.clone(), move |tree| Ok(id(tree, key)))
                        .await;
                    assert_eq!(sent.outcome, Outcome::Sent, "{sent:?}");
                }
            }
        }
        let p = at(&phone);
        check_sum(&p);
        assert_eq!(p.questions, 0);
        assert_eq!(p.trees_read, if mode == "row" { 2 } else { 1 });
        if mode == "batch" {
            assert_eq!(p.times_armed, 1);
        }
        assert!(start.elapsed() <= Duration::from_millis(1150), "{mode}");
        println!(
            "{mode}: screen={screen:?}, inputs={:?}, scans={}, lists={}, beats={}, arms={}",
            start.elapsed(),
            p.trees_read,
            p.questions,
            p.monitor_checks,
            p.times_armed
        );
    }
}

#[tokio::test(start_paused = true)]
async fn timed_first_read_after_open() {
    let phone = phone();
    {
        let mut p = at(&phone);
        p.front_delay = Duration::from_secs(1);
        p.read_delay = Duration::from_millis(150);
        tree_of(&mut p).app_name = Some("Calculator".into());
    }
    let control = start(&phone);
    let began = Instant::now();
    let report = control.open(launch(CALC)).await;
    assert_eq!(report.outcome, Outcome::Sent);
    let opened = began.elapsed();
    let lists = at(&phone).questions;
    let began = Instant::now();
    let how = Read {
        quick: true,
        ..keep_out(BANK)
    };
    let tree = control.read_tree(how).await.unwrap();
    assert_eq!(tree.front, Some(Front::App(CALC.into())));
    let p = at(&phone);
    println!(
        "open={opened:?}, first read={:?}, lists={}, scans={}",
        began.elapsed(),
        p.questions - lists,
        p.trees_read
    );
    // The video is stable. Without a listener the closing check remains.
    assert_eq!(p.trees_read, 1);
    assert_eq!(p.questions - lists, 1);
}

#[tokio::test(start_paused = true)]
async fn interrupted_keypads_stop_before_the_next_down() {
    let changes: [Then; 4] = [
        |p| p.heard.as_ref().unwrap().log.changed(true),
        |p| {
            let heard = p.heard.as_ref().unwrap();
            heard.log.changed(true);
            heard.log.reconciled();
        },
        |p| tell(p.heard.as_ref().unwrap(), Front::Locked),
        |p| tell(p.heard.as_ref().unwrap(), Front::App(BANK.into())),
    ];
    for (case, change) in changes.into_iter().enumerate() {
        for batch in [true, false] {
            let (phone, control, how) = keypad().await;
            at(&phone).after_touches = Some((1, change));
            let report = sequence(&control, how, batch).await;
            assert!(report.stopped.is_some(), "case {case}, batch {batch}");
            assert_eq!(
                at(&phone).events,
                [Event::Down, Event::Up],
                "case {case}, batch {batch}"
            );
        }
    }
}

fn interruptions() -> [Then; 3] {
    fn visit(p: &Phone, front: Front) {
        let heard = p.heard.as_ref().unwrap();
        tell(heard, front);
        tell(heard, p.front.clone());
        heard.log.reconciled();
    }
    [
        |p| {
            let heard = p.heard.as_ref().unwrap();
            heard.log.changed(true);
            heard.log.reconciled();
        },
        |p| visit(p, Front::Locked),
        |p| visit(p, Front::App(BANK.into())),
    ]
}

#[tokio::test(start_paused = true)]
async fn a_listener_starting_during_the_first_read_guards_the_first_lift() {
    for (case, change) in interruptions().into_iter().enumerate() {
        for batch in [true, false] {
            let (phone, control, how) = keypad().await;
            {
                let mut p = at(&phone);
                p.front_delay = Duration::from_millis(10);
                p.read_delay = Duration::from_millis(10);
                p.heard = None;
                p.during_tree = Some(|p| {
                    let heard = Publisher::default();
                    tell(&heard, p.front.clone());
                    heard.log.reconciled();
                    p.heard = Some(heard);
                });
                p.after_touches = Some((1, change));
            }
            let report = sequence(&control, how, batch).await;
            assert!(report.stopped.is_some(), "case {case}, batch {batch}");
            assert_eq!(
                at(&phone).events,
                [Event::Down, Event::Up],
                "case {case}, batch {batch}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn opening_before_the_first_heartbeat_guards_the_first_lift() {
    for pending in [true, false] {
        for (case, change) in std::iter::once(None)
            .chain(interruptions().map(Some))
            .enumerate()
        {
            let phone = phone();
            {
                let mut p = at(&phone);
                show_keys(&mut p);
                p.front_delay = Duration::from_millis(1);
                p.read_delay = Duration::from_millis(5);
                p.heard = pending.then(Publisher::default);
                if let Some(heard) = &p.heard {
                    // Events before the first contact are not a new interruption.
                    heard.log.changed(true);
                }
                p.after_touches = change.map(|change| (1, change));
            }
            let control = start(&phone);
            let watching = phone.clone();
            let began = Instant::now();
            let ready = began + Duration::from_millis(450);
            let listener = tokio::spawn(async move {
                // The launch becomes visible before the listener's first list.
                tokio::time::sleep_until(began + Duration::from_millis(105)).await;
                flicker(&mut at(&watching));
                tokio::time::sleep_until(ready).await;
                loop {
                    {
                        let mut p = at(&watching);
                        let front = p.front.clone();
                        let heard = p.heard.get_or_insert_with(Publisher::default);
                        tell(heard, front);
                        heard.log.reconciled();
                    }
                    sleep(Duration::from_millis(100)).await;
                }
            });
            let mut app = launch(CALC);
            app.ready = true;
            let mut taps = vec![Step::Open(app)];
            taps.extend(steps());
            let report = control
                .batch(Batch {
                    steps: taps,
                    keep_out: keep_out(BANK).keep_out,
                    ..Batch::default()
                })
                .await;
            listener.abort();
            let p = at(&phone);
            assert!(p.times.len() >= 2, "{:?}", report.stopped);
            let (down, up) = (p.times[0], p.times[1]);
            assert!(
                down < ready && ready < up,
                "first contact {:?}..{:?}",
                down - began,
                up - began
            );
            if change.is_some() {
                assert_eq!(
                    p.events,
                    [Event::Down, Event::Up],
                    "case {case}, pending {pending}"
                );
                assert_eq!(stop(&report), (2, Outcome::NotSent, Reason::Interrupted));
            } else {
                assert_eq!(report.done.len(), SUM.len() + 1, "{:?}", report.stopped);
                check_sum(&p);
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_cached_key_cannot_tap_the_notification_area() {
    for (middle, permitted) in [(63., false), (64., true)] {
        let (phone, control, how) = keypad().await;
        tree_of(&mut at(&phone)).elements[1].frame = Some([100., middle - 10., 80., 20.]);
        control.read_tree(how.clone()).await.unwrap().told.set();
        let report = control
            .batch(Batch {
                expect: Some(expect()),
                steps: vec![steps().remove(0)],
                keep_out: how.keep_out,
                ..Batch::default()
            })
            .await;
        assert_eq!(at(&phone).downs.len(), usize::from(permitted), "{report:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_video_change_alone_can_move_the_next_key() {
    fn move_key(p: &mut Phone) {
        let keys = &mut tree_of(p).elements;
        let old = keys[2].frame;
        keys[2].frame = keys[3].frame;
        keys[3].frame = old;
        flicker(p);
        p.video_until = Some(Instant::now());
    }
    for batch in [true, false] {
        let (phone, control, how) = keypad().await;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.video_since = Some(Instant::now());
            p.video_until = p.video_since;
            p.after_touches = Some((1, move_key));
        }
        if batch {
            let report = control
                .batch(Batch {
                    expect: Some(expect()),
                    steps: steps()[..2].to_vec(),
                    keep_out: how.keep_out,
                    ..Batch::default()
                })
                .await;
            assert_eq!(report.done.len(), 2, "{:?}", report.stopped);
            let p = at(&phone);
            assert!(p.downs[1].x() > 0.75, "pressed the old position");
            assert_eq!(p.trees_read, 2);
        } else {
            let report = control
                .tap_row(row(how), |tree, _| {
                    Ok(SUM.chars().map(|key| id(tree, key)).collect())
                })
                .await;
            assert_eq!(stop(&report.taps), (1, Outcome::NotSent, Reason::KeysMoved));
            assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_row_checks_each_key_again_without_dated_video() {
    for redraw_during_scan in [false, true] {
        let (phone, control, how) = keypad().await;
        at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
        if redraw_during_scan {
            at(&phone).during_second_tree = Some(flicker);
        }
        let report = sequence(&control, how, false).await;
        assert_eq!(report.done.len(), SUM.len(), "{:?}", report.stopped);
        let p = at(&phone);
        check_sum(&p);
        assert_eq!(
            p.trees_read,
            SUM.len() + 1 + usize::from(redraw_during_scan)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn only_unchanged_video_allows_the_next_key_without_a_scan() {
    fn still(p: &mut Phone) {
        p.video_until = Some(Instant::now());
        p.after_touches = Some((p.downs.len() + 1, still));
    }
    fn redraw(p: &mut Phone) {
        flicker(p);
        p.video_until = Some(Instant::now());
        p.after_touches = Some((p.downs.len() + 1, redraw));
    }
    fn frame(p: &mut Phone) {
        p.video_until = Some(Instant::now());
        p.during_tree = Some(frame);
    }
    for changed in [false, true] {
        for batch in [true, false] {
            let (phone, control, how) = keypad().await;
            {
                let mut p = at(&phone);
                p.stream = Some(Arc::new(watch::Sender::new(STILL)));
                p.video_since = Some(Instant::now());
                frame(&mut p);
                p.after_touches = Some((1, if changed { redraw } else { still }));
            }
            control.read_tree(how.clone()).await.unwrap().told.set();
            at(&phone).video_until = Some(Instant::now());
            let start = Instant::now();
            let report = sequence(&control, how, batch).await;
            let p = at(&phone);
            assert_eq!(report.done.len(), SUM.len(), "{:?}", report.stopped);
            check_sum(&p);
            let span = *p.times.last().unwrap() - p.times[0];
            println!(
                "video changed={changed} batch={batch} inputs={:?} contact span={span:?}",
                start.elapsed()
            );
            let scans = if changed { SUM.len() } else { 1 };
            assert_eq!(p.trees_read, scans + usize::from(!batch));
            if !changed {
                assert!(span <= Duration::from_millis(1000));
            }
            assert_eq!(p.times_armed, 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_open_and_its_keypad_share_one_arm() {
    let (phone, control, how) = keypad().await;
    at(&phone).arm_delay = Duration::from_millis(300);
    let mut app = launch(CALC);
    app.ready = true;
    let mut taps = vec![Step::Open(app)];
    taps.extend(steps());
    let began = Instant::now();
    let report = control
        .batch(Batch {
            steps: taps,
            keep_out: how.keep_out,
            ..Batch::default()
        })
        .await;
    assert_eq!(report.done.len(), SUM.len() + 1, "{:?}", report.stopped);
    let p = at(&phone);
    assert_eq!(p.times_armed, 1);
    assert_eq!(p.trees_read, 1);
    assert_eq!(p.questions, 1);
    println!("monitored open + ten taps: {:?}", began.elapsed());
    check_sum(&p);
}

#[tokio::test(start_paused = true)]
async fn localized_arithmetic_keys_share_their_layout() {
    use orchardhand::elements::{Named, Wanted, picker_for_batch};

    for operators in [
        [
            "Add",
            "Equals",
            "Subtract",
            "Multiply",
            "Divide",
            "Percent",
            "Point",
            "Calculator",
        ],
        [
            "더하기",
            "등호",
            "빼기",
            "곱하기",
            "나누기",
            "퍼센트",
            "점",
            "계산기",
        ],
    ] {
        let (phone, control, how) = keypad().await;
        let name = |key: char| match key.to_digit(10) {
            Some(_) => key.to_string(),
            None => operators[KEYS.find(key).unwrap() - 10].into(),
        };
        {
            let mut p = at(&phone);
            let tree = tree_of(&mut p);
            for (e, key) in tree.elements.iter_mut().zip(KEYS.chars()) {
                e.traits = Some(1 << 5);
                e.name = Some(name(key));
            }
            tree.elements.push(RawElement {
                name: Some(operators[7].into()),
                traits: Some(1 << 5),
                frame: Some([100., 600., 80., 80.]),
                ..RawElement::default()
            });
        }
        let steps = SUM
            .chars()
            .map(|key| Step::TapRead {
                pick: picker_for_batch(Wanted::Named(Named::only(name(key), None))).0,
                press: Press::Once,
            })
            .collect();
        let report = control
            .batch(Batch {
                expect: Some(expect()),
                steps,
                keep_out: how.keep_out,
                ..Batch::default()
            })
            .await;
        assert_eq!(report.done.len(), SUM.len(), "{:?}", report.stopped);
        let p = at(&phone);
        check_sum(&p);
        assert_eq!(p.trees_read, 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_monitored_batch_checks_each_tap_and_a_row_checks_each_redraw() {
    for batch in [true, false] {
        let (phone, control, how) = keypad().await;
        if !batch {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.video_since = Some(Instant::now());
            p.video_until = p.video_since;
        }
        at(&phone).after_touches = Some((1, |p| {
            let raw = tree_of(p);
            raw.orientation = Some(Orientation::LandscapeLeft);
            raw.size = Some((800.0, 400.0));
            if p.stream.is_some() {
                flicker(p);
                p.video_until = Some(Instant::now());
            }
        }));
        let report = sequence(&control, how, batch).await;
        assert_eq!(stop(&report), (1, Outcome::NotSent, Reason::Landscape));
        assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_turn_without_a_redraw_makes_the_final_row_check_uncertain() {
    let (phone, control, how) = keypad().await;
    at(&phone).after_touches = Some((1, |p| {
        let raw = tree_of(p);
        raw.orientation = Some(Orientation::LandscapeLeft);
        raw.size = Some((800.0, 400.0));
    }));
    let report = control
        .tap_row(row(how), |tree, _| {
            Ok(SUM.chars().map(|key| id(tree, key)).collect())
        })
        .await;
    assert_eq!(report.taps.done.len(), SUM.len());
    assert_eq!(report.unsure, Some(Reason::Landscape));
    assert_eq!(at(&phone).orientation_requests, 1);
}
