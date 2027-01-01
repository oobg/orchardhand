//! Paused-clock timings. Record the actual contact order, independent of the selector.
use super::*;
use orchardhand::control::{TapFrame, TapRow};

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

async fn clear_key() -> (Shared, Control, TapRead) {
    let (phone, control, how) = keypad().await;
    with_clear_key(phone, control, how)
}

fn with_clear_key(phone: Shared, control: Control, how: Read) -> (Shared, Control, TapRead) {
    tree_of(&mut at(&phone)).elements.push(RawElement {
        name: Some("모두 지우기".into()),
        frame: Some([100., 100., 80., 80.]),
        traits: Some(1 << 5),
        ..RawElement::default()
    });
    let tap = TapRead {
        expect: Some(expect()),
        how,
        wait: Wait::Seen,
        ..reading()
    };
    (phone, control, tap)
}

fn clear_picker() -> impl FnMut(&Tree) -> Result<String, String> + Send + 'static {
    let name = Named::only("모두 지우기".into(), Some(elements::Kind::Key));
    elements::picker(Wanted::Named(name)).0
}

#[tokio::test(start_paused = true)]
async fn a_localized_clear_does_not_need_the_names_of_every_operator() {
    for label in ["모두 지우기", "지우기", "All Clear", "Clear"] {
        let (phone, control, tap) = clear_key().await;
        {
            let mut p = at(&phone);
            let tree = tree_of(&mut p);
            tree.app_name = Some("계산기".into());
            tree.elements[KEYS.find('.').unwrap()].name = Some("소수점".into());
            tree.elements.last_mut().unwrap().name = Some(label.into());
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
        }
        let name = Named::only(label.into(), Some(elements::Kind::Key));
        let report = control
            .tap_read(tap, elements::picker(Wanted::Named(name)).0)
            .await;
        assert_eq!(report.outcome, Outcome::Sent, "{label}: {report:?}");
        let p = at(&phone);
        assert_eq!(
            (p.trees_read, p.orientation_requests, p.downs.len()),
            (1, 1, 1),
            "{label}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_clear_key_in_another_app_still_needs_the_second_reading() {
    let (phone, control, mut tap) = clear_key().await;
    {
        let mut p = at(&phone);
        p.front = Front::App(APP.into());
        let heard = p.heard.as_ref().unwrap();
        tell(heard, p.front.clone());
        heard.log.reconciled();
        p.stream = Some(Arc::new(watch::Sender::new(STILL)));
        p.tap_frame = Some(|_| video_picture(0));
        p.during_orientation = Some(|p| {
            tree_of(p).elements.last_mut().unwrap().name = Some("계정 삭제".into());
        });
    }
    tap.expect = Some(Expect::App(APP.into()));
    let report = control.tap_read(tap, clear_picker()).await;
    assert_not_sent(&report, &phone);
    assert!(at(&phone).trees_read >= 2);
}

#[tokio::test(start_paused = true)]
async fn a_named_clear_can_start_while_the_video_is_settling_for_the_first_time() {
    let (phone, control, tap) = clear_key().await;
    {
        let mut p = at(&phone);
        p.stream = Some(Arc::new(watch::Sender::new(Scene::default())));
        p.during_tree = Some(|p| {
            p.stream.as_ref().unwrap().send_replace(Scene {
                settled: Some(Instant::now()),
                ..STILL
            });
        });
    }
    let report = control.tap_read(tap, clear_picker()).await;
    assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
    let p = at(&phone);
    assert_eq!(
        (p.trees_read, p.orientation_requests, p.downs.len()),
        (1, 1, 1)
    );
}

fn video_picture(digit: u16) -> TapFrame {
    let mut picture = rusty_h265::Picture::new(32, 64, 1, 8, 8);
    picture.planes[0].row_mut(16)[8] = digit;
    TapFrame::Current {
        came: Instant::now(),
        generation: 1,
        picture: Arc::new(picture),
    }
}

#[tokio::test(start_paused = true)]
async fn a_repeat_never_spends_its_video_coverage_waiting_for_a_key_frame() {
    let ms = Duration::from_millis;
    for age in [0, 275] {
        let (phone, control, how) = monitored_phone(true).await;
        let mut tap = TapRead { how, ..reading() };
        let first_tap = control.tap_read(tap.clone(), first).await;
        assert_eq!(first_tap.outcome, Outcome::Sent);
        sleep(ms(1200)).await;
        {
            let mut p = at(&phone);
            p.video_until = Some(Instant::now() - ms(age));
            p.tap_frame = Some(|_| TapFrame::Missing);
            p.on_frame_request = Some(|_| {});
            p.moves.push((Event::Down, 127, 300));
        }
        tap.wait = Wait::Seen;
        let began = Instant::now();
        let report = control.tap_read(tap, first).await;
        assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
        assert_eq!(report.change, Change::Changed);
        let p = at(&phone);
        assert!(
            p.on_frame_request.is_some(),
            "a request breaks video coverage"
        );
        assert_eq!((p.trees_read, p.captures, p.downs.len()), (1, 0, 2));
        assert_eq!(p.times[2], began);
    }
}

fn unanswered_key_request(p: &mut Phone) {
    // Motion::asks_for_key breaks coverage immediately, even when the
    // iPhone never sends the requested key frame.
    p.video_since = None;
    let stream = p.stream.clone().unwrap();
    stream.send_replace(Scene {
        changed: Some(Instant::now()),
        ..Scene::default()
    });
    tokio::spawn(async move {
        sleep(Duration::from_secs(1)).await;
        // Motion ends its uncertainty, with no new onset.
        let now = Instant::now();
        stream.send_replace(Scene {
            changed: Some(now),
            settled: Some(now),
            ..STILL
        });
    });
}

async fn tap_without_a_key_frame(
    limit: u64,
    read: u64,
    direction: u64,
    hold: u64,
) -> (Shared, Instant) {
    let ms = Duration::from_millis;
    let phone = watched();
    {
        let mut p = at(&phone);
        p.read_delay = ms(read);
        p.orientation_delay = ms(direction);
        p.tap_frame = Some(|_| TapFrame::Missing);
        p.on_frame_request = Some(unanswered_key_request);
        p.moves.push((Event::Down, 127, 300));
    }
    telling(&phone);
    sleep(ms(1)).await;
    at(&phone).heard.as_ref().unwrap().log.reconciled();
    let control = Control::start(
        Fake(phone.clone()),
        Limits {
            action: ms(limit),
            tap_hold: ms(hold),
            ..Limits::default()
        },
    );
    let tap = TapRead {
        how: Read {
            quick: true,
            ..keep_out(BANK)
        },
        wait: Wait::Seen,
        ..reading()
    };
    let began = Instant::now();
    let report = control.tap_read(tap, first).await;
    assert_eq!(report.outcome, Outcome::Sent, "{limit} ms: {report:?}");
    assert_eq!(report.change, Change::Changed);
    {
        let p = at(&phone);
        assert_eq!(p.captures, 0);
        assert_eq!(p.events, [Event::Down, Event::Up]);
        assert_eq!(p.times[1] - p.times[0], ms(hold));
        assert!(p.times[1] - began < ms(limit));
    }
    (phone, began)
}

async fn short_action(limit: u64, read: u64, direction: u64, hold: u64) {
    let (phone, began) = tap_without_a_key_frame(limit, read, direction, hold).await;
    let p = at(&phone);
    assert!(p.on_frame_request.is_some());
    assert_eq!((p.trees_read, p.orientation_requests), (1, 1));
    assert_eq!(p.times[0] - began, Duration::from_millis(read + direction));
}

#[tokio::test(start_paused = true)]
async fn a_short_action_keeps_time_for_the_final_checks_before_contact() {
    short_action(570, 150, 100, 50).await;
}

#[tokio::test(start_paused = true)]
async fn a_key_request_needs_time_for_direction_checks_on_both_sides_of_a_rescan() {
    // A lost request would put contact at 150 + 300 + 140 + 150 + 140 ms.
    short_action(860, 150, 140, 50).await;
}

#[tokio::test(start_paused = true)]
async fn a_key_request_needs_time_to_finish_the_tap_after_contact() {
    // Contact at 880 ms fits, but the 50 ms hold would cross the deadline.
    short_action(900, 150, 140, 50).await;
    short_action(1800, 150, 140, 1000).await;
}

#[tokio::test(start_paused = true)]
async fn a_third_scan_after_key_expiry_must_leave_time_for_contact() {
    short_action(1601, 250, 240, 50).await;
    // Counting only one of the final scan and its direction check would
    // still let the request push contact to the deadline itself.
    short_action(2100, 300, 300, 50).await;
}

#[tokio::test(start_paused = true)]
async fn a_third_scan_after_key_expiry_must_leave_time_for_lift() {
    short_action(1800, 250, 240, 50).await;
}

#[tokio::test(start_paused = true)]
async fn a_third_scan_is_used_when_a_lost_key_expires_during_the_second_direction_check() {
    // The request at 250 ms expires at 1250 ms, while the second
    // direction check is in progress (1040 to 1280 ms).
    let (phone, began) = tap_without_a_key_frame(3000, 250, 240, 50).await;
    let p = at(&phone);
    assert!(p.on_frame_request.is_none());
    assert_eq!((p.trees_read, p.orientation_requests), (3, 3));
    assert_eq!(p.times[0] - began, Duration::from_millis(1770));
}

#[tokio::test(start_paused = true)]
async fn a_clear_waits_for_the_first_video_picture_before_a_127_ms_flash() {
    let ms = Duration::from_millis;
    for case in ["restored", "digit", "redraw", "late", "lost"] {
        let (phone, control, tap) = clear_key().await;
        // Arm without a contact so the next arm measures the round trip.
        let missed = control
            .tap_read(tap.clone(), |_| Err("absent".into()))
            .await;
        assert_not_sent(&missed, &phone);
        {
            let mut p = at(&phone);
            p.trees_read = 0;
            p.arm_delay = ms(71);
            if case == "late" {
                p.orientation_delay = ms(100);
            }
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.picture_delay = ms(3156);
            p.before_picture = Some(|_| panic!("unexpected capture"));
            p.tap_frame = Some(|_| TapFrame::Missing);
            fn request(p: &mut Phone) {
                assert_eq!(p.trees_read, 1);
                assert!(p.downs.is_empty());
                p.video_until = Some(Instant::now() + Duration::from_millis(130));
                p.tap_frame = Some(|p| {
                    if Instant::now() < p.video_until.unwrap() {
                        TapFrame::Missing
                    } else {
                        video_picture(0)
                    }
                });
            }
            p.on_frame_request = Some(match case {
                "lost" => unanswered_key_request,
                "redraw" | "late" => |p| {
                    request(p);
                    // The real motion detector cannot trust sizes during
                    // a key request. The target needs another AX check.
                    let stream = p.stream.clone().unwrap();
                    let delay = if p.orientation_delay.is_zero() {
                        230
                    } else {
                        400
                    };
                    stream.send_replace(Scene {
                        changed: Some(Instant::now()),
                        ..Scene::default()
                    });
                    tokio::spawn(async move {
                        sleep(Duration::from_millis(delay)).await;
                        stream.send_replace(Scene {
                            changed: Some(Instant::now()),
                            settled: Some(Instant::now()),
                            ..STILL
                        });
                    });
                },
                _ => request,
            });
            p.moves.push((Event::Down, 127, 300));
            p.after_touches = Some((
                1,
                if case == "lost" {
                    |_| {}
                } else if case != "digit" {
                    |p| {
                        p.tap_frame = Some(|p| {
                            video_picture(if p.times[0].elapsed() < Duration::from_millis(300) {
                                255
                            } else {
                                0
                            })
                        })
                    }
                } else {
                    |p| p.tap_frame = Some(|_| video_picture(255))
                },
            ));
        }
        let mut events = control.events();
        let began = Instant::now();
        let report = control.tap_read(tap, clear_picker()).await;
        let (change, state) = if matches!(case, "restored" | "redraw" | "late") {
            (Change::Same, State::NoChange)
        } else {
            (Change::Changed, State::Seen)
        };
        assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
        assert_eq!(report.change, change, "{case}");
        assert_eq!(
            states(&told(&mut events).await, report.input),
            [State::Queued, State::Sent, state]
        );
        let p = at(&phone);
        assert!(p.on_frame_request.is_none());
        let scans = if matches!(case, "redraw" | "late" | "lost") {
            2
        } else {
            1
        };
        assert_eq!(
            (p.trees_read, p.captures, p.downs.len()),
            (scans, 0, 1),
            "{case}"
        );
        if case != "lost" {
            assert!(p.times[0] >= p.video_until.unwrap());
        }
        assert!(
            p.times[0] - began < ms(600) + ms(150) * (scans - 1) as u32 + p.orientation_delay * 2,
            "{case}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_key_request_expiring_without_motion_is_not_a_seen_tap() {
    let (phone, control, tap) = clear_key().await;
    {
        let mut p = at(&phone);
        p.stream = Some(Arc::new(watch::Sender::new(STILL)));
        p.tap_frame = Some(|_| TapFrame::Missing);
        p.on_frame_request = Some(unanswered_key_request);
    }
    let mut events = control.events();
    let report = control.tap_read(tap, clear_picker()).await;
    assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
    assert_eq!(report.change, Change::NotCompared);
    assert_eq!(
        states(&told(&mut events).await, report.input),
        [State::Queued, State::Sent]
    );
    let p = at(&phone);
    assert!(p.on_frame_request.is_none());
    assert_eq!((p.captures, p.downs.len()), (0, 1));
}

#[tokio::test(start_paused = true)]
async fn a_video_baseline_must_still_be_current_after_permission() {
    let ms = Duration::from_millis;
    for case in ["expired", "replaced", "restored"] {
        let (phone, control, tap) = clear_key().await;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.moves.push((Event::Up, 107, 300));
            p.during_orientation = Some(|p| {
                p.video_until = Some(Instant::now() - Duration::from_millis(145));
            });
            p.tap_frame = Some(|p| {
                let mut frame = video_picture(0);
                if let Some(last) = p.video_until
                    && let TapFrame::Current { came, .. } = &mut frame
                {
                    *came = last;
                }
                frame
            });
            p.after_touches = Some((
                1,
                if case == "restored" {
                    |p| p.tap_frame = Some(|_| video_picture(255))
                } else {
                    |p| p.tap_frame = Some(|_| video_picture(0))
                },
            ));
        }
        let device = phone.clone();
        let guarded = control.asking_first(move || {
            assert_eq!(at(&device).video_until.unwrap().elapsed(), ms(145));
            advance_during_call(ms(10));
            if case != "expired" {
                // The display changed while permission was pending.
                at(&device).tap_frame = Some(|_| video_picture(255));
            }
            Ok(())
        });
        let report = guarded.tap_read(tap, clear_picker()).await;
        assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
        let expected = if case == "restored" {
            Change::Same
        } else {
            Change::Changed
        };
        assert_eq!(report.change, expected, "{case}");
        let p = at(&phone);
        assert_eq!((p.captures, p.downs.len()), (0, 1));
        assert_eq!(p.times[0] - p.video_until.unwrap(), ms(155));
    }
}

#[tokio::test(start_paused = true)]
async fn a_named_clear_uses_current_video_when_capture_takes_three_seconds() {
    let ms = Duration::from_millis;
    for case in [
        "restored",
        "digit",
        "stale",
        "gap",
        "other stream",
        "touch",
        "protected",
    ] {
        let (phone, control, tap) = clear_key().await;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.read_delay = ms(1533);
            p.orientation_delay = ms(400);
            p.picture_delay = ms(3156);
            p.before_picture = Some(|_| panic!("unexpected capture"));
            p.moves.push((Event::Up, 107, 300));
            p.tap_frame = Some(|_| video_picture(0));
            p.after_touches = Some((
                1,
                match case {
                    "digit" => |p| p.tap_frame = Some(|_| video_picture(255)),
                    "stale" => |p| {
                        p.tap_frame = Some(|p| {
                            let mut frame = video_picture(0);
                            if let TapFrame::Current { came, .. } = &mut frame {
                                *came = p.times[0];
                            }
                            frame
                        })
                    },
                    "gap" => |p| p.tap_frame = Some(|_| TapFrame::Missing),
                    "other stream" => |p| p.stream = Some(Arc::new(watch::Sender::new(STILL))),
                    "touch" => interruptions()[0],
                    "protected" => |p| tell(p.heard.as_ref().unwrap(), Front::App(BANK.into())),
                    _ => |p| {
                        p.tap_frame = Some(|p| {
                            // The highlight is visible until the last frame of the animation.
                            video_picture(if p.times[1].elapsed() < Duration::from_millis(300) {
                                255
                            } else {
                                0
                            })
                        })
                    },
                },
            ));
        }
        let mut events = control.events();
        let began = Instant::now();
        let report = control.tap_read(tap, clear_picker()).await;
        assert_eq!(report.outcome, Outcome::Sent, "{case}: {report:?}");
        let (change, state) = if case == "restored" {
            (Change::Same, State::NoChange)
        } else {
            (Change::Changed, State::Seen)
        };
        assert_eq!(report.change, change, "{case}");
        assert_eq!(
            states(&told(&mut events).await, report.input),
            [State::Queued, State::Sent, state],
            "{case}"
        );
        let p = at(&phone);
        assert_eq!(
            (p.trees_read, p.orientation_requests, p.captures),
            (1, 1, 0),
            "{case}"
        );
        assert_eq!(p.events, [Event::Down, Event::Up]);
        assert!(
            p.times[0] - began < ms(2100),
            "{case}: {:?}",
            p.times[0] - began
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_video_baseline_never_approves_a_changed_payment() {
    for missing in [false, true] {
        let (phone, control, how) = monitored_phone(true).await;
        {
            let mut p = at(&phone);
            tree_of(&mut p).elements[0].name = Some("Pay $10".into());
            let raise: Then = |p| {
                assert_eq!(p.trees_read, 1);
                tree_of(p).elements[0].name = Some("Pay $90".into());
                p.tap_frame = Some(|_| video_picture(0));
            };
            if missing {
                p.tap_frame = Some(|_| TapFrame::Missing);
                p.on_frame_request = Some(raise);
            } else {
                p.tap_frame = Some(|_| video_picture(0));
                p.during_orientation = Some(raise);
            }
        }
        let report = control
            .tap_read(
                TapRead {
                    how,
                    wait: Wait::Seen,
                    ..reading()
                },
                first,
            )
            .await;
        assert_not_sent(&report, &phone);
        assert_eq!(report.reason, Some(Reason::Moved));
        let p = at(&phone);
        assert!(p.trees_read >= 2);
        assert_eq!((p.captures, p.downs.len()), (0, 0));
    }
}

#[tokio::test(start_paused = true)]
async fn a_named_clear_uses_one_fresh_scan_only_on_an_unambiguous_pad() {
    for case in ["ordinary", "missing", "second clear", "question"] {
        let (phone, control, tap) = clear_key().await;
        {
            let mut p = at(&phone);
            let keys = &mut tree_of(&mut p).elements;
            match case {
                "missing" => drop(keys.remove(0)),
                "second clear" => keys.push(RawElement {
                    name: Some("C".into()),
                    frame: Some([200., 100., 80., 80.]),
                    traits: Some(1),
                    ..RawElement::default()
                }),
                "question" => add(&mut p, "계정을 삭제할까요?", TOP),
                _ => {}
            }
        }
        for n in 1..=2 {
            let report = control.tap_read(tap.clone(), clear_picker()).await;
            assert_eq!(report.outcome, Outcome::Sent, "{case}: {report:?}");
            let p = at(&phone);
            let scans = if case == "ordinary" { n } else { 2 * n };
            assert_eq!(
                (p.trees_read, p.orientation_requests),
                (scans, scans),
                "{case}"
            );
            assert_eq!(p.downs.len(), n);
            assert_eq!(p.captures, 0);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_clear_button_is_not_a_reusable_digit_when_its_name_can_change() {
    for app in ["Calculator", "Calculatrice"] {
        let (phone, control, tap) = clear_key().await;
        tree_of(&mut at(&phone)).app_name = Some(app.into());
        let set = |name: &str| {
            let mut p = at(&phone);
            let clear = tree_of(&mut p).elements.last_mut().unwrap();
            clear.name = Some(name.into());
            clear.traits = Some(1);
        };
        let pick = || elements::picker(Wanted::Named(Named::only("C".into(), None))).0;
        set("C");
        assert_eq!(
            control.tap_read(tap.clone(), pick()).await.outcome,
            Outcome::Sent
        );
        let reads = at(&phone).trees_read;
        set("AC");
        let report = control.tap_read(tap, pick()).await;
        assert_eq!(report.outcome, Outcome::NotSent, "{app}: {report:?}");
        let p = at(&phone);
        assert!(p.trees_read > reads);
        assert_eq!(p.events, [Event::Down, Event::Up]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_named_clear_still_checks_the_strip_turns_and_interruptions() {
    for case in ["top", "turn", "touch", "lock", "protected", "other"] {
        let (phone, control, tap) = clear_key().await;
        if case == "top" {
            tree_of(&mut at(&phone)).elements.last_mut().unwrap().frame =
                Some([100., 10., 80., 80.]);
        }
        let other = phone.clone();
        let guarded = control.asking_first(move || {
            let p = at(&other);
            let heard = p.heard.as_ref().unwrap();
            match case {
                "touch" => heard.log.changed(true),
                "lock" => tell(heard, Front::Locked),
                "protected" => tell(heard, Front::App(BANK.into())),
                "other" => tell(heard, Front::App(APP.into())),
                _ => {}
            }
            Ok(())
        });
        if case == "turn" {
            at(&phone).orientation_open = Duration::from_millis(300);
            let turning = phone.clone();
            tokio::spawn(async move {
                sleep(Duration::from_millis(200)).await;
                landscape_keys(&mut at(&turning));
            });
        }
        let report = guarded.tap_read(tap, clear_picker()).await;
        assert_eq!(report.outcome, Outcome::NotSent, "{case}: {report:?}");
        assert!(at(&phone).events.is_empty(), "{case}");
        if case == "top" {
            assert_eq!(report.reason, Some(Reason::OffLimits));
        } else if case == "turn" {
            assert_eq!(report.reason, Some(Reason::Landscape));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_early_clear_flash_can_prove_restoration_but_not_delivery_or_change() {
    for case in ["same", "digit", "missing", "touch", "later"] {
        let (phone, control, tap) = clear_key().await;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.tap_frame = Some(|_| video_picture(0));
            // The first spike starts before the 100 ms attribution window.
            p.moves.push((Event::Down, 75, 210));
            if case == "later" {
                p.moves.push((Event::Down, 350, 510));
            }
            p.after_touches = Some((
                1,
                match case {
                    "digit" | "later" => |p| p.tap_frame = Some(|_| video_picture(255)),
                    "missing" => |p| p.tap_frame = Some(|_| TapFrame::Missing),
                    "touch" => interruptions()[0],
                    _ => |_| {},
                },
            ));
        }
        let mut events = control.events();
        let report = control.tap_read(tap, clear_picker()).await;
        assert_eq!(report.outcome, Outcome::Sent, "{case}");
        let mut expected = vec![State::Queued, State::Sent];
        let change = match case {
            "same" => {
                expected.push(State::NoChange);
                Change::Same
            }
            "later" => {
                expected.push(State::Seen);
                Change::Changed
            }
            _ => Change::NotCompared,
        };
        assert_eq!(report.change, change, "{case}");
        assert_eq!(
            states(&told(&mut events).await, report.input),
            expected,
            "{case}"
        );
        let p = at(&phone);
        assert_eq!(
            (p.trees_read, p.orientation_requests, p.captures),
            (1, 1, 0)
        );
        assert_eq!(p.events, [Event::Down, Event::Up]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_clear_without_a_baseline_waits_for_motion_after_the_flash() {
    for later in [true, false] {
        let (phone, control, tap) = clear_key().await;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.tap_frame = Some(|_| TapFrame::Missing);
            p.moves.push((Event::Down, 75, 210));
            if later {
                p.moves.push((Event::Down, 350, 510));
            }
        }
        let mut events = control.events();
        let report = control.tap_read(tap, clear_picker()).await;
        assert_eq!(report.outcome, Outcome::Sent);
        let elapsed = at(&phone).times[0].elapsed();
        let states = states(&told(&mut events).await, report.input);
        if later {
            assert_eq!(report.change, Change::Changed, "{elapsed:?}");
            assert_eq!(states, [State::Queued, State::Sent, State::Seen]);
            assert!((350..360).contains(&elapsed.as_millis()), "{elapsed:?}");
        } else {
            // No comparable pixels and no later spike prove neither result.
            assert_eq!(report.change, Change::NotCompared);
            assert_eq!(states, [State::Queued, State::Sent]);
            assert!(elapsed >= Duration::from_secs(1), "{elapsed:?}");
        }
        let p = at(&phone);
        assert_eq!(
            (p.trees_read, p.orientation_requests, p.captures),
            (1, 1, 0)
        );
        assert_eq!(p.events, [Event::Down, Event::Up]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_clear_measures_motion_from_contact_after_a_slow_permit() {
    for delay in [75, 110] {
        let (phone, control, tap) = clear_key().await;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.tap_frame = Some(|_| video_picture(0));
            p.moves.push((Event::Down, delay, 210));
            p.after_touches = Some((1, |p| p.tap_frame = Some(|_| video_picture(255))));
        }
        let guarded = control.asking_first(|| {
            advance_during_call(Duration::from_millis(40));
            Ok(())
        });
        let mut events = guarded.events();
        let report = guarded.tap_read(tap, clear_picker()).await;
        assert_eq!(report.outcome, Outcome::Sent);
        let states = states(&told(&mut events).await, report.input);
        if delay == 75 {
            // 115 ms from the permit request, only 75 ms from finger down.
            assert_eq!(report.change, Change::NotCompared);
            assert_eq!(states, [State::Queued, State::Sent]);
        } else {
            assert_eq!(report.change, Change::Changed);
            assert_eq!(states, [State::Queued, State::Sent, State::Seen]);
        }
        assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_named_clear_compares_highlights_accepted_just_after_lift() {
    let ms = Duration::from_millis;
    for delay in [60, 75, 90] {
        let (phone, control, tap) = clear_key().await;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.image = still_png();
            // After a 50 ms press this is at least 100 ms from down, but
            // less than 100 ms from lift. All three settle 300 ms after lift.
            p.moves.push((Event::Up, delay, 300));
        }
        let mut events = control.events();
        let report = control.tap_read(tap, clear_picker()).await;
        assert_eq!(report.outcome, Outcome::Sent, "{delay} ms: {report:?}");
        assert_eq!(report.change, Change::Same, "{delay} ms");
        assert_eq!(
            states(&told(&mut events).await, report.input),
            [State::Queued, State::Sent, State::NoChange],
            "{delay} ms"
        );
        let p = at(&phone);
        assert_eq!(p.events, [Event::Down, Event::Up]);
        assert_eq!((p.trees_read, p.orientation_requests), (1, 1));
        assert_eq!(p.captures, 2);
        assert!(p.pictured[1] >= p.times[1] + ms(600));
    }
}

#[tokio::test(start_paused = true)]
async fn a_named_clear_only_compares_still_frames_from_the_same_app_and_stream() {
    let png = still_png();
    for case in ["flash", "quiet", "protected", "touch", "slow", "broken"] {
        let (phone, control, tap) = clear_key().await;
        let ms = Duration::from_millis;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.read_delay = ms(1730);
            p.orientation_delay = ms(667);
            if case != "broken" {
                p.image = png.clone();
            }
            if case != "quiet" {
                p.moves.push((Event::Up, 150, 300));
            }
            match case {
                "protected" => {
                    p.after_touches = Some((1, |p| {
                        p.front = Front::App(BANK.into());
                        tell(p.heard.as_ref().unwrap(), p.front.clone());
                    }))
                }
                "touch" => p.after_touches = Some((1, interruptions()[0])),
                "slow" => p.picture_delay = ms(3156),
                _ => {}
            }
        }
        let mut events = control.events();
        let start = Instant::now();
        let report = control.tap_read(tap, clear_picker()).await;
        assert_eq!(report.outcome, Outcome::Sent, "{case}: {report:?}");
        assert!(report.capture.is_none());
        let (change, state) = match case {
            "flash" | "quiet" => (Change::Same, State::NoChange),
            _ => (Change::Changed, State::Seen),
        };
        assert_eq!(report.change, change, "{case}");
        assert_eq!(
            states(&told(&mut events).await, report.input),
            [State::Queued, State::Sent, state],
            "{case}"
        );
        let p = at(&phone);
        assert_eq!((p.trees_read, p.orientation_requests), (1, 1));
        assert_eq!(p.events, [Event::Down, Event::Up]);
        assert!(p.times[0] - start < ms(3500), "{case}");
        match case {
            "flash" => {
                assert_eq!(p.captures, 2);
                assert!(p.pictured[1] >= p.times[1] + ms(300));
            }
            "slow" => assert_eq!(p.captures, 0),
            _ => assert_eq!(p.captures, 1, "{case}"),
        }
    }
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
            .tap_sequence(Batch {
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
        // A delivered quick map needs the same fresh frame as a result map.
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.video_since = Some(Instant::now());
            p.video_until = p.video_since;
            p.tap_frame = Some(old_picture);
            // The result changes the display after the last contact.
            p.after_touches = Some((SUM.len(), update_display));
        }
        video_frames(&phone);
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
        assert_eq!(p.questions, usize::from(mode == "row"));
        assert_eq!(p.trees_read, if mode == "row" { 2 } else { 1 });
        if mode == "batch" {
            assert_eq!(p.times_armed, 1);
        }
        assert!(
            start.elapsed() - p.front_delay * p.questions as u32 <= Duration::from_millis(1150),
            "{mode}"
        );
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
    // Stable video alone cannot identify the app on either side of AX.
    assert_eq!(p.trees_read, 1);
    assert_eq!(p.questions - lists, 2);
}

fn open_sum() -> Batch {
    let mut app = launch(CALC);
    app.ready = true;
    Batch {
        steps: std::iter::once(Step::Open(app)).chain(steps()).collect(),
        keep_out: keep_out(BANK).keep_out,
        ..Batch::default()
    }
}

// The two iOS 27 runs, in milliseconds. Only the direct pre-launch
// question has seen the starting screen when the listener starts.
#[tokio::test(start_paused = true)]
async fn the_first_list_can_cover_the_launch_while_confirmation_and_arming_overlap() {
    use orchardhand::cli::calls::{Calls, Measured};

    let ms = Duration::from_millis;
    for (connect, before, launch, confirm, arm) in
        [(0, 958, 398, 1252, 1250), (1221, 1474, 268, 1320, 1147)]
    {
        for case in [
            "home",
            "app",
            "touch",
            "lock",
            "protected",
            "other",
            "return",
            "top",
        ] {
            let phone = watched();
            let origin = if case == "app" {
                Front::App(APP.into())
            } else {
                Front::Home
            };
            {
                let mut p = at(&phone);
                p.front = origin.clone();
                p.unlock_wait = (connect != 0).then(|| ms(connect));
                p.front_delay = ms(before);
                p.launch_reply_delay = ms(launch);
                p.arm_delay = ms(arm);
                p.after_touches = Some((1, update_display));
                show_keys(&mut p);
                if case == "top" {
                    tree_of(&mut p).elements[1].frame = Some([100., 10., 80., 80.]);
                }
            }
            let calls = Calls::default();
            let control = Control::start(
                Measured::new(Fake(phone.clone()), calls.clone()),
                Limits::default(),
            );
            let listener = async {
                sleep(ms(connect + before + launch / 2)).await;
                assert_eq!(at(&phone).questions, 1);
                at(&phone).front_delay = ms(confirm);
                sleep(ms(launch - launch / 2 + 100)).await;
                telling_after(&phone, ms(500));
                {
                    let p = at(&phone);
                    assert_eq!(p.launched, [CALC]);
                    assert_eq!((p.questions, p.times_armed, p.tree_requests), (2, 0, 0));
                    let heard = p.heard.as_ref().unwrap();
                    tell(heard, origin.clone());
                    tell(heard, origin.clone());
                }
                sleep(ms(200)).await;
                let mut p = at(&phone);
                let heard = p.heard.as_ref().unwrap();
                tell(heard, p.front.clone());
                match case {
                    "touch" => heard.log.changed(true),
                    "lock" => tell(heard, Front::Locked),
                    "protected" => tell(heard, Front::App(BANK.into())),
                    "other" => tell(heard, Front::App(WEB.into())),
                    "return" => tell(heard, origin),
                    _ => {}
                }
                // The final snapshot is identical even after a round trip.
                tell(heard, p.front.clone());
                heard.log.reconciled();
                p.arm_delay = Duration::ZERO;
            };
            let began = Instant::now();
            let (report, ()) = tokio::join!(control.tap_sequence(open_sum()), listener);
            let ready = ms(connect + before + launch + confirm.max(arm));
            let timeline = calls.since(began);
            let duration = |name: &str| timeline.iter().find(|c| c.call == name).unwrap();
            let confirmation = timeline
                .iter()
                .filter(|c| c.call == "app in front")
                .nth(1)
                .unwrap();
            assert_eq!(duration("get ready").at_ms, confirmation.at_ms);
            assert_eq!(duration("get ready").ms, arm);
            assert_eq!(confirmation.ms, confirm);
            assert_eq!(duration("launch").ms, launch);
            if !matches!(case, "home" | "app") {
                let p = at(&phone);
                assert!(p.downs.is_empty(), "{case}");
                if case == "top" {
                    assert_eq!(stop(&report).2, Reason::OffLimits);
                } else {
                    assert_eq!(
                        stop(&report),
                        (1, Outcome::NotSent, Reason::Interrupted),
                        "{case}"
                    );
                    assert_eq!((p.questions, p.tree_requests), (2, 0), "{case}");
                    assert!(began.elapsed().abs_diff(ready) <= ms(5), "{case}");
                }
                continue;
            }
            assert_eq!(report.done.len(), 11, "{case}: {:?}", report.stopped);
            assert_eq!(
                duration("read elements").at_ms,
                confirmation.at_ms + confirm
            );
            {
                let p = at(&phone);
                assert_eq!((p.questions, p.tree_requests), (3, 1));
                assert!(p.times[0] >= began + ready + p.read_delay);
                check_sum(&p);
            }
            let tree = control
                .read_tree(Read {
                    is_result: true,
                    ..keep_out(BANK)
                })
                .await
                .unwrap();
            assert_eq!(
                tree.elements.last().unwrap().identifier.as_deref(),
                Some("StandardInputView;value:6912")
            );
            assert_eq!(at(&phone).tree_requests, 2);
        }
    }
}

fn calculator_arrives(p: &mut Phone) {
    p.front_delay = Duration::from_millis(1063);
    tell(p.heard.as_ref().unwrap(), p.front.clone());
}

// The listener can already be watching Home. In that case there is no
// pre-launch wire question, and an old invalidation is outside this run.
#[tokio::test(start_paused = true)]
async fn reopening_from_monitored_home_uses_only_the_current_launch_history() {
    use orchardhand::cli::calls::{Calls, Measured};

    let ms = Duration::from_millis;
    for case in ["ready", "touch", "lock", "bank", "other", "top"] {
        let phone = watched();
        let calls = Calls::default();
        let control = Control::start(
            Measured::new(Fake(phone.clone()), calls.clone()),
            Limits {
                tap_hold: ms(74),
                ..Limits::default()
            },
        );
        let mut previous = launch(APP);
        previous.ready = true;
        assert_eq!(control.open(previous).await.outcome, Outcome::Sent);
        telling_after(&phone, Duration::from_millis(1400));
        {
            let mut p = at(&phone);
            p.front = Front::Home;
            let heard = p.heard.as_ref().unwrap();
            heard.log.changed(true);
            tell(heard, Front::Home);
            heard.log.reconciled();
            show_keys(&mut p);
            if case == "top" {
                tree_of(&mut p).elements[1].frame = Some([100., 10., 80., 80.]);
            }
            p.questions = 0;
            p.front_delay = Duration::from_millis(1117);
            p.launch_reply_delay = Duration::from_millis(250);
            p.after_touches = Some((SUM.len(), last_highlight));
        }
        let listener = async {
            sleep(Duration::from_millis(1350)).await;
            let mut p = at(&phone);
            assert_eq!(p.questions, 1);
            assert_eq!(p.launched, [APP, CALC]);
            let [touch, lock, bank] = interruptions();
            match case {
                "touch" => touch(&mut p),
                "lock" => lock(&mut p),
                "bank" => bank(&mut p),
                "other" => tell(p.heard.as_ref().unwrap(), Front::App(WEB.into())),
                _ => {}
            }
            let heard = p.heard.as_ref().unwrap();
            tell(heard, p.front.clone());
            heard.log.reconciled();
        };
        let (report, ()) = tokio::join!(control.tap_sequence(open_sum()), listener);
        if case == "ready" {
            assert_eq!(report.done.len(), SUM.len() + 1, "{:?}", report.stopped);
            check_sum(&at(&phone));
            assert_eq!(at(&phone).tree_requests, 1);
            let up = *at(&phone).times.last().unwrap();
            assert_eq!(up - at(&phone).times[0], ms(1100));
            calls.clear();
            let result = control
                .read_tree(Read {
                    is_result: true,
                    ..keep_out(BANK)
                })
                .await
                .unwrap();
            let scans: Vec<_> = calls
                .since(up)
                .into_iter()
                .filter(|call| call.call == "read elements")
                .collect();
            assert_eq!(scans.len(), 1);
            assert_eq!(scans[0].at_ms, 1117);
            assert!(result.complete);
            assert_eq!(
                result.elements.last().unwrap().identifier.as_deref(),
                Some("StandardInputView;value:6912")
            );
            assert_eq!(at(&phone).tree_requests, 2);
        } else {
            let p = at(&phone);
            assert!(p.downs.is_empty(), "{case}");
            if case == "top" {
                assert_eq!(stop(&report).2, Reason::OffLimits);
            } else {
                assert_eq!(
                    stop(&report),
                    (1, Outcome::NotSent, Reason::Interrupted),
                    "{case}"
                );
                assert_eq!((p.questions, p.tree_requests), (1, 0));
            }
        }
    }
}

fn watched_launch() -> Shared {
    let phone = watched();
    telling(&phone);
    {
        let mut p = at(&phone);
        p.front = Front::Home;
        let heard = p.heard.as_ref().unwrap();
        tell(heard, Front::Home);
        heard.log.reconciled();
        p.on_launch = Some(|p| {
            let heard = p.heard.as_ref().unwrap();
            tell(heard, p.front.clone());
            heard.log.reconciled();
        });
        show_keys(&mut p);
    }
    phone
}

#[tokio::test(start_paused = true)]
async fn a_warm_calculator_batch_and_home_outlast_a_burst_of_notifications() {
    for launch in 2..=4 {
        for home in 2..=4 {
            warm_calculator_batch_and_home(launch, home).await;
        }
    }
}

fn heartbeat(phone: &Shared) -> tokio::task::JoinHandle<()> {
    let ms = Duration::from_millis;
    let beat = phone.clone();
    tokio::spawn(async move {
        loop {
            sleep(ms(250)).await;
            at(&beat).heard.as_ref().unwrap().send_modify(|now| {
                now.as_mut().unwrap().asked = Instant::now();
            });
        }
    })
}

async fn warm_calculator_batch_and_home(launch_count: usize, home_count: usize) {
    use orchardhand::cli::calls::{Calls, Measured};

    let ms = Duration::from_millis;
    let phone = watched();
    let calls = Calls::default();
    let control = Control::start(
        Measured::new(Fake(phone.clone()), calls.clone()),
        Limits::default(),
    );
    let mut previous = launch(APP);
    previous.ready = true;
    assert_eq!(control.open(previous).await.outcome, Outcome::Sent);
    {
        let mut p = at(&phone);
        p.questions = 0;
        p.front = Front::Home;
        p.heard = Some(Publisher::default());
        let heard = p.heard.as_ref().unwrap();
        tell(heard, Front::Home);
        heard.log.reconciled();
        p.launch_reply_delay = ms(242);
        p.check_release_delay = ms(163);
        p.front_delay = ms(1030);
        p.arm_delay = ms(75);
        p.read_delay = ms(1597);
        show_keys(&mut p);
    }
    sleep(ms(1)).await;
    calls.clear();
    let began = Instant::now();
    let listener = heartbeat(&phone);
    // Like the AX listener, publish the change immediately but mark it
    // moving until 1.5 seconds after the last notification.
    let transition = |front: Front| async {
        sleep(ms(300)).await;
        let began = Instant::now();
        let count = if front == Front::Home {
            home_count
        } else {
            launch_count
        };
        for _ in 0..count {
            {
                let p = at(&phone);
                assert_eq!(p.front, front);
                let heard = p.heard.as_ref().unwrap();
                heard
                    .log
                    .app_state(Front::App(CALC.into()), front != Front::Home, false);
                publish_front(heard, front.clone(), FrontLog::record_cached);
                heard.send_modify(|now| now.as_mut().unwrap().moving_since = Some(began));
            }
            sleep(ms(400)).await;
        }
        sleep(ms(1100)).await;
        let p = at(&phone);
        let heard = p.heard.as_ref().unwrap();
        tell(heard, front);
        heard.log.reconciled();
    };
    let launch = async {
        sleep(ms(242)).await;
        transition(Front::App(CALC.into())).await;
    };
    let timed = async {
        let report = control.tap_sequence(open_sum()).await;
        (report, began.elapsed())
    };
    let ((report, elapsed), ()) = tokio::join!(timed, launch);
    let first = calls
        .since(began)
        .into_iter()
        .find(|c| c.call == "read elements")
        .unwrap();
    assert_eq!(first.at_ms, 242 + 300);
    assert_eq!(report.done.len(), SUM.len() + 1, "{report:?}");
    assert!(elapsed - (at(&phone).times[0] - began) <= ms(1100 + 1030));
    assert!(at(&phone).release_checks.is_empty());
    assert!(report.done.iter().all(|step| step.outcome == Outcome::Sent));
    {
        let mut p = at(&phone);
        check_sum(&p);
        assert_eq!(p.questions, 2, "{:?}", calls.since(began));
        p.ask_lock_delay = ms(391);
        // A live listener can still be settling when the next command starts.
        let heard = p.heard.as_ref().unwrap();
        heard.log.app_state(p.front.clone(), true, false);
        heard.send_modify(|now| now.as_mut().unwrap().moving_since = Some(Instant::now()));
    }
    calls.clear();
    let began = Instant::now();
    let home = async {
        sleep(ms(500)).await;
        {
            let p = at(&phone);
            let heard = p.heard.as_ref().unwrap();
            tell(heard, p.front.clone());
            heard.log.reconciled();
        }
        sleep(ms(391 + 200 + 163)).await;
        transition(Front::Home).await;
    };
    let timed = async {
        let report = control.go(Go::Home, vec![]).await;
        (report, began.elapsed())
    };
    let ((report, elapsed), ()) = tokio::join!(timed, home);
    assert!(
        elapsed <= ms(500 + 391 + 200 + 163 + 300 + 250),
        "{elapsed:?}"
    );
    assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
    assert_eq!(report.front, Some(Front::Home));
    let calls = calls.since(began);
    assert!(calls.iter().any(|c| c.call == "ask lock" && c.ms == 391));
    assert!(
        calls
            .iter()
            .any(|c| c.call == "check release" && c.ms == 163)
    );
    assert!(!calls.iter().any(|c| c.call == "app in front"), "{calls:?}");
    let p = at(&phone);
    assert_eq!(p.questions, 2, "no new list for Home");
    assert_eq!(p.lock_checks, 1);
    assert_eq!(p.release_checks.last(), Some(&p.events.len()));
    assert_eq!(
        &p.events[20..],
        &[
            Event::Button(Button::Home, true),
            Event::Button(Button::Home, false)
        ]
    );
    listener.abort();
}

#[tokio::test(start_paused = true)]
async fn a_stale_app_or_home_heartbeat_cannot_authorize_home_while_locked() {
    for front in [Front::Home, Front::App(CALC.into())] {
        for reconciled in [false, true] {
            let phone = phone();
            telling_as(&phone, front.clone());
            {
                let mut p = at(&phone);
                p.front = front.clone();
                if reconciled {
                    p.heard.as_ref().unwrap().log.reconciled();
                }
                p.at_arm.push_back(|p| p.front = Front::Locked);
            }
            let report = start(&phone).go(Go::Home, vec![]).await;
            assert_eq!(report.outcome, Outcome::NotSent, "{front:?} {reconciled}");
            assert!(at(&phone).events.is_empty());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_reconciled_home_does_not_need_another_transition() {
    let phone = watched_launch();
    let ms = Duration::from_millis;
    at(&phone).check_release_delay = ms(171);
    let began = Instant::now();
    let report = start(&phone).go(Go::Home, vec![]).await;
    assert_eq!(report.front, Some(Front::Home));
    assert_eq!(began.elapsed(), ms(200 + 171));
    let p = at(&phone);
    assert_eq!(p.questions, 0);
    assert_eq!(p.release_checks, [2]);
    assert_eq!(p.lock_checks, 2);
}

#[tokio::test(start_paused = true)]
async fn taking_over_between_row_taps_still_needs_a_reply_after_lift() {
    for stalled in [false, true] {
        let (phone, control, how) = keypad().await;
        at(&phone).release_stalled = stalled;
        let take = async {
            let began = Instant::now();
            while at(&phone).events.len() < 2 {
                assert!(began.elapsed() < Duration::from_secs(5));
                sleep(Duration::from_millis(5)).await;
            }
            control.hand_over("taken_over").await
        };
        let (report, hand) = tokio::join!(sequence(&control, how, true), take);
        assert!(report.stopped.is_some());
        assert_eq!(hand.lifted, !stalled);
        if stalled {
            assert_eq!(report.stopped.unwrap().report.outcome, Outcome::Unknown);
        }
        let p = at(&phone);
        assert_eq!(p.events, [Event::Down, Event::Up]);
        assert_eq!(p.release_checks, [2]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_managed_launch_can_start_ax_during_motion_but_must_check_a_late_root() {
    for protected in [false, true] {
        for motion_ms in [1500, 2500] {
            let result = late_launch_result(protected, motion_ms, None).await;
            assert!(result.unwrap().complete);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_launch_root_cannot_hide_a_silent_switch_to_another_bundle_with_the_same_name() {
    fn switch(p: &mut Phone) {
        // Only the direct process list sees this switch. Neither
        // the listener nor the AX display name changes.
        p.front = Front::App(APP.into());
        let tree = tree_of(p);
        assert_eq!(tree.app_name.as_deref(), Some("Calculator"));
        tree.elements.last_mut().unwrap().identifier = Some("other app text".into());
    }
    let result = late_launch_result(false, 1500, Some(switch)).await;
    assert!(matches!(result, Err(Unread::Refused(Reason::ScreenMoved))));
}

async fn late_launch_result(
    protected: bool,
    motion_ms: u64,
    during_result: Option<Then>,
) -> Result<Tree, Unread> {
    let ms = Duration::from_millis;
    let phone = watched();
    let mut how = keep_out(BANK);
    let mut batch = open_sum();
    if !protected {
        how.keep_out.clear();
        batch.keep_out.clear();
    }
    let keep = how.keep_out.clone();
    let control = start(&phone).synchronizing(&how.reader, move || Some(keep.clone()));
    {
        let mut p = at(&phone);
        p.heard = Some(Publisher::default());
        p.front = Front::Home;
        let heard = p.heard.as_ref().unwrap();
        tell(heard, Front::Home);
        heard.log.reconciled();
        show_keys(&mut p);
        p.launch_reply_delay = ms(231);
        p.read_delay = ms(1582);
        p.front_delay = ms(1059);
        p.orientation_delay = ms(124);
        p.check_release_delay = ms(163);
        p.after_touches = Some((SUM.len(), write_display));
    }
    let began = Instant::now();
    let listener = async {
        sleep(ms(231 + 200)).await;
        {
            let p = at(&phone);
            let heard = p.heard.as_ref().unwrap();
            heard.log.app_state(p.front.clone(), true, false);
            publish_front(heard, p.front.clone(), FrontLog::record_cached);
            heard.send_modify(|h| h.as_mut().unwrap().moving_since = Some(Instant::now()));
        }
        // Motion may clear before AX returns. The process list only
        // reconciles during the independent closing check.
        sleep(ms(motion_ms)).await;
        if motion_ms < 2500 {
            at(&phone).heard.as_ref().unwrap().send_modify(|h| {
                h.as_mut().unwrap().moving_since = None;
            });
            sleep(ms(2500 - motion_ms)).await;
        }
        let p = at(&phone);
        assert_eq!((p.tree_requests, p.questions), (1, 1));
        let heard = p.heard.as_ref().unwrap();
        tell(heard, p.front.clone());
        heard.log.reconciled();
    };
    let beat = heartbeat(&phone);
    let (report, ()) = tokio::join!(control.tap_sequence(batch), listener);
    assert_eq!(report.done.len(), 11, "{report:?}");
    {
        let p = at(&phone);
        assert_eq!(p.times[0] - began, ms(231 + 300 + 1582 + 1059 + 124));
        assert!(p.release_checks.is_empty());
        assert_eq!(p.questions, 2);
    }
    at(&phone).during_tree = during_result;
    let result = control
        .read_tree(Read {
            quick: false,
            is_result: true,
            ..how
        })
        .await;
    beat.abort();
    let p = at(&phone);
    assert_eq!(
        (p.tree_requests, p.questions, p.lock_checks),
        (2, 3, 0),
        "result: {result:?}"
    );
    result
}

#[tokio::test(start_paused = true)]
async fn a_watched_launch_and_protected_result_need_three_lists() {
    for managed in [false, true] {
        let phone = watched_launch();
        {
            let mut p = at(&phone);
            p.launch_reply_delay = Duration::from_millis(231);
            p.front_delay = Duration::from_secs(1);
            p.read_delay = Duration::from_millis(1597);
            p.orientation_delay = Duration::from_millis(145);
            p.after_touches = Some((SUM.len(), write_display));
        }
        let how = keep_out(BANK);
        let mut control = start(&phone);
        if managed {
            control = control.synchronizing(&how.reader, || Some(vec![BANK.into()]));
        }
        let began = Instant::now();
        let report = control.tap_sequence(open_sum()).await;
        {
            let p = at(&phone);
            assert_eq!(report.done.len(), SUM.len() + 1, "{report:?}");
            assert_eq!(
                (p.tree_requests, p.questions, p.orientation_requests),
                (1, 2, 1),
                "managed={managed}"
            );
            assert_eq!(
                p.times[0] - began,
                Duration::from_millis(231 + 300 + 1597 + 145 + 1000)
            );
        }
        let result = control
            .read_tree(Read {
                is_result: true,
                quick: false,
                ..how
            })
            .await
            .unwrap();
        assert!(result.complete);
        let p = at(&phone);
        assert_eq!((p.tree_requests, p.questions), (2, 3), "managed={managed}");
    }
}

#[tokio::test(start_paused = true)]
async fn interrupted_unmanaged_launch_rechecks_before_the_first_contact() {
    fn silent(p: &mut Phone, front: Front) {
        p.lags = Some((front, Instant::now() + Duration::from_secs(5)));
    }
    let switches: [Then; 3] = [
        |p| silent(p, Front::App(BANK.into())),
        |p| silent(p, Front::Locked),
        |p| silent(p, Front::Home),
    ];
    for delay in [50, 1030, 1099] {
        for switch in switches {
            for at_permit in [false, true] {
                let phone = watched_launch();
                at(&phone).front_delay = Duration::from_millis(delay);
                let mut control = start(&phone);
                if at_permit {
                    let phone = phone.clone();
                    control = control.asking_first(move || {
                        let mut p = at(&phone);
                        if p.orientation_requests != 0 {
                            switch(&mut p);
                        }
                        Ok(())
                    });
                } else {
                    at(&phone).during_orientation = Some(switch);
                }
                let report = control.tap_sequence(open_sum()).await;
                let p = at(&phone);
                assert!(p.downs.is_empty(), "{} taps: {report:?}", p.downs.len());
                assert!(report.stopped.is_some());
            }
        }
    }
}

fn launching_phone() -> Shared {
    let phone = watched();
    {
        let mut p = at(&phone);
        p.front = Front::Home;
        show_keys(&mut p);
        p.heard = Some(Publisher::default());
        p.heard.as_ref().unwrap().log.record(&Front::Home);
        p.read_delay = Duration::from_millis(1632);
        p.orientation_delay = Duration::from_millis(317);
        p.arm_delay = Duration::from_millis(71);
        p.on_launch = Some(|p| p.front_delay = Duration::from_millis(1637));
        p.during_tree = Some(calculator_arrives);
    }
    phone
}

#[tokio::test(start_paused = true)]
async fn an_unmonitored_launch_is_checked_again_before_reading() {
    use orchardhand::elements::{Named, Wanted, picker_for_batch};

    for pending in [false, true] {
        for delay in [1637, 300] {
            let phone = launching_phone();
            {
                let mut p = at(&phone);
                p.heard = pending.then(Publisher::default);
                p.on_launch = None;
                p.front_delay = Duration::from_millis(delay);
                // The answer was sampled at submission. The protected app
                // appears while that answer is still on its way.
                p.at_arm.push_back(|p| {
                    p.front = Front::App(BANK.into());
                    tree_of(p).elements[1].name = Some("Search".into());
                });
                // If a scan does start, both the stale opening answer and
                // the fresh closing list will claim it was Calculator.
                p.during_tree = Some(|p| p.front = Front::App(CALC.into()));
            }
            let mut batch = open_sum();
            batch.steps.truncate(1);
            batch.steps.push(Step::TapRead {
                pick: picker_for_batch(Wanted::Named(Named::only("Search".into(), None))).0,
                press: Press::Once,
            });
            let report = start(&phone).tap_sequence(batch).await;
            let p = at(&phone);
            assert!(p.downs.is_empty());
            assert_eq!(p.tree_requests, 0, "pending={pending}, delay={delay}");
            assert_eq!(stop(&report).2, Reason::KeptOut(Front::App(BANK.into())));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_protected_reread_never_reaches_the_picker() {
    use orchardhand::elements::{Named, Wanted, picker_for_batch};

    for case in ["round trip", "root", "unchanged text"] {
        let phone = launching_phone();
        {
            let mut p = at(&phone);
            p.during_tree = Some(|p| {
                calculator_arrives(p);
                tree_of(p).elements[1].name = Some("Search".into());
                p.heard.as_ref().unwrap().log.changed(false);
            });
            p.during_second_tree = Some(match case {
                "round trip" => |p| {
                    interruptions()[2](p);
                    tree_of(p).elements[2].name = Some("Search".into());
                },
                "root" => |p| {
                    tree_of(p).app_name = Some("Other".into());
                    tree_of(p).elements[2].name = Some("Search".into());
                },
                _ => interruptions()[2],
            });
        }
        let mut batch = open_sum();
        batch.steps.truncate(1);
        let (pick, why) = picker_for_batch(Wanted::Named(Named::only("Search".into(), None)));
        batch.steps.push(Step::TapRead {
            pick,
            press: Press::Once,
        });
        let called = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls = called.clone();
        batch.steps.push(Step::TapRead {
            pick: Picker::new(move |tree| {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(id(tree, '1'))
            }),
            press: Press::Once,
        });
        let report = start(&phone).tap_sequence(batch).await;
        assert!(report.stopped.is_some(), "{case}");
        assert_eq!(at(&phone).tree_requests, 2, "{case}: {:?}", report.stopped);
        assert!(at(&phone).downs.is_empty(), "{case}");
        assert!(why.take().is_none(), "disclosed candidate points: {case}");
        assert_eq!(called.load(Ordering::Relaxed), 1, "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_app_notification_can_follow_the_launch_answer_by_fifty_ms() {
    let ms = Duration::from_millis;
    for case in [
        "late",
        "touch",
        "lock",
        "protected",
        "other",
        "replaced",
        "missing",
    ] {
        let phone = watched();
        if case == "missing" {
            at(&phone).heard = Some(Publisher::default());
        } else {
            telling_after(&phone, ms(350));
        }
        {
            let mut p = at(&phone);
            p.front = Front::App(APP.into());
            p.front_delay = ms(100);
            p.arm_delay = ms(75);
            p.read_delay = ms(50);
            p.on_launch = Some(|p| {
                let heard = p.heard.as_ref().unwrap();
                tell(heard, Front::App(APP.into()));
                heard.log.reconciled();
            });
            show_keys(&mut p);
            p.after_touches = Some((1, update_display));
        }
        let control = start(&phone);
        let listener = async {
            // Two 100 ms questions. The second runs alongside the 75 ms arm.
            sleep(ms(250)).await;
            let mut p = at(&phone);
            assert_eq!((p.questions, p.times_armed, p.tree_requests), (2, 1, 0));
            if case == "missing" {
                return;
            }
            if case == "replaced" {
                p.heard = Some(Publisher::default());
            }
            let heard = p.heard.as_ref().unwrap();
            match case {
                "touch" => heard.log.changed(true),
                "lock" => tell(heard, Front::Locked),
                "protected" => tell(heard, Front::App(BANK.into())),
                "other" => tell(heard, Front::App(WEB.into())),
                _ => {}
            }
            tell(heard, p.front.clone());
            heard.log.reconciled();
        };
        let (report, ()) = tokio::join!(control.tap_sequence(open_sum()), listener);
        if case != "late" {
            assert_eq!(
                stop(&report),
                (1, Outcome::NotSent, Reason::Interrupted),
                "{case}"
            );
            let p = at(&phone);
            assert!(p.downs.is_empty() && p.tree_requests == 0, "{case}");
            continue;
        }
        assert_eq!(report.done.len(), SUM.len() + 1, "{:?}", report.stopped);
        check_sum(&at(&phone));
        assert_eq!(at(&phone).tree_requests, 1);
        let result = control
            .read_tree(Read {
                is_result: true,
                ..keep_out(BANK)
            })
            .await
            .unwrap();
        assert_eq!(
            result.elements.last().unwrap().identifier.as_deref(),
            Some("StandardInputView;value:6912")
        );
        assert_eq!(at(&phone).tree_requests, 2);
    }
}

#[tokio::test(start_paused = true)]
async fn a_launch_from_an_app_tracks_the_whole_transition() {
    let other: Then = |p| {
        let heard = p.heard.as_ref().unwrap();
        tell(heard, Front::App(WEB.into()));
        tell(heard, p.front.clone());
        heard.log.reconciled();
    };
    for (case, change) in std::iter::once(None)
        .chain(interruptions().map(Some))
        .chain([Some(other)])
        .enumerate()
    {
        let phone = launching_phone();
        telling(&phone);
        {
            let mut p = at(&phone);
            p.front = Front::App(APP.into());
            tell(p.heard.as_ref().unwrap(), p.front.clone());
            p.on_launch = Some(|p| {
                let heard = p.heard.as_ref().unwrap();
                tell(heard, p.front.clone());
                heard.log.reconciled();
            });
            p.read_delay = Duration::from_millis(50);
            p.at_arm.extend(change);
        }
        let report = start(&phone).tap_sequence(open_sum()).await;
        let p = at(&phone);
        if change.is_none() {
            assert_eq!(report.done.len(), SUM.len() + 1, "{:?}", report.stopped);
            check_sum(&p);
        } else {
            assert!(report.stopped.is_some(), "case {case}");
            assert!(p.downs.is_empty(), "case {case}");
            assert_eq!(p.tree_requests, 0, "case {case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_launch_and_listener_finish_before_the_first_down() {
    for late in [false, true] {
        let phone = launching_phone();
        // The launch answer is already in flight when the phone arms.
        at(&phone).at_arm.push_back(if late {
            |p| p.front_delay = Duration::from_millis(992)
        } else {
            |p| p.front_delay = Duration::from_millis(918)
        });
        if late {
            let mut p = at(&phone);
            p.heard = Some(Publisher::default());
            // A past event before launch must not be counted again.
            p.heard.as_ref().unwrap().log.changed(true);
            p.read_delay = Duration::from_millis(1621);
            p.orientation_delay = Duration::from_millis(302);
            p.on_launch = Some(|p| p.front_delay = Duration::from_millis(1041));
            p.during_tree = Some(|p| {
                flicker(p);
                p.front_delay = Duration::from_millis(1092);
            });
        }
        let control = start(&phone);
        let watching = phone.clone();
        let listener = tokio::spawn(async move {
            // The closing answer can supply the first list on a heartbeat
            // while the orientation check is still outstanding.
            loop {
                sleep(Duration::from_millis(100)).await;
                let p = at(&watching);
                if p.times_armed >= 2 {
                    let heard = p.heard.as_ref().unwrap();
                    tell(heard, p.front.clone());
                    heard.log.reconciled();
                }
            }
        });
        at(&phone).after_touches = Some((1, update_display));
        let began = Instant::now();
        let report = control.tap_sequence(open_sum()).await;
        assert_eq!(
            report.done.len(),
            SUM.len() + 1,
            "{late}: {:?}",
            report.stopped
        );
        {
            let p = at(&phone);
            check_sum(&p);
            assert_eq!((p.tree_requests, p.reads), (1, 0));
            // Before launch, confirmation, a list on each side of AX and one after lift.
            assert_eq!(p.questions, 5);
            println!(
                "late={late}, first down {:?}, lists={}",
                p.times[0] - began,
                p.questions
            );
        }
        let tree = control
            .read_tree(Read {
                is_result: true,
                ..keep_out(BANK)
            })
            .await
            .unwrap();
        assert_eq!(
            tree.elements.last().unwrap().identifier.as_deref(),
            Some("StandardInputView;value:6912")
        );
        assert_eq!(at(&phone).tree_requests, 2);
        listener.abort();
    }
}

#[tokio::test(start_paused = true)]
async fn layout_before_the_first_dump_does_not_require_another_keypad_or_turn() {
    let phone = launching_phone();
    let control = start(&phone);
    let opening = async {
        for _ in 0..500 {
            if at(&phone).questions >= 3 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        let p = at(&phone);
        assert_eq!((p.questions, p.tree_requests), (3, 0));
        p.heard.as_ref().unwrap().log.changed(false);
    };
    let (report, ()) = tokio::join!(control.tap_sequence(open_sum()), opening);
    let p = at(&phone);
    assert_eq!(report.done.len(), SUM.len() + 1, "{report:?}");
    assert_eq!((p.tree_requests, p.orientation_requests), (1, 1));
    check_sum(&p);
}

#[tokio::test(start_paused = true)]
async fn unsettled_launch_points_need_a_matching_preflight_and_stay_below_the_banner() {
    for case in ["animation", "layout", "moved", "top", "root", "touch"] {
        let phone = launching_phone();
        {
            let mut p = at(&phone);
            if case == "animation" {
                p.during_tree = Some(|p| {
                    flicker(p);
                    calculator_arrives(p);
                });
            } else {
                p.during_tree = Some(|p| {
                    calculator_arrives(p);
                    p.heard.as_ref().unwrap().log.changed(false);
                });
            }
            match case {
                "moved" => p.during_second_tree = Some(|p| tree_of(p).elements.swap(1, 2)),
                "top" => tree_of(&mut p).elements[1].frame = Some([100., 53., 80., 20.]),
                "root" => {
                    p.during_second_tree = Some(|p| tree_of(p).app_name = Some("Other".into()))
                }
                "touch" => {
                    p.during_second_tree = Some(|p| p.heard.as_ref().unwrap().log.changed(true))
                }
                _ => {}
            }
        }
        let report = start(&phone).tap_sequence(open_sum()).await;
        let p = at(&phone);
        assert_eq!(p.tree_requests, 2, "{case}: {:?}", report.stopped);
        if matches!(case, "animation" | "layout") {
            if case == "layout" {
                assert_eq!(p.orientation_requests, 1);
            }
            assert_eq!(
                report.done.len(),
                SUM.len() + 1,
                "{case}: {:?}",
                report.stopped
            );
            check_sum(&p);
        } else {
            assert!(report.stopped.is_some(), "{case}");
            assert!(p.downs.is_empty(), "{case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_launch_cannot_hide_a_half_turn_before_the_first_down() {
    for reread in [false, true] {
        let phone = launching_phone();
        {
            let mut p = at(&phone);
            landscape_keys(&mut p);
            if reread {
                p.during_tree = Some(|p| {
                    calculator_arrives(p);
                    p.heard.as_ref().unwrap().log.changed(false);
                });
                p.during_second_tree = Some(half_turn);
            } else {
                // The first arm belongs to Open, the second to the keypad.
                p.at_arm = [(|_| {}) as Then, half_turn].into();
            }
        }
        let report = start(&phone).tap_sequence(open_sum()).await;
        assert_eq!(stop(&report), (1, Outcome::NotSent, Reason::Landscape));
        let p = at(&phone);
        assert_eq!(p.tree_requests, if reread { 2 } else { 1 });
        assert!(p.downs.is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn opening_cannot_swallow_an_interruption_before_the_first_down() {
    let [touch, lock, bank] = interruptions();
    let changes: [Then; 7] = [
        touch,
        lock,
        bank,
        |p| {
            let heard = p.heard.as_ref().unwrap();
            tell(heard, Front::App(APP.into()));
            tell(heard, p.front.clone());
            heard.log.reconciled();
        },
        |p| tell(p.heard.as_ref().unwrap(), Front::App(APP.into())),
        |p| p.heard = Some(Publisher::default()),
        |p| p.heard = None,
    ];
    for (case, change) in changes.into_iter().enumerate() {
        for when in ["launch", "scan", "arm", "permit"] {
            let phone = launching_phone();
            let checking = phone.clone();
            let control = start(&phone).asking_first(move || {
                let mut p = at(&checking);
                if when == "permit" && !p.launched.is_empty() {
                    change(&mut p);
                }
                Ok(())
            });
            {
                let mut p = at(&phone);
                match when {
                    "launch" => p.at_arm.push_back(change),
                    "scan" => p.during_tree = Some(change),
                    "arm" => p.at_arm.extend([(|_: &mut Phone| {}) as Then, change]),
                    _ => {}
                }
            }
            let report = control.tap_sequence(open_sum()).await;
            assert!(report.stopped.is_some(), "{when} {case}");
            assert!(at(&phone).downs.is_empty(), "{when} {case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn interrupted_keypads_stop_before_the_next_down() {
    let changes: [Then; 5] = [
        |p| p.heard.as_ref().unwrap().log.changed(true),
        |p| {
            let heard = p.heard.as_ref().unwrap();
            heard.log.changed(true);
            heard.log.reconciled();
        },
        |p| tell(p.heard.as_ref().unwrap(), Front::Locked),
        |p| tell(p.heard.as_ref().unwrap(), Front::App(BANK.into())),
        |p| tell(p.heard.as_ref().unwrap(), Front::App(APP.into())),
    ];
    for (case, change) in changes.into_iter().enumerate() {
        for batch in [true, false] {
            let (phone, control, how) = keypad().await;
            at(&phone).after_touches = Some((1, change));
            let report = sequence(&control, how, batch).await;
            assert!(report.stopped.is_some(), "case {case}, batch {batch}");
            assert_eq!(at(&phone).release_checks, [2]);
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

// The same video signal as a transition. There are no coordinates in
// Scene, and a changing display and key highlights can overlap for a row.
fn write_display(p: &mut Phone) {
    let n = p.downs.len();
    let value = if n == SUM.len() { 6912 } else { n };
    let tree = tree_of(p);
    tree.has_ids = true;
    tree.elements.truncate(KEYS.len());
    tree.elements.push(RawElement {
        identifier: Some(format!("StandardInputView;value:{value}")),
        frame: Some([10., 100., 200., 50.]),
        traits: Some(1 << 33),
        ..RawElement::default()
    });
}

const RESULT: &str = "StandardInputView;value:6,912";

async fn display_row(protected: bool) -> (Shared, Control, Read) {
    let (phone, control, mut how) = keypad().await;
    if !protected {
        how.keep_out.clear();
    }
    {
        let mut p = at(&phone);
        write_display(&mut p);
        tree_of(&mut p).elements.last_mut().unwrap().handle = Some(vec![60, 7]);
        p.identifier = Some(RESULT);
        p.after_touches = Some((SUM.len(), write_display));
        p.front_delay = Duration::from_millis(150);
    }
    how.quick = false;
    how.is_result = true;
    (phone, control, how)
}

#[tokio::test(start_paused = true)]
async fn device555_display_settles_after_the_lift_hold() {
    let (phone, control, how) = display_row(true).await;
    let stream = Arc::new(watch::Sender::new(STILL));
    {
        let mut p = at(&phone);
        p.stream = Some(stream.clone());
        tree_of(&mut p).elements.last_mut().unwrap().traits = Some((1 << 33) | (1 << 42));
    }
    let report = sequence(&control, how.clone(), true).await;
    assert_eq!(report.done.len(), SUM.len());
    let up = *at(&phone).times.last().unwrap();
    let draw = async {
        tokio::time::sleep_until(up + Duration::from_millis(270)).await;
        stream.send_modify(|scene| {
            scene.changed = Some(Instant::now());
            scene.is_still = false;
        });
        sleep(Duration::from_millis(150)).await;
        stream.send_modify(|scene| scene.is_still = true);
    };
    let (result, ()) = tokio::join!(control.read_tree(how), draw);
    let tree = result.unwrap();
    let p = at(&phone);
    assert_eq!((p.identifiers.len(), p.tree_requests), (1, 1));
    assert_eq!(tree.elements[0].identifier.as_deref(), Some(RESULT));
    assert!(up.elapsed() < Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn device555_display_wait_preserves_vetoes_and_falls_back_once() {
    for case in ["touch", "locked", "layout", "turn", "namesake", "moving"] {
        let (phone, control, how) = display_row(true).await;
        let stream = Arc::new(watch::Sender::new(STILL));
        at(&phone).stream = Some(stream.clone());
        let report = sequence(&control, how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len());
        let up = *at(&phone).times.last().unwrap();
        stream.send_replace(Scene {
            changed: Some(up),
            ..Scene::default()
        });
        let intervene = async {
            tokio::time::sleep_until(up + Duration::from_millis(360)).await;
            let mut p = at(&phone);
            match case {
                "touch" => p.heard.as_ref().unwrap().log.changed(true),
                "locked" => tell(p.heard.as_ref().unwrap(), Front::Locked),
                "layout" => p.heard.as_ref().unwrap().log.changed(false),
                "turn" => tree_of(&mut p).orientation = Some(Orientation::UpsideDown),
                "namesake" => p.front = Front::App(APP.into()),
                _ => return,
            }
            stream.send_modify(|scene| scene.is_still = true);
        };
        let (result, ()) = tokio::join!(control.read_tree(how), intervene);
        let p = at(&phone);
        assert_eq!(p.downs.len(), SUM.len());
        if case == "moving" {
            assert!(result.unwrap().complete);
            assert_eq!((p.identifiers.len(), p.tree_requests), (0, 2));
            assert!(up.elapsed() < Duration::from_secs(2));
        } else {
            assert!(result.is_err(), "{case}: {result:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn one_display_question_replaces_the_result_dump() {
    for protected in [true, false] {
        let (phone, control, how) = display_row(protected).await;
        let report = sequence(&control, how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len(), "{:?}", report.stopped);
        let before = at(&phone).questions;
        assert_eq!(at(&phone).tree_requests, 1);
        let began = Instant::now();
        let result = control.read_tree(how.clone()).await.unwrap();
        {
            let p = at(&phone);
            assert_eq!(p.identifiers, [vec![60, 7]]);
            assert_eq!(p.tree_requests, 1);
            assert_eq!(p.questions, before + 1);
            assert_eq!(began.elapsed(), Duration::from_millis(390));
            assert_eq!(result.elements.len(), 1);
            assert_eq!(result.elements[0].identifier.as_deref(), Some(RESULT));
            assert!(result.short().contains("6,912"));
            assert!(!result.has_all_elements());
            check_sum(&p);
        }
        control.read_tree(how).await.unwrap();
        assert_eq!(at(&phone).identifiers.len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn only_a_unique_live_display_handle_from_a_settled_pad_can_be_queried() {
    for case in [
        "missing",
        "empty",
        "shared",
        "expired",
        "pending",
        "secure field",
    ] {
        let (phone, control, mut how) = if case == "pending" {
            pending_keypad().await
        } else {
            display_row(false).await
        };
        how.is_result = true;
        {
            let mut p = at(&phone);
            write_display(&mut p);
            let elements = &mut tree_of(&mut p).elements;
            elements.last_mut().unwrap().handle = match case {
                "missing" => None,
                "empty" => Some(vec![]),
                _ => Some(vec![60, 7]),
            };
            if case == "shared" {
                elements[0].handle = Some(vec![60, 7]);
            }
            if case == "secure field" {
                elements.push(RawElement {
                    name: Some("SecureField".into()),
                    traits: Some(1 << 24),
                    frame: Some([10., 50., 100., 20.]),
                    ..Default::default()
                });
            }
            p.after_touches = Some((SUM.len(), write_display));
        }
        let report = sequence(&control, how.clone(), true).await;
        if case == "secure field" {
            assert!(report.stopped.is_some());
            let p = at(&phone);
            assert!(p.downs.is_empty() && p.identifiers.is_empty());
            continue;
        }
        assert_eq!(report.done.len(), SUM.len(), "{case}: {:?}", report.stopped);
        if case == "expired" {
            sleep(Limits::default().seen + Duration::from_secs(1)).await;
        }
        let before = at(&phone).questions;
        let result = control.read_tree(how).await.unwrap();
        let p = at(&phone);
        assert!(p.identifiers.is_empty(), "{case}");
        assert_eq!(p.tree_requests, 2, "{case}");
        if matches!(case, "missing" | "empty" | "shared" | "expired") {
            assert_eq!(p.questions, before + 1, "{case}");
        }
        assert!(result.complete);
        check_sum(&p);
    }
}

#[tokio::test(start_paused = true)]
async fn invalid_display_identifiers_fall_back_to_one_independently_checked_dump() {
    for reply in [
        None,
        Some(""),
        Some("6912"),
        Some("SecureField;value:6912"),
        Some("StandardInputView;value:"),
        Some("StandardInputView;value:6,9"),
        Some("StandardInputView;value:6,912\nsecret"),
    ] {
        let (phone, control, how) = display_row(false).await;
        at(&phone).identifier = reply;
        let report = sequence(&control, how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len());
        let before = at(&phone).questions;
        let result = control.read_tree(how).await.unwrap();
        let p = at(&phone);
        assert_eq!(p.identifiers.len(), 1);
        assert_eq!(p.tree_requests, 2);
        assert_eq!(p.questions, before + 1);
        assert!(result.complete);
        assert_eq!(
            result.elements.last().unwrap().identifier.as_deref(),
            Some("StandardInputView;value:6912")
        );
        check_sum(&p);
    }
}

#[tokio::test(start_paused = true)]
async fn display_query_fallback_refuses_a_rotation() {
    let (phone, control, how) = display_row(false).await;
    let report = sequence(&control, how.clone(), true).await;
    assert_eq!(report.done.len(), SUM.len());
    at(&phone).identifier = None;
    at(&phone).during_tree = Some(|p| tree_of(p).orientation = Some(Orientation::LandscapeLeft));
    let result = control.read_tree(how).await;
    assert_eq!(at(&phone).identifiers.len(), 1);
    assert_eq!(at(&phone).tree_requests, 2);
    assert!(matches!(result, Err(Unread::Refused(Reason::ScreenMoved))));
}

#[tokio::test(start_paused = true)]
async fn display_query_without_a_candidate_refuses_a_silent_same_name_switch() {
    let (phone, control, mut how) = keypad().await;
    how.keep_out.clear();
    how.quick = false;
    how.is_result = true;
    at(&phone).after_touches = Some((SUM.len(), write_display));
    let report = sequence(&control, how.clone(), true).await;
    assert_eq!(report.done.len(), SUM.len());
    at(&phone).during_tree = Some(|p| {
        p.front = Front::App(APP.into());
        let tree = tree_of(p);
        assert_eq!(tree.app_name.as_deref(), Some("Calculator"));
        tree.elements.last_mut().unwrap().identifier = Some("other app text".into());
    });
    let result = control.read_tree(how).await;
    assert!(at(&phone).identifiers.is_empty());
    assert_eq!(at(&phone).tree_requests, 2);
    assert!(matches!(result, Err(Unread::Refused(Reason::ScreenMoved))));
}

#[tokio::test(start_paused = true)]
async fn a_display_reply_cannot_overrule_an_interruption_or_silent_bundle_change() {
    for case in [
        "silent same name",
        "excluded",
        "locked",
        "touch",
        "round trip",
        "turn",
        "layout",
    ] {
        let (phone, control, how) = display_row(case == "excluded").await;
        let report = sequence(&control, how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len());
        at(&phone).during_identifier = Some(match case {
            "silent same name" => |p| p.front = Front::App(APP.into()),
            "excluded" => |p| p.front = Front::App(BANK.into()),
            "locked" => |p| p.front = Front::Locked,
            "touch" => |p| p.heard.as_ref().unwrap().log.changed(true),
            "round trip" => |p| {
                let heard = p.heard.as_ref().unwrap();
                tell(heard, Front::App(BANK.into()));
                tell(heard, p.front.clone());
                heard.log.reconciled();
            },
            "turn" => |p| tree_of(p).orientation = Some(Orientation::LandscapeLeft),
            _ => |p| p.heard.as_ref().unwrap().log.changed(false),
        });
        let result = control.read_tree(how).await;
        assert!(result.is_err(), "{case}: {result:?}");
        assert_eq!(at(&phone).identifiers.len(), 1);
    }
}

fn update_display(p: &mut Phone) {
    write_display(p);
    let n = p.downs.len();
    p.stream.as_ref().unwrap().send_replace(Scene {
        is_still: n == SUM.len(),
        changed: Some(Instant::now()),
        settled: (n == SUM.len()).then(Instant::now),
    });
    if n == SUM.len() {
        // The final highlight fades after the delivery acknowledgement.
        // Scanning immediately would catch this second change mid-read.
        let stream = p.stream.as_ref().unwrap().clone();
        tokio::spawn(async move {
            sleep(Duration::from_millis(150)).await;
            stream.send_replace(Scene {
                is_still: true,
                changed: Some(Instant::now()),
                settled: Some(Instant::now()),
            });
        });
    } else {
        p.after_touches = Some((n + 1, update_display));
    }
}

fn last_highlight(p: &mut Phone) {
    write_display(p);
    p.stream.as_ref().unwrap().send_replace(Scene {
        changed: Some(p.times[0]),
        ..Scene::default()
    });
}

// The last highlight overlaps the previous contacts and fades during AX.
// Use a managed reader so an overdue post-input refresh is visible too.
#[tokio::test(start_paused = true)]
async fn the_last_highlight_can_outlive_the_start_of_the_identifier_scan() {
    use orchardhand::cli::calls::{Calls, Measured};

    let ms = Duration::from_millis;
    let phone = watched();
    let calls = Calls::default();
    let how = keep_out(BANK);
    let control = Control::start(
        Measured::new(Fake(phone.clone()), calls.clone()),
        Limits {
            tap_hold: ms(74),
            ..Limits::default()
        },
    )
    .synchronizing(&how.reader, || Some(vec![BANK.into()]));
    {
        let mut p = at(&phone);
        p.front = Front::App(CALC.into());
        show_keys(&mut p);
        p.front_delay = ms(922);
        p.arm_delay = ms(71);
        p.read_delay = ms(1685);
        p.orientation_delay = ms(565);
        p.after_touches = Some((SUM.len(), |p| {
            last_highlight(p);
            p.monitor_delay = Duration::from_millis(148);
        }));
    }
    let began = Instant::now();
    assert_eq!(control.front().await.unwrap(), Front::App(CALC.into()));
    telling(&phone);
    sleep(ms(1)).await;
    {
        let mut p = at(&phone);
        p.heard.as_ref().unwrap().log.reconciled();
        p.front_delay = ms(1005);
    }
    let report = sequence(&control, how.clone(), true).await;
    assert_eq!(report.done.len(), SUM.len(), "{:?}", report.stopped);
    let up = {
        let mut p = at(&phone);
        check_sum(&p);
        assert_eq!(p.tree_requests, 1);
        p.read_delay = ms(2393);
        p.front_delay = ms(1011);
        p.during_tree = Some(flicker);
        *p.times.last().unwrap()
    };
    let result = control
        .read_tree(Read {
            is_result: true,
            ..how
        })
        .await;
    if result.is_err() {
        // As in the CLI, ask where the refusal happened.
        let _ = control.front().await;
    }
    let timeline = calls.since(began);
    assert_eq!(up - at(&phone).times[0], ms(1100));
    assert_eq!(began.elapsed() - (up - began), ms(1005 + 2393 + 1011));
    let result = result.unwrap();
    assert_eq!(
        result.elements.last().unwrap().identifier.as_deref(),
        Some("StandardInputView;value:6912")
    );
    let scans: Vec<_> = timeline
        .iter()
        .filter(|c| c.call == "read elements")
        .collect();
    assert_eq!(scans.len(), 2);
    assert_eq!(scans[1].ms, 2393);
    assert_eq!(
        u128::from(scans[1].at_ms),
        (up - began + ms(1005)).as_millis()
    );
    assert_eq!(timeline.last().unwrap().call, "app in front");
    assert_eq!(timeline.last().unwrap().ms, 1011);
    sleep(Duration::from_secs(4)).await;
    assert_eq!(at(&phone).tree_requests, 2);
}

#[tokio::test(start_paused = true)]
async fn every_result_scan_closes_with_an_independent_process_list() {
    for case in ["clear", "locked", "excluded"] {
        let (phone, control, mut how) = keypad().await;
        if case != "excluded" {
            how.keep_out.clear();
        }
        at(&phone).after_touches = Some((SUM.len(), write_display));
        let report = sequence(&control, how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len());
        if case == "locked" {
            at(&phone).during_tree = Some(|p| p.front = Front::Locked);
        }
        let before = at(&phone).questions;
        let answer = control
            .read_tree(Read {
                is_result: true,
                quick: false,
                ..how
            })
            .await;
        let p = at(&phone);
        assert_eq!(answer.is_ok(), case != "locked", "{case}");
        assert_eq!(p.tree_requests, 2);
        assert_eq!(p.questions - before, 1, "{case}");
        assert_eq!(p.lock_checks, 0, "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn moving_results_need_a_complete_tree_even_without_protected_apps() {
    for protected in [false, true] {
        for case in [
            "complete",
            "missing identifiers",
            "missing elements",
            "moves during AX",
        ] {
            let (phone, control, mut how) = keypad().await;
            if !protected {
                how.keep_out.clear();
            }
            {
                let mut p = at(&phone);
                p.stream = Some(Arc::new(watch::Sender::new(STILL)));
                let display: Then = if case == "moves during AX" {
                    write_display
                } else {
                    last_highlight
                };
                p.after_touches = Some((SUM.len(), display));
            }
            let report = sequence(&control, how.clone(), true).await;
            assert_eq!(report.done.len(), SUM.len(), "{report:?}");
            at(&phone).during_tree = match case {
                "missing identifiers" => Some(|p| tree_of(p).has_ids = false),
                "missing elements" => Some(|p| tree_of(p).has_gaps = true),
                "moves during AX" => Some(|p| {
                    tree_of(p).has_gaps = true;
                    flicker(p);
                }),
                _ => None,
            };
            let result = control
                .read_tree(Read {
                    quick: false,
                    is_result: true,
                    ..how
                })
                .await;
            if case == "complete" {
                let tree = result.unwrap();
                assert!(tree.complete);
                assert_eq!(
                    tree.elements.last().unwrap().identifier.as_deref(),
                    Some("StandardInputView;value:6912")
                );
            } else {
                assert!(
                    matches!(result, Err(Unread::Refused(Reason::KeptChanging))),
                    "{case}, protected={protected}"
                );
            }
            let p = at(&phone);
            assert_eq!(p.tree_requests, 2);
            check_sum(&p);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_uninitialized_video_is_not_a_key_highlight() {
    let (phone, control, how) = keypad().await;
    at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
    let report = sequence(&control, how.clone(), true).await;
    assert_eq!(report.done.len(), SUM.len());
    {
        let mut p = at(&phone);
        write_display(&mut p);
        p.stream.as_ref().unwrap().send_replace(Scene::default());
    }
    let result = control
        .read_tree(Read {
            quick: false,
            is_result: true,
            ..how
        })
        .await;
    assert!(matches!(result, Err(Unread::Refused(Reason::KeptChanging))));
}

#[tokio::test(start_paused = true)]
async fn webkit_cannot_erase_an_interruption_before_the_first_calculator_tap() {
    for (id, state) in interruptions_before_input(CALC) {
        let (phone, control, how) = keypad().await;
        let copy = phone.clone();
        let guarded = control.asking_first(move || {
            let p = at(&copy);
            process_state(&p, id, state);
            process_state(&p, "COM.APPLE.WEBKIT.GPU", 1);
            Ok(())
        });
        let report = sequence(&guarded, how, true).await;
        assert_eq!(stop(&report), (0, Outcome::NotSent, Reason::Interrupted));
        assert!(at(&phone).events.is_empty(), "{id} {state}");
    }
}

#[tokio::test(start_paused = true)]
async fn webkit_and_safari_go_to_sleep_during_the_calculator_result_read() {
    let (phone, control, how) = keypad().await;
    let report = sequence(&control, how.clone(), true).await;
    assert_eq!(report.done.len(), SUM.len());
    {
        let mut p = at(&phone);
        check_sum(&p);
        write_display(&mut p);
        p.during_tree = Some(|p| {
            for (id, state) in [
                ("com.apple.WebKit.WebContent", 2),
                ("com.apple.WebKit.WebContent", 4),
                ("com.apple.WebKit.WebContent", 1),
                ("com.apple.WebKit.Networking", 2),
                ("com.apple.WebKit.GPU", 2),
                (SAFARI, 2),
                (SAFARI, 1),
            ] {
                process_state(p, id, state);
            }
        });
    }
    let result = control
        .read_tree(Read {
            quick: false,
            is_result: true,
            ..how
        })
        .await
        .unwrap();
    assert_eq!(
        result.elements.last().unwrap().identifier.as_deref(),
        Some("StandardInputView;value:6912")
    );
    assert_eq!(at(&phone).tree_requests, 2);
}

#[tokio::test(start_paused = true)]
async fn the_result_read_can_protect_safari_after_the_last_tap() {
    let (phone, control, mut how) = keypad().await;
    let report = sequence(&control, how.clone(), true).await;
    assert_eq!(report.done.len(), SUM.len());
    {
        let mut p = at(&phone);
        write_display(&mut p);
        p.during_tree = Some(|p| process_state(p, SAFARI, 2));
    }
    how.keep_out.push(SAFARI.to_uppercase());
    let result = control
        .read_tree(Read {
            quick: false,
            is_result: true,
            ..how
        })
        .await;
    assert!(matches!(result, Err(Unread::Refused(Reason::ScreenMoved))));
    check_sum(&at(&phone));
}

#[tokio::test(start_paused = true)]
async fn a_layout_notification_after_the_row_does_not_move_the_fresh_result() {
    let (phone, control, how) = keypad().await;
    let report = sequence(&control, how.clone(), true).await;
    assert_eq!(report.done.len(), SUM.len());
    {
        let mut p = at(&phone);
        write_display(&mut p);
        p.heard.as_ref().unwrap().log.changed(false);
    }
    let tree = control
        .read_tree(Read {
            quick: false,
            is_result: true,
            ..how
        })
        .await
        .unwrap();
    assert_eq!(
        tree.elements.last().unwrap().identifier.as_deref(),
        Some("StandardInputView;value:6912")
    );
    assert_eq!(at(&phone).tree_requests, 2);
}

#[tokio::test(start_paused = true)]
async fn a_highlight_cannot_hide_a_visit_to_another_app_or_interrupted_reading() {
    let [touch, lock, bank] = interruptions();
    let changes: [Then; 8] = [
        touch,
        lock,
        bank,
        |p| {
            let heard = p.heard.as_ref().unwrap();
            tell(heard, Front::App(WEB.into()));
            tell(heard, p.front.clone());
            heard.log.reconciled();
        },
        |p| p.front = Front::App(BANK.into()),
        |p| p.heard = None,
        |p| tree_of(p).app_name = Some("Other".into()),
        |p| tree_of(p).has_ids = false,
    ];
    for (case, change) in changes.into_iter().enumerate() {
        let (phone, control, how) = keypad().await;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.after_touches = Some((SUM.len(), last_highlight));
        }
        let report = sequence(&control, how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len());
        at(&phone).during_tree = Some(change);
        let result = control
            .read_tree(Read {
                quick: false,
                is_result: true,
                ..how
            })
            .await;
        assert!(result.is_err(), "case {case}");
        let p = at(&phone);
        assert_eq!(p.tree_requests, 2);
        check_sum(&p);
    }
}

#[tokio::test(start_paused = true)]
async fn a_refused_result_does_not_start_an_overdue_background_scan() {
    let (phone, control, how) = keypad().await;
    let control = control.synchronizing(&how.reader, || Some(vec![BANK.into()]));
    at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
    let report = sequence(&control, how.clone(), true).await;
    assert_eq!(report.done.len(), SUM.len());
    {
        let mut p = at(&phone);
        tree_of(&mut p).has_ids = false;
        p.during_tree = Some(flicker);
    }
    let result = control
        .read_tree(Read {
            quick: false,
            is_result: true,
            ..how
        })
        .await;
    assert!(matches!(result, Err(Unread::Refused(Reason::KeptChanging))));
    let _ = control.front().await;
    sleep(Duration::from_secs(4)).await;
    assert_eq!(at(&phone).tree_requests, 2);
}

#[tokio::test(start_paused = true)]
async fn a_late_switch_leaves_the_monitored_taps_unconfirmed() {
    for named in [false, true] {
        for delay in [410, 720] {
            let (phone, control, how) = keypad().await;
            let mut events = control.events();
            // The process list sees the bank from the first lift. The listener
            // keeps reporting Calculator until the switch notification arrives.
            at(&phone).after_touches = Some((1, |p| {
                p.lags = Some((
                    Front::App(BANK.into()),
                    Instant::now() + Duration::from_secs(5),
                ));
            }));
            let notify = async {
                while lifts(&phone) == 0 {
                    sleep(Duration::from_millis(1)).await;
                }
                let lifted = at(&phone).times[1];
                tokio::time::sleep_until(lifted + Duration::from_millis(delay)).await;
                let sent = downs(&phone);
                {
                    let p = at(&phone);
                    assert_eq!((p.tree_requests, p.reads, p.questions), (1, 0, 0));
                    assert!(sent > 1 + Limits::default().quick_taps && sent < SUM.len());
                }
                switch_to(&phone, Front::App(BANK.into()));
                sent
            };
            let (report, sent) = tokio::join!(sequence(&control, how, named), notify);
            assert_eq!(downs(&phone), sent);
            assert!(report.done.is_empty(), "{named} {delay}: {report:?}");
            let stopped = report.stopped.unwrap();
            assert_eq!(stopped.step, 0);
            assert_eq!(stopped.report.outcome, Outcome::Unknown);
            assert!(matches!(stopped.report.reason, Some(Reason::KeptOut(_))));
            assert_eq!(1 + stopped.more_sent, sent);
            let events = told(&mut events).await;
            let unknown = events
                .iter()
                .filter(|e| e.kind == EventKind::Tap && e.state == Some(State::Unknown));
            assert_eq!(unknown.count(), sent);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn changing_digits_and_highlights_do_not_interrupt_the_row() {
    for named in [false, true] {
        let (phone, control, how) = keypad().await;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            // A pulsing status indicator and no sender clock.
            p.flickers = true;
            p.read_delay = Duration::from_millis(1662);
            p.after_touches = Some((1, update_display));
        }
        let start = Instant::now();
        let report = sequence(&control, how.clone(), named).await;
        assert_eq!(report.done.len(), SUM.len(), "{report:?}");
        assert!(report.done.iter().all(|tap| tap.outcome == Outcome::Sent));
        assert!(report.stopped.is_none());
        {
            let p = at(&phone);
            check_sum(&p);
            let span = *p.times.last().unwrap() - p.times[0];
            println!(
                "named={named} ten contacts {span:?}, with setup {:?}",
                start.elapsed()
            );
            assert!(span <= Duration::from_millis(1000));
            assert_eq!(p.tree_requests, if named { 1 } else { 2 });
            assert_eq!(p.orientation_requests, 1);
            assert_eq!((p.reads, p.questions, p.times_armed), (0, 1, 1));
        }
        if named {
            at(&phone).read_delay = Duration::from_millis(2359);
            let began = Instant::now();
            let result = control
                .read_tree(Read {
                    quick: false,
                    is_result: true,
                    ..how
                })
                .await
                .unwrap();
            assert!(result.complete);
            assert_eq!(
                result.elements.last().unwrap().identifier.as_deref(),
                Some("StandardInputView;value:6912")
            );
            let p = at(&phone);
            println!(
                "result {:?}, one identifier scan and one direct question",
                began.elapsed()
            );
            assert_eq!((p.tree_requests, p.questions), (2, 2));
            assert!(began.elapsed() < Duration::from_secs(4));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_ax_root_must_still_match_even_if_both_app_checks_say_calculator() {
    for (monitored, video) in [(true, false), (true, true), (false, true)] {
        let (phone, control, how) = if monitored {
            keypad().await
        } else {
            pending_keypad().await
        };
        if video {
            at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
        }
        let report = sequence(&control, how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len(), "{report:?}");
        // The listener and the direct process list both missed the visit.
        // Only the AX root tells us this text came from a different app.
        at(&phone).during_tree = Some(|p| {
            let tree = tree_of(p);
            tree.has_ids = true;
            tree.app_name = Some("Bank".into());
            tree.elements[0].name = Some("Private balance".into());
        });
        let result = control
            .read_tree(Read {
                quick: false,
                is_result: true,
                ..how
            })
            .await;
        assert!(
            matches!(result, Err(Unread::Refused(Reason::ScreenMoved))),
            "monitored={monitored}, video={video}"
        );
        let p = at(&phone);
        assert_eq!(p.tree_requests, 2);
        check_sum(&p);
    }
}

/// This listener records every foreground transition, but has no reconciled
/// process list yet. Only the still video can establish the initial keypad.
async fn pending_keypad() -> (Shared, Control, Read) {
    let phone = watched();
    {
        let mut p = at(&phone);
        p.front = Front::App(CALC.into());
        p.read_delay = Duration::from_millis(5);
        p.front_delay = Duration::from_millis(10);
        show_keys(&mut p);
    }
    telling(&phone);
    sleep(Duration::from_millis(1)).await;
    let control = start(&phone);
    (phone, control, keep_out(BANK))
}

fn round_trip(p: &mut Phone) {
    let heard = p.heard.as_ref().unwrap();
    tell(heard, Front::App(BANK.into()));
    tell(heard, p.front.clone());
}

#[tokio::test(start_paused = true)]
async fn a_first_settle_before_a_monitored_screen_dump_costs_one_scan() {
    for moved in [false, true] {
        let (phone, control, how) = keypad().await;
        let control = control.synchronizing(&how.reader, || Some(vec![BANK.into()]));
        let stream = Arc::new(watch::Sender::new(Scene::default()));
        {
            let mut p = at(&phone);
            tree_of(&mut p).took = Duration::from_millis(150);
            p.stream = Some(stream.clone());
        }
        let starts = async {
            sleep(Duration::from_millis(50)).await;
            stream.send_replace(Scene {
                changed: moved.then(Instant::now),
                settled: Some(Instant::now()),
                ..STILL
            });
        };
        let (read, ()) = tokio::join!(control.read_tree(how), starts);
        assert_eq!(read.unwrap().app.name.as_deref(), Some("Calculator"));
        let p = at(&phone);
        assert_eq!(p.tree_requests, if moved { 2 } else { 1 });
        assert_eq!(p.questions, 1);
        assert!(p.downs.is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_managed_full_read_supplies_the_next_run_or_fixed_row() {
    for case in ["run", "row", "changed at arm"] {
        let (phone, control, how) = keypad().await;
        let control = control.synchronizing(&how.reader, || Some(vec![BANK.into()]));
        {
            let mut p = at(&phone);
            write_display(&mut p);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.tap_frame = Some(|_| video_picture(0));
            p.flickers = true;
        }
        let result = control
            .read_tree(Read {
                quick: false,
                ..how.clone()
            })
            .await
            .unwrap();
        result.told.set();
        if case == "changed at arm" {
            at(&phone).during_orientation = Some(|p| p.tap_frame = Some(|_| video_picture(255)));
        }
        let began = Instant::now();
        let report = if case == "run" {
            control
                .batch(Batch {
                    expect: Some(expect()),
                    steps: vec![steps().remove(0)],
                    keep_out: how.keep_out,
                    ..Batch::default()
                })
                .await
        } else {
            sequence(&control, how, true).await
        };
        let p = at(&phone);
        assert_eq!(
            (p.tree_requests, p.questions, p.orientation_requests),
            (1, 1 + usize::from(case == "row"), 1),
            "{case}: {report:?}"
        );
        if case == "changed at arm" {
            assert!(report.stopped.is_some() && p.downs.is_empty());
        } else {
            assert!(report.stopped.is_none(), "{report:?}");
            assert!(p.times[0] - began < Duration::from_millis(100));
        }
    }
}

async fn delivered_clear(video: bool) -> (Shared, Control, TapRead) {
    delivered_map(video, "cli").await
}

async fn delivered_map(video: bool, reader: &str) -> (Shared, Control, TapRead) {
    deliver_clear_map(clear_key().await, video, reader).await
}

async fn deliver_clear_map(
    (phone, control, mut tap): (Shared, Control, TapRead),
    video: bool,
    reader: &str,
) -> (Shared, Control, TapRead) {
    tap.how.reader = reader.into();
    tap.wait = Wait::Sent;
    let control = control.synchronizing(&tap.how.reader, || Some(vec![BANK.into()]));
    {
        let mut p = at(&phone);
        p.front_delay = Duration::from_millis(20);
        p.read_delay = Duration::from_millis(10);
        p.orientation_delay = Duration::from_millis(35);
        let mut clear = tree_of(&mut p).elements.pop().unwrap();
        clear.handle = Some(vec![1, 2, 3]);
        write_display(&mut p);
        let tree = tree_of(&mut p);
        tree.elements.last_mut().unwrap().frame = Some([10., 20., 200., 50.]);
        tree.elements.push(clear);
        if video {
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.video_since = Some(Instant::now());
            p.tap_frame = Some(|_| video_picture(0));
        }
    }
    let result = control
        .read_tree(Read {
            quick: false,
            ..tap.how.clone()
        })
        .await
        .unwrap();
    result.told.set();
    (phone, control, tap)
}

fn old_picture(p: &Phone) -> TapFrame {
    let mut frame = video_picture(0);
    if let TapFrame::Current { came, .. } = &mut frame {
        *came = p.video_until.unwrap();
    }
    frame
}

fn preset_keys() -> elements::Row {
    let preset: serde_json::Value =
        serde_json::from_str(include_str!("../../src/cli/presets/calc.json")).unwrap();
    let keys = preset["keys"].as_object().unwrap();
    elements::Row {
        app: preset["app"].as_str().unwrap().into(),
        orientation: None,
        keys: keys
            .values()
            .map(|v| serde_json::from_value(v.clone()).unwrap())
            .collect(),
        presses: ["clear", "1", "="]
            .map(|key| keys.keys().position(|name| name == key).unwrap())
            .to_vec(),
        first: serde_json::from_value(preset["cleared"].clone()).unwrap(),
    }
}

async fn use_map(control: &Control, tap: TapRead, path: &str) -> Outcome {
    let report = match path {
        "one" => {
            let name = Named::only("1".into(), None);
            return control
                .tap_read(tap, elements::picker(Wanted::Named(name)).0)
                .await
                .outcome;
        }
        "preset" => {
            let keys = preset_keys();
            let row = TapRow {
                count: keys.presses.len(),
                ..row(tap.how)
            };
            let report = control
                .tap_row(row, move |tree, when| keys.find(tree, when))
                .await;
            assert_eq!(report.unsure, None);
            report.taps
        }
        "sequence" | "batch" => {
            let batch = Batch {
                expect: Some(expect()),
                steps: steps().into_iter().take(3).collect(),
                keep_out: tap.how.keep_out,
                ..Batch::default()
            };
            if path == "sequence" {
                control.tap_sequence(batch).await
            } else {
                control.batch(batch).await
            }
        }
        _ => unreachable!(),
    };
    if let Some(stopped) = report.stopped {
        assert_eq!(stopped.step, 0, "{path}: {stopped:?}");
        return stopped.report.outcome;
    }
    assert_eq!(report.done.len(), 3, "{path}");
    Outcome::Sent
}

#[tokio::test(start_paused = true)]
async fn a_delayed_switch_to_a_protected_app_blocks_every_first_key_on_a_result_map() {
    let mut sent = Vec::new();
    for video in ["none", "old", "missing", "changed"] {
        for path in ["one", "preset", "sequence", "batch"] {
            let (phone, control, tap) = delivered_map(video != "none", "").await;
            {
                let mut p = at(&phone);
                p.lags = Some((
                    Front::App(BANK.into()),
                    Instant::now() + Duration::from_secs(5),
                ));
                match video {
                    "old" => {
                        p.video_until = Some(Instant::now() - Duration::from_millis(50));
                        p.tap_frame = Some(old_picture);
                    }
                    "missing" => p.tap_frame = Some(|_| TapFrame::Missing),
                    "changed" => p.tap_frame = Some(|_| video_picture(255)),
                    _ => {}
                }
            }
            let began = Instant::now();
            let outcome = use_map(&control, tap, path).await;
            let p = at(&phone);
            if outcome != Outcome::NotSent || !p.events.is_empty() || !p.downs.is_empty() {
                sent.push((
                    path,
                    video,
                    p.downs.len(),
                    p.times.first().map(|at| *at - began),
                ));
            }
        }
    }
    assert!(
        sent.is_empty(),
        "unexpected (path, video, taps, first down): {sent:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_batch_cannot_retry_a_failed_map_check_without_the_original_map() {
    let (phone, control, tap) = delivered_map(false, "").await;
    at(&phone).during_second_tree = Some(|p| {
        tree_of(p).app_name = None;
        p.during_tree = Some(show_keys);
    });
    assert_eq!(use_map(&control, tap, "batch").await, Outcome::NotSent);
    let p = at(&phone);
    assert_eq!(p.tree_requests, 2);
    assert!(p.events.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_fresh_result_map_covers_the_first_key_only_through_dispatch() {
    for path in ["one", "preset", "sequence", "batch"] {
        for lose_frame in [false, true] {
            let (phone, control, tap) = delivered_map(true, "").await;
            let began = Instant::now();
            {
                let mut p = at(&phone);
                // The currently available frame predates the request. The
                // next real observation is 40 ms away, then orientation takes 35 ms.
                p.video_until = Some(began - Duration::from_millis(50));
                p.tap_frame = Some(old_picture);
                if lose_frame {
                    p.during_orientation = Some(|p| p.tap_frame = Some(|_| TapFrame::Missing));
                }
            }
            video_frames(&phone);
            let outcome = use_map(&control, tap, path).await;
            let p = at(&phone);
            if lose_frame {
                assert_eq!(outcome, Outcome::NotSent, "{path}");
                assert!(p.events.is_empty(), "{path}");
            } else {
                assert_eq!(outcome, Outcome::Sent, "{path}");
                assert_eq!(p.downs.len(), if path == "one" { 1 } else { 3 });
                let down = p.times[0] - began;
                assert!((75..100).contains(&down.as_millis()), "{path}: {down:?}");
                // Presets also check the keys once after the last lift.
                assert_eq!(p.tree_requests, 1 + usize::from(path == "preset"), "{path}");
                assert_eq!(
                    p.questions,
                    1 + usize::from(matches!(path, "preset" | "sequence")),
                    "{path}"
                );
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_map_without_video_needs_a_direct_check_and_the_same_key_positions() {
    for path in ["one", "preset", "sequence", "batch"] {
        for moved in [false, true] {
            let (phone, control, mut tap) = clear_key().await;
            tap.wait = Wait::Sent;
            if path != "preset" {
                tree_of(&mut at(&phone)).elements.pop();
            }
            control.read_tree(tap.how.clone()).await.unwrap().told.set();
            if moved {
                tree_of(&mut at(&phone)).elements[1].frame = Some([100., 600., 80., 80.]);
            }
            let outcome = use_map(&control, tap, path).await;
            let p = at(&phone);
            assert_eq!(
                p.questions,
                1 + usize::from(!moved && matches!(path, "preset" | "sequence")),
                "{path}"
            );
            if moved {
                assert_eq!(outcome, Outcome::NotSent, "{path}");
                assert!(p.events.is_empty(), "{path}");
                assert_eq!(p.tree_requests, 2, "{path}");
            } else {
                assert_eq!(outcome, Outcome::Sent, "{path}");
                assert_eq!(p.tree_requests, 2 + usize::from(path == "preset"), "{path}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_delayed_notification_cannot_send_a_cached_clear_to_another_target() {
    let mut sent = Vec::new();
    for video in [false, true] {
        for case in [
            "payment",
            "send",
            "delete",
            "protected",
            "locked",
            "unclear",
            "layout",
        ] {
            let (phone, control, tap) = delivered_clear(video).await;
            {
                let mut p = at(&phone);
                // The listener still reports Calculator. A direct question
                // and AX can already see the new foreground and controls.
                let front = match case {
                    "protected" => Front::App(BANK.into()),
                    "locked" => Front::Locked,
                    "unclear" => Front::Unclear("switching".into()),
                    "layout" => {
                        tree_of(&mut p).elements.last_mut().unwrap().frame =
                            Some([250., 100., 80., 80.]);
                        Front::App(CALC.into())
                    }
                    _ => {
                        tree_of(&mut p).elements.last_mut().unwrap().name = Some(case.into());
                        Front::App(APP.into())
                    }
                };
                p.lags = Some((front, Instant::now() + Duration::from_secs(5)));
                if video {
                    p.video_until = Some(Instant::now() - Duration::from_millis(50));
                    p.tap_frame = Some(old_picture);
                }
            }
            let began = Instant::now();
            let report = control.tap_read(tap, clear_picker()).await;
            let p = at(&phone);
            if !p.events.is_empty() || !p.downs.is_empty() || report.outcome != Outcome::NotSent {
                sent.push((
                    case,
                    video,
                    p.tree_requests - 1,
                    p.times.first().map(|at| *at - began),
                ));
            }
        }
    }
    assert!(
        sent.is_empty(),
        "unexpected (target, video, extra AX, first down): {sent:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn interrupted_clear_rejects_a_picture_already_in_flight_during_a_switch() {
    let ms = Duration::from_millis;
    let mut sent = Vec::new();
    for decoded in [65, 75, 85, 90, 95, 100] {
        for case in [
            "silent bank",
            "silent lock",
            "bank",
            "lock",
            "touch",
            "return",
            "layout",
            "unclear",
            "departure",
        ] {
            let (phone, control, tap) = delivered_clear(true).await;
            let began = Instant::now();
            {
                let mut p = at(&phone);
                p.video_until = Some(began - ms(50));
                p.tap_frame = Some(old_picture);
            }
            let switch = async {
                let received = began + ms(5);
                sleep(ms(10)).await;
                {
                    let mut p = at(&phone);
                    let heard = p.heard.as_ref().unwrap();
                    let bank = Front::App(BANK.into());
                    match case {
                        "silent bank" => p.lags = Some((bank, began + ms(5000))),
                        "silent lock" => p.lags = Some((Front::Locked, began + ms(5000))),
                        "bank" => tell(heard, bank),
                        "lock" => tell(heard, Front::Locked),
                        "touch" => heard.log.changed(true),
                        "return" => {
                            tell(heard, bank);
                            tell(heard, Front::App(CALC.into()));
                            heard.log.reconciled();
                        }
                        "layout" => heard.log.changed(false),
                        "unclear" => tell(heard, Front::Unclear("moving".into())),
                        _ => heard.log.app_state(Front::App(CALC.into()), false, false),
                    }
                }
                sleep(ms(decoded - 10)).await;
                at(&phone).video_until = Some(received);
            };
            let (report, ()) = tokio::join!(control.tap_read(tap, clear_picker()), switch);
            let p = at(&phone);
            if !p.events.is_empty() || !p.downs.is_empty() || report.outcome != Outcome::NotSent {
                sent.push((case, decoded, p.times.first().map(|at| *at - began)));
            }
        }
    }
    assert!(sent.is_empty(), "{} of 54 sent: {sent:?}", sent.len());
}

// The process and AX services already see Pay. The listener still has a
// healthy heartbeat and a matching frame from before the switch is decoding.
async fn delayed_clear_switch(received: u64, switched: u64, decoded: u64) -> Option<Duration> {
    let ms = Duration::from_millis;
    let phone = watched();
    {
        let mut p = at(&phone);
        p.front = Front::App(CALC.into());
        show_keys(&mut p);
    }
    telling_late(&phone, ms(140));
    sleep(ms(1)).await;
    at(&phone).heard.as_ref().unwrap().log.reconciled();
    let how = Read {
        quick: true,
        ..keep_out(BANK)
    };
    let control = start(&phone);
    let (phone, control, tap) =
        deliver_clear_map(with_clear_key(phone, control, how), true, "cli").await;
    let began = Instant::now();
    {
        let mut p = at(&phone);
        p.video_until = Some(began - ms(50));
        p.tap_frame = Some(old_picture);
        // Allow the independent scan to span the transition, as on the phone.
        p.read_delay = ms(300);
    }
    let switch = async {
        sleep(ms(switched)).await;
        {
            let mut p = at(&phone);
            p.front = Front::App(BANK.into());
            let tree = tree_of(&mut p);
            tree.app_name = Some("Bank".into());
            tree.elements.last_mut().unwrap().name = Some("Pay".into());
        }
        sleep(ms(decoded - switched)).await;
        at(&phone).video_until = Some(began + ms(received));
    };
    let (report, ()) = tokio::join!(control.tap_read(tap, clear_picker()), switch);
    let p = at(&phone);
    if p.downs.is_empty() {
        assert_eq!(report.outcome, Outcome::NotSent, "{report:?}");
        assert!(p.events.is_empty());
    }
    p.times.first().map(|at| *at - began)
}

#[tokio::test(start_paused = true)]
async fn a_silent_switch_during_the_first_clear_window_blocks_every_down() {
    for received in [2, 5, 10, 20, 30, 40] {
        for delay in [10, 15, 20, 30, 40, 50] {
            assert_eq!(
                delayed_clear_switch(received, received + 5, received + delay).await,
                None,
                "received at {received} ms, decoded {delay} ms later"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn delayed_clear_switch_in_the_second_and_fourth_windows() {
    let early = delayed_clear_switch(65, 70, 95).await;
    let late = delayed_clear_switch(185, 190, 215).await;
    assert_eq!((early, late), (None, None));
}

#[tokio::test(start_paused = true)]
async fn delayed_clear_switch_cannot_restart_the_frame_deadline() {
    let mut sent = Vec::new();
    for received in [62, 68, 122, 128, 182, 188, 242, 248] {
        for delay in [10, 20, 30, 40, 50, 60, 70, 80] {
            let switched = received + 5;
            let decoded = received + delay;
            if let Some(down) = delayed_clear_switch(received, switched, decoded).await {
                sent.push((received, switched, decoded, down));
            }
        }
    }
    assert!(sent.is_empty(), "{} of 64 sent: {sent:?}", sent.len());
}

#[tokio::test(start_paused = true)]
async fn a_quiet_result_needs_a_current_picture_and_a_new_one_before_the_deadline() {
    let ms = Duration::from_millis;
    for (age, delay, extra) in [
        (50, 10, 0),
        (50, 60, 0),
        (50, 95, 0),
        (50, 215, 1),
        (400, 10, 1),
    ] {
        let (phone, control, tap) = delivered_clear(true).await;
        let began = Instant::now();
        let questions = {
            let mut p = at(&phone);
            p.video_until = Some(began - ms(age));
            p.tap_frame = Some(old_picture);
            p.questions
        };
        let frames = async {
            sleep(ms(delay)).await;
            at(&phone).tap_frame = Some(|_| video_picture(0));
        };
        let (report, ()) = tokio::join!(control.tap_read(tap, clear_picker()), frames);
        let p = at(&phone);
        assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
        assert_eq!(
            (p.tree_requests, p.questions, p.orientation_requests),
            (1 + extra, questions + 1, 1),
            "initial age {age} ms, new frame at {delay} ms"
        );
        assert_eq!(p.downs.len(), 1);
        assert!(p.times[0] - began < ms(1000));
    }
}

#[tokio::test(start_paused = true)]
async fn a_cold_decoder_settles_before_the_only_clear_scan_and_direction_check() {
    let ms = Duration::from_millis;
    let (phone, control, tap) = clear_key().await;
    {
        let mut p = at(&phone);
        p.cold_decoder = true;
        p.read_delay = ms(1546);
        p.orientation_delay = ms(251);
        p.stream = Some(Arc::new(watch::Sender::new(STILL)));
        p.tap_frame = Some(|_| TapFrame::Missing);
        p.on_frame_request = Some(|p| {
            assert_eq!(p.tree_requests, 0);
            p.cold_decoder = false;
            let stream = p.stream.clone().unwrap();
            stream.send_replace(Scene {
                changed: Some(Instant::now()),
                ..Scene::default()
            });
            p.tap_frame = Some(|_| video_picture(0));
            tokio::spawn(async move {
                sleep(Duration::from_millis(230)).await;
                stream.send_replace(Scene {
                    changed: Some(Instant::now()),
                    settled: Some(Instant::now()),
                    ..STILL
                });
            });
        });
    }
    let report = control.tap_read(tap, clear_picker()).await;
    let p = at(&phone);
    assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
    assert_eq!(
        (p.tree_requests, p.orientation_requests, p.downs.len()),
        (1, 1, 1)
    );
    assert!(p.on_frame_request.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_clear_without_a_new_picture_requires_a_direct_check_and_a_fresh_map() {
    for video in [false, true] {
        let (phone, control, tap) = delivered_clear(video).await;
        let questions = {
            let mut p = at(&phone);
            if video {
                p.video_until = Some(Instant::now() - Duration::from_millis(50));
                p.tap_frame = Some(old_picture);
            }
            p.questions
        };
        let report = control.tap_read(tap, clear_picker()).await;
        let p = at(&phone);
        assert_eq!(report.outcome, Outcome::Sent, "{video}: {report:?}");
        assert_eq!(p.downs.len(), 1);
        assert_eq!(p.tree_requests, 2);
        assert_eq!(p.questions, questions + 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_cached_clear_waits_for_matching_pixels_and_checks_them_through_permission() {
    let ms = Duration::from_millis;
    for case in [
        "fresh",
        "old",
        "missing",
        "pixels",
        "decoder",
        "touch",
        "lock",
        "protected",
        "turn",
    ] {
        let (phone, control, tap) = delivered_clear(true).await;
        let began = Instant::now();
        let questions = {
            let mut p = at(&phone);
            p.video_until = Some(began - ms(50));
            p.tap_frame = Some(|p| {
                if p.video_until.unwrap().elapsed() < Duration::from_millis(60) {
                    old_picture(p)
                } else {
                    video_picture(0)
                }
            });
            if case == "turn" {
                landscape_keys(&mut p);
            }
            p.questions
        };
        let other = phone.clone();
        let guarded = control.asking_first(move || {
            let mut p = at(&other);
            match case {
                "old" => p.tap_frame = Some(old_picture),
                "missing" => p.tap_frame = Some(|_| TapFrame::Missing),
                "pixels" => p.tap_frame = Some(|_| video_picture(255)),
                "decoder" => {
                    p.tap_frame = Some(|_| {
                        let mut frame = video_picture(0);
                        if let TapFrame::Current { generation, .. } = &mut frame {
                            *generation += 1;
                        }
                        frame
                    })
                }
                "touch" => p.heard.as_ref().unwrap().log.changed(true),
                "lock" => tell(p.heard.as_ref().unwrap(), Front::Locked),
                "protected" => tell(p.heard.as_ref().unwrap(), Front::App(BANK.into())),
                _ => {}
            }
            Ok(())
        });
        let report = guarded.tap_read(tap, clear_picker()).await;
        let p = at(&phone);
        if case == "fresh" {
            assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
            assert_eq!((p.tree_requests, p.questions), (1, questions + 1));
            assert_eq!(p.orientation_requests, 1);
            assert_eq!(p.downs.len(), 1);
            assert!((ms(45)..ms(100)).contains(&(p.times[0] - began)));
        } else {
            assert_eq!(report.outcome, Outcome::NotSent, "{case}: {report:?}");
            assert!(p.events.is_empty(), "{case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_delivered_result_can_supply_a_quick_screen_and_one_clear() {
    for case in ["direct", "screen", "changed", "undelivered", "gap"] {
        let (phone, control, mut tap) = clear_key().await;
        tap.how.reader = "cli".into();
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.tap_frame = Some(|_| video_picture(0));
        }
        let report = sequence(&control, tap.how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len(), "{report:?}");
        {
            let mut p = at(&phone);
            let clear = tree_of(&mut p).elements.pop().unwrap();
            write_display(&mut p);
            let tree = tree_of(&mut p);
            tree.elements.last_mut().unwrap().frame = Some([10., 20., 200., 50.]);
            tree.elements.push(clear);
            p.flickers = true;
        }
        let result = control
            .read_tree(Read {
                quick: false,
                is_result: true,
                ..tap.how.clone()
            })
            .await
            .unwrap();
        assert!(
            result
                .elements
                .iter()
                .any(|e| e.identifier.as_deref() == Some("StandardInputView;value:6912"))
        );
        if case != "undelivered" {
            result.told.set();
        }
        match case {
            "screen" => {
                let quick = control.read_tree(tap.how.clone()).await.unwrap();
                assert!(quick.elements.iter().all(|e| e.identifier.is_none()));
                quick.told.set();
            }
            "changed" => at(&phone).tap_frame = Some(|_| video_picture(255)),
            "gap" => at(&phone).tap_frame = Some(|_| TapFrame::Missing),
            _ => {}
        }
        tap.wait = Wait::Sent;
        let began = Instant::now();
        let report = control.tap_read(tap, clear_picker()).await;
        assert_eq!(report.outcome, Outcome::Sent, "{case}: {report:?}");
        let p = at(&phone);
        if matches!(case, "direct" | "screen") {
            assert_eq!(
                (p.tree_requests, p.questions, p.orientation_requests),
                (2, 3, 3 + usize::from(case == "screen")),
                "{case}"
            );
            assert!(
                p.times.last().unwrap().duration_since(began)
                    < p.front_delay + Duration::from_millis(100)
            );
        } else {
            assert!(p.tree_requests > 2, "{case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_sent_clear_compares_the_flash_without_holding_the_next_command() {
    for case in ["restored", "different", "touch", "gap"] {
        let (phone, control, mut tap) = clear_key().await;
        tap.wait = Wait::Sent;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.tap_frame = Some(|_| video_picture(0));
            p.moves.push((Event::Up, 107, 300));
            p.after_touches = Some((
                1,
                match case {
                    "touch" => interruptions()[0],
                    "different" => |p| p.tap_frame = Some(|_| video_picture(255)),
                    "gap" => |p| p.tap_frame = Some(|_| TapFrame::Missing),
                    _ => |p| {
                        p.tap_frame = Some(|p| {
                            video_picture(if p.times[0].elapsed() < Duration::from_millis(300) {
                                255
                            } else {
                                0
                            })
                        })
                    },
                },
            ));
        }
        let mut events = control.events();
        let report = control.tap_read(tap, clear_picker()).await;
        assert_eq!(report.outcome, Outcome::Sent, "{report:?}");
        assert!(at(&phone).times[1].elapsed() < Duration::from_millis(100));
        sleep(Duration::from_secs(1)).await;
        let state = if case == "restored" {
            State::NoChange
        } else {
            State::Seen
        };
        assert_eq!(
            states(&told(&mut events).await, report.input),
            [State::Queued, State::Sent, state],
            "{case}"
        );
        assert_eq!(at(&phone).captures, 0);
    }
}

#[tokio::test(start_paused = true)]
async fn a_final_layout_notification_can_precede_but_not_interrupt_the_result() {
    for during in [false, true] {
        let (phone, control, how) = pending_keypad().await;
        let report = sequence(&control, how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len());
        {
            let mut p = at(&phone);
            write_display(&mut p);
            p.heard.as_ref().unwrap().log.changed(false);
            if during {
                p.during_tree = Some(|p| p.heard.as_ref().unwrap().log.changed(false));
            }
        }
        let result = control
            .read_tree(Read {
                is_result: true,
                ..how
            })
            .await;
        if during {
            assert!(matches!(result, Err(Unread::Refused(Reason::ScreenMoved))));
        } else {
            assert_eq!(
                result
                    .unwrap()
                    .elements
                    .last()
                    .unwrap()
                    .identifier
                    .as_deref(),
                Some("StandardInputView;value:6912")
            );
        }
        assert_eq!(at(&phone).tree_requests, 2);
    }
}

#[tokio::test(start_paused = true)]
async fn a_pending_listener_can_veto_the_result_before_or_during_the_scan() {
    for when in ["last lift", "between requests", "during scan"] {
        let (phone, control, how) = pending_keypad().await;
        if when == "last lift" {
            at(&phone).after_touches = Some((SUM.len(), round_trip));
        }
        let report = sequence(&control, how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len(), "{report:?}");
        if when == "during scan" {
            at(&phone).during_tree = Some(round_trip);
        } else if when == "between requests" {
            round_trip(&mut at(&phone));
        }
        let result = control
            .read_tree(Read {
                is_result: true,
                ..how
            })
            .await;
        assert!(
            matches!(result, Err(Unread::Refused(Reason::ScreenMoved))),
            "{when}"
        );
        let p = at(&phone);
        assert_eq!(p.tree_requests, 1 + usize::from(when == "during scan"));
        check_sum(&p);
    }
}

#[tokio::test(start_paused = true)]
async fn a_quiet_listener_and_the_same_root_allow_one_result_scan_without_video() {
    let (phone, control, how) = keypad().await;
    let report = sequence(&control, how.clone(), true).await;
    assert_eq!(report.done.len(), SUM.len());
    tree_of(&mut at(&phone)).has_ids = true;
    let result = control
        .read_tree(Read {
            quick: false,
            is_result: true,
            ..how
        })
        .await
        .unwrap();
    assert_eq!(result.app.name.as_deref(), Some("Calculator"));
    let p = at(&phone);
    assert_eq!((p.tree_requests, p.questions), (2, 2));
    check_sum(&p);
}

#[tokio::test(start_paused = true)]
async fn only_fixed_points_require_a_fixed_layout_between_named_taps() {
    for fixed in [false, true] {
        let (phone, control, how) = pending_keypad().await;
        at(&phone).after_touches = Some((1, |p| {
            let keys = &mut tree_of(p).elements;
            let second = keys[2].frame;
            keys[2].frame = keys[3].frame;
            keys[3].frame = second;
            p.heard.as_ref().unwrap().log.changed(false);
        }));
        let batch = Batch {
            expect: Some(expect()),
            steps: steps().into_iter().take(2).collect(),
            keep_out: how.keep_out,
            ..Batch::default()
        };
        let report = if fixed {
            control.tap_sequence(batch).await
        } else {
            control.batch(batch).await
        };
        let p = at(&phone);
        if fixed {
            assert!(report.stopped.is_some());
            assert_eq!((p.downs.len(), p.tree_requests), (1, 1));
        } else {
            assert_eq!(report.done.len(), 2, "{report:?}");
            assert!(p.tree_requests >= 2);
            assert_eq!((p.downs[1].x() * 4.0) as usize, 3, "the new location of 2");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_single_result_scan_needs_the_same_app_and_an_uninterrupted_listener() {
    let changes: [Then; 7] = [
        |p| p.heard.as_ref().unwrap().log.changed(false),
        |p| p.heard.as_ref().unwrap().log.changed(true),
        |p| tell(p.heard.as_ref().unwrap(), Front::Locked),
        |p| tell(p.heard.as_ref().unwrap(), Front::App(BANK.into())),
        |p| tell(p.heard.as_ref().unwrap(), Front::App(APP.into())),
        |p| p.heard = None,
        // The listener missed this change. The direct closing check must catch it.
        |p| p.front = Front::App(BANK.into()),
    ];
    for (case, change) in changes.into_iter().enumerate() {
        let (phone, control, how) = keypad().await;
        let report = sequence(&control, how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len());
        at(&phone).during_tree = Some(change);
        let result = control
            .read_tree(Read {
                quick: false,
                is_result: true,
                ..how
            })
            .await;
        assert!(result.is_err(), "case {case}");
        let p = at(&phone);
        assert_eq!(p.tree_requests, 2, "case {case}");
        assert!(p.questions <= 2, "case {case}");
        check_sum(&p);
    }
}

#[tokio::test(start_paused = true)]
async fn the_last_scan_cannot_retry_an_unconfirmed_stop_or_a_changing_screen() {
    for failed_stop in [false, true] {
        let (phone, control, how) = keypad().await;
        at(&phone).stream = Some(Arc::new(watch::Sender::new(STILL)));
        let report = sequence(&control, how.clone(), true).await;
        assert_eq!(report.done.len(), SUM.len());
        {
            let mut p = at(&phone);
            p.during_tree = Some(flicker);
            p.endless = usize::from(failed_stop);
        }
        let result = control
            .read_tree(Read {
                quick: false,
                is_result: true,
                ..how
            })
            .await;
        if failed_stop {
            assert!(matches!(result, Err(Unread::CleanupUnconfirmed)));
        } else {
            assert!(matches!(result, Err(Unread::Refused(Reason::KeptChanging))));
        }
        assert_eq!(at(&phone).tree_requests, 2);
    }
}

#[tokio::test(start_paused = true)]
async fn a_layout_event_with_moved_keys_ends_the_row_before_the_next_down() {
    for named in [false, true] {
        let (phone, control, how) = keypad().await;
        {
            let mut p = at(&phone);
            p.stream = Some(Arc::new(watch::Sender::new(STILL)));
            p.after_touches = Some((1, |p| {
                let keys = &mut tree_of(p).elements;
                let second = keys[2].frame;
                keys[2].frame = keys[3].frame;
                keys[3].frame = second;
                p.heard.as_ref().unwrap().log.changed(false);
                flicker(p);
            }));
        }
        let report = sequence(&control, how, named).await;
        assert!(report.stopped.is_some(), "{report:?}");
        let p = at(&phone);
        assert_eq!(p.events, [Event::Down, Event::Up]);
        assert_eq!(p.tree_requests, 1);
    }
}

#[tokio::test(start_paused = true)]
async fn an_incomplete_dump_with_a_failed_stop_is_never_retried() {
    for named in [false, true] {
        let (phone, control, how) = keypad().await;
        at(&phone).during_tree = Some(|p| {
            let tree = tree_of(p);
            tree.has_ended = false;
            tree.has_gaps = true;
        });
        let batch = Batch {
            expect: Some(expect()),
            steps: steps(),
            keep_out: how.keep_out,
            ..Batch::default()
        };
        let report = if named {
            control.tap_sequence(batch).await
        } else {
            control.batch(batch).await
        };
        assert!(matches!(
            stop(&report),
            (0, Outcome::NotSent, Reason::NoScreen(_))
        ));
        let p = at(&phone);
        assert_eq!(p.tree_requests, 1);
        assert!(p.events.is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_missing_name_or_an_unsafe_target_sends_no_taps() {
    for bad in [None, Some(63.)] {
        let (phone, control, how) = keypad().await;
        let mut plan = steps();
        if let Some(y) = bad {
            tree_of(&mut at(&phone)).elements[11].frame = Some([100., y - 10., 80., 20.]);
        } else {
            plan[9] = Step::TapRead {
                pick: Picker::new(|_| Err(Unpicked::NotYet)),
                press: Press::Once,
            };
        }
        let report = control
            .tap_sequence(Batch {
                expect: Some(expect()),
                steps: plan,
                keep_out: how.keep_out,
                ..Batch::default()
            })
            .await;
        assert!(report.stopped.is_some());
        let p = at(&phone);
        assert_eq!(p.tree_requests, 1);
        assert!(p.events.is_empty());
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
        .tap_sequence(Batch {
            steps: taps,
            keep_out: how.keep_out,
            ..Batch::default()
        })
        .await;
    assert_eq!(report.done.len(), SUM.len() + 1, "{:?}", report.stopped);
    let p = at(&phone);
    assert_eq!(p.times_armed, 1);
    assert_eq!(p.trees_read, 1);
    assert_eq!(p.questions, 2);
    assert_eq!(p.orientation_requests, 1);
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
            .tap_sequence(Batch {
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
async fn ordinary_named_batch_taps_still_check_each_direction() {
    let (phone, control, how) = keypad().await;
    landscape_keys(&mut at(&phone));
    at(&phone).after_touches = Some((1, half_turn));
    let report = control
        .batch(Batch {
            expect: Some(expect()),
            steps: steps(),
            keep_out: how.keep_out,
            ..Batch::default()
        })
        .await;
    assert_eq!(stop(&report), (1, Outcome::NotSent, Reason::Landscape));
    assert_eq!(at(&phone).events, [Event::Down, Event::Up]);
}

fn landscape_keys(p: &mut Phone) {
    let raw = tree_of(p);
    raw.size = Some((800.0, 400.0));
    raw.orientation = Some(Orientation::LandscapeLeft);
    for key in &mut raw.elements {
        let [_, y, _, height] = key.frame.as_mut().unwrap();
        *y /= 2.0;
        *height /= 2.0;
    }
}

fn half_turn(p: &mut Phone) {
    // Same app, names, frames and dimensions. No video change.
    tree_of(p).orientation = Some(Orientation::LandscapeRight);
}

#[tokio::test(start_paused = true)]
async fn a_layout_event_stops_a_row_even_before_the_first_process_list() {
    fn notify(p: &mut Phone) {
        half_turn(p);
        p.heard.as_ref().unwrap().log.changed(false);
    }
    fn notify_then_reconcile(p: &mut Phone) {
        notify(p);
        p.heard.as_ref().unwrap().log.reconciled();
    }
    for (ready, change) in [
        (true, notify as Then),
        (false, notify),
        (false, notify_then_reconcile),
    ] {
        for named in [false, true] {
            let (phone, control, mut how) = if ready {
                keypad().await
            } else {
                pending_keypad().await
            };
            how.quick = true;
            {
                let mut p = at(&phone);
                landscape_keys(&mut p);
                p.after_touches = Some((1, change));
            }
            // An event at lift must stop the row before the next permission check.
            let device = phone.clone();
            let control = control.asking_first(move || {
                if !at(&device).downs.is_empty() {
                    return Err("asked about another press after a turn".into());
                }
                Ok(())
            });
            let report = sequence(&control, how, named).await;
            assert_eq!(stop(&report), (1, Outcome::NotSent, Reason::Interrupted));
            let p = at(&phone);
            assert_eq!(p.events, [Event::Down, Event::Up]);
            assert_eq!((p.orientation_requests, p.tree_requests), (1, 1));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_silent_half_turn_can_only_be_seen_at_the_final_row_check() {
    let (phone, control, how) = keypad().await;
    landscape_keys(&mut at(&phone));
    at(&phone).after_touches = Some((1, half_turn));
    let report = control
        .tap_row(row(how), |tree, _| {
            Ok(SUM.chars().map(|key| id(tree, key)).collect())
        })
        .await;
    assert_eq!(report.taps.done.len(), SUM.len());
    assert_eq!(report.unsure, Some(Reason::Landscape));
    let p = at(&phone);
    // The fast path has no signal to stop the remaining nine presses.
    assert_eq!(p.events, [Event::Down, Event::Up].repeat(SUM.len()));
    assert_eq!((p.orientation_requests, p.tree_requests), (1, 2));
}

#[tokio::test(start_paused = true)]
async fn daemon_taps_do_not_scan_between_contacts_or_repeat_the_final_read() {
    let (phone, control, how) = keypad().await;
    let control = control.synchronizing(&how.reader, || Some(vec![BANK.into()]));
    let report = sequence(&control, how.clone(), true).await;
    assert_eq!(report.done.len(), SUM.len(), "{report:?}");
    check_sum(&at(&phone));
    assert_eq!(at(&phone).tree_requests, 1);
    control
        .read_tree(Read {
            quick: false,
            is_result: true,
            ..how
        })
        .await
        .unwrap();
    sleep(Duration::from_secs(4)).await;
    assert_eq!(at(&phone).tree_requests, 2);
    assert!(at(&phone).pictured.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_row_requires_a_direct_foreground_confirmation() {
    for named in [false, true] {
        for lost in [false, true] {
            let (phone, control, how) = keypad().await;
            at(&phone).after_touches = Some((
                1,
                if lost {
                    |p| p.front_lost = true
                } else {
                    |p| {
                        p.lags = Some((
                            Front::App(BANK.into()),
                            Instant::now() + Duration::from_secs(5),
                        ))
                    }
                },
            ));
            let report = sequence(&control, how, named).await;
            assert!(report.done.is_empty(), "{report:?}");
            let stop = report.stopped.unwrap();
            assert_eq!(stop.report.outcome, Outcome::Unknown);
            assert_eq!(stop.more_sent + 1, downs(&phone));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_row_requires_the_remaining_keys_to_stay_in_place() {
    let (phone, control, how) = keypad().await;
    at(&phone).tap_frame = Some(|p| {
        let mut picture = rusty_h265::Picture::new(400, 800, 1, 8, 8);
        if !p.downs.is_empty() {
            picture.planes[0].row_mut(240)[240] = 255;
        }
        TapFrame::Current {
            came: Instant::now(),
            generation: 1,
            picture: Arc::new(picture),
        }
    });
    let report = sequence(&control, how, true).await;
    assert_eq!(downs(&phone), 1, "{report:?}");
    assert_eq!(
        report.stopped.unwrap().report.reason,
        Some(Reason::ScreenMoved)
    );
}

#[tokio::test(start_paused = true)]
async fn the_last_key_and_the_next_read_share_one_round_trip() {
    let (phone, control, how) = keypad().await;
    let report = sequence(&control, how, false).await;
    assert_eq!(report.done.len(), SUM.len());
    let p = at(&phone);
    assert_eq!((p.questions, p.tree_requests), (1, 2));
    let elapsed = p.times.last().unwrap().elapsed();
    println!("last lift to verified keypad: {elapsed:?}");
    assert!(elapsed <= p.front_delay, "{elapsed:?}");
}
