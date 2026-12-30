//! Measure the actual device boundary, including the ordinary CLI selectors.
use super::*;
use crate::{
    cli::{
        calls::{Calls, Measured},
        times,
    },
    control::{Batch, Control, Expect, Limits, Outcome, Press, Step, TapRead, Wait, tree::Read},
    elements::{self, CALCULATOR, Named, Wanted},
    serve::state::temporary,
};
use std::{fs, path::Path};
use tokio::time::{Instant, sleep};

fn korean_pad(phone: &Fake) {
    let mut tree = keyboard();
    tree.app_name = Some("계산기".into());
    let display = tree.elements.last_mut().unwrap();
    display.handle = Some(vec![60, 7]);
    display.identifier = Some("StandardInputView;value:0".into());
    phone.shows(tree);
    let mut state = phone.state();
    state.no_surface = true;
    state.pace.as_mut().unwrap().launch = 62 * MS;
    state.pace.as_mut().unwrap().front = 627 * MS;
    state.dated_video = Some(Instant::now());
}

async fn result_and_seen_clear(phone: &Fake, control: &Control, calls: &Calls, single: bool) {
    let how = Read {
        reader: "cli".into(),
        ..Read::default()
    };
    calls.clear();
    phone
        .state()
        .tree
        .as_mut()
        .unwrap()
        .elements
        .last_mut()
        .unwrap()
        .identifier = Some("StandardInputView;value:6,912".into());
    if single {
        // The last picture may already be old by the closing process query.
        sleep(300 * MS).await;
        phone.state().frozen_frame = Some(Instant::now());
    }
    let start = Instant::now();
    let result = control
        .read_tree(Read {
            is_result: true,
            ..how.clone()
        })
        .await
        .unwrap();
    result.told.set();
    let read = calls.since(start);
    if single {
        assert_eq!(
            read.iter()
                .filter(|c| c.call == "read element identifier")
                .count(),
            1,
            "{read:?}"
        );
        assert!(!read.iter().any(|c| c.call == "read elements"), "{read:?}");
        assert_eq!(result.elements.len(), 1);
        assert_eq!(
            result.elements[0].identifier.as_deref(),
            Some("StandardInputView;value:6,912")
        );
    }
    let began = Instant::now();
    // Static decoded picture, live dated packets and lock heartbeats.
    phone.state().frozen_frame.get_or_insert(began);
    assert_eq!(
        control.front().await.unwrap(),
        Front::App(CALCULATOR.into())
    );
    let tap = TapRead {
        how: Read { quick: true, ..how },
        expect: Some(Expect::App(CALCULATOR.into())),
        press: Press::Once,
        wait: Wait::Seen,
        seen: None,
    };
    let pick = elements::picker(Wanted::Named(Named::only(
        CLEAR.into(),
        Some(elements::Kind::Key),
    )))
    .0;
    let done = control.tap_read(tap, pick).await;
    let clear = calls.since(began);
    assert_eq!(done.outcome, Outcome::Sent, "{done:?} {clear:?}");
    assert!(
        !clear.iter().any(|c| c.call == "read elements"),
        "{clear:?}"
    );
    assert!(clear.iter().any(|c| c.call == "ask orientation"));
    let direct = single && phone.state().no_surface;
    assert_eq!(
        clear.iter().filter(|c| c.call == "app in front").count(),
        usize::from(direct),
        "{clear:?}"
    );
    if !direct {
        assert!(began.elapsed() <= 310 * MS, "{clear:?}");
    }
    assert!(began.elapsed() < 1000 * MS, "{clear:?}");
    eprintln!("AC --wait seen {:?}, {clear:?}", began.elapsed());
}

#[tokio::test(start_paused = true)]
async fn ssh_open_waits_for_the_last_animation_notice_before_scanning() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    // The layout notice belongs to the still moving launch animation.
    // A scan submitted at 300 ms would have to be compared.
    phone.state().pace.as_mut().unwrap().settle = 350 * MS;
    let log = phone.state().log.clone();
    tokio::spawn(async move {
        sleep(610 * MS).await;
        log.changed(false);
    });
    run(&control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn ssh_reconnect_reads_the_learned_file_before_first_contact() {
    let store = temporary();
    {
        let (phone, control, calls) = setup(store.dir());
        korean_pad(&phone);
        run(&control, &calls, true).await;
    }
    assert!(store.dir().join("fixed-layout.json").is_file());
    let (phone, control, calls) = setup(store.dir());
    korean_pad(&phone);
    // Only the number above the keypad changed between connections.
    phone.state().display_pixel = 200;
    let home = control.go(crate::control::Go::Home, vec![]).await;
    assert_eq!(home.outcome, Outcome::Sent, "{home:?}");
    calls.clear();
    let began = Instant::now();
    let report = control.taps_with_result(open_sum()).await;
    let measured = calls.since(began);
    assert_eq!(report.done.len(), 11, "{report:?} {measured:?}");
    let first = measured.iter().find(|c| c.call == "touch").unwrap();
    assert!(first.at_ms < 1000, "{measured:?}");
    let scans: Vec<_> = measured
        .iter()
        .filter(|c| c.call == "read elements")
        .collect();
    assert_eq!(scans.len(), 1, "{measured:?}");
    assert!(scans[0].at_ms > first.at_ms, "{measured:?}");
    eprintln!(
        "reconnected first touch {} ms, first AX {} ms",
        first.at_ms, scans[0].at_ms
    );
    result_and_seen_clear(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn regression_reconnect_rejects_a_replaced_key() {
    let store = temporary();
    {
        let (phone, control, calls) = setup(store.dir());
        korean_pad(&phone);
        run(&control, &calls, true).await;
    }
    assert!(store.dir().join("fixed-layout.json").is_file());
    let (phone, control, calls) = setup(store.dir());
    korean_pad(&phone);
    {
        let mut state = phone.state();
        state.keypad = Some(200);
        state.tree.as_mut().unwrap().elements[1].name = Some("Send payment".into());
    }
    let began = Instant::now();
    let report = control.tap_sequence(open_sum()).await;
    let log = calls.since(began);
    assert_eq!(report.done.len(), 1, "{log:?}");
    assert!(!log.iter().any(|c| c.call == "touch"));
    assert!(log.iter().any(|c| c.call == "read elements"));
}

async fn clear_after_isolated_result(lost: bool, at_permission: bool, stationary: bool) {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    korean_pad(&phone);
    phone.state().no_surface = !lost;
    run(&control, &calls, true).await;
    let how = Read {
        reader: "cli".into(),
        ..Read::default()
    };
    phone
        .state()
        .tree
        .as_mut()
        .unwrap()
        .elements
        .last_mut()
        .unwrap()
        .identifier = Some("StandardInputView;value:6,912".into());
    let result = control
        .read_tree(Read {
            is_result: true,
            ..how.clone()
        })
        .await
        .unwrap();
    assert_eq!(result.elements.len(), 1);
    assert_eq!(
        result.elements[0].identifier.as_deref(),
        Some("StandardInputView;value:6,912")
    );
    result.told.set();
    let began = Instant::now();
    phone.state().actions.clear();
    if stationary {
        phone.state().frozen_frame = Some(began);
    }
    let change = move |phone: &Fake| {
        let mut state = phone.state();
        if lost {
            state.no_surface = true;
            state.tree.as_mut().unwrap().size = Some((428., 866.));
        } else {
            // Same name, same pixels, no listener event.
            state.listener_front = Some(state.front.clone());
            state.front = Front::App("other.calculator".into());
        }
    };
    if !at_permission {
        change(&phone);
    }
    let device = phone.clone();
    let control = control.asking_first(move || {
        if at_permission {
            change(&device);
        }
        Ok(())
    });
    let tap = TapRead {
        how: Read { quick: true, ..how },
        expect: Some(Expect::App(CALCULATOR.into())),
        press: Press::Once,
        wait: Wait::Seen,
        seen: None,
    };
    let pick = elements::picker(Wanted::Named(Named::only(
        CLEAR.into(),
        Some(elements::Kind::Key),
    )))
    .0;
    let report = control.tap_read(tap, pick).await;
    let log = calls.since(began);
    assert!(
        !phone.actions().iter().any(|a| a.starts_with("down")),
        "{report:?} {log:?}"
    );
    assert_eq!(report.outcome, Outcome::NotSent, "{log:?}");
    if lost && !at_permission {
        assert!(log.iter().any(|c| c.call == "read elements"));
    }
}

#[tokio::test(start_paused = true)]
async fn regression_single_result_cannot_clear_after_losing_bounds() {
    for stationary in [false, true] {
        clear_after_isolated_result(true, false, stationary).await;
        clear_after_isolated_result(true, true, stationary).await;
    }
}

#[tokio::test(start_paused = true)]
async fn regression_single_result_cannot_clear_an_unannounced_namesake() {
    for stationary in [false, true] {
        clear_after_isolated_result(false, false, stationary).await;
        clear_after_isolated_result(false, true, stationary).await;
    }
}

#[tokio::test(start_paused = true)]
async fn isolated_clear_uses_independent_display_state_when_available() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    korean_pad(&phone);
    phone.state().no_surface = false;
    run(&control, &calls, true).await;
    result_and_seen_clear(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn ssh_open_reads_one_korean_display_then_clears() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    korean_pad(&phone);
    run(&control, &calls, true).await;
    result_and_seen_clear(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn ssh_seen_clear_on_a_static_result() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    korean_pad(&phone);
    phone
        .state()
        .tree
        .as_mut()
        .unwrap()
        .elements
        .last_mut()
        .unwrap()
        .handle = None;
    run(&control, &calls, true).await;
    result_and_seen_clear(&phone, &control, &calls, false).await;
}

#[tokio::test(start_paused = true)]
async fn a_static_clear_rechecks_the_live_epoch_video_and_direction_at_permission() {
    for case in ["lock", "switch", "touch", "rotation", "video", "disconnect"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        korean_pad(&phone);
        run(&control, &calls, true).await;
        let how = Read {
            reader: "cli".into(),
            ..Read::default()
        };
        let result = control
            .read_tree(Read {
                is_result: true,
                ..how.clone()
            })
            .await
            .unwrap();
        assert_eq!(result.elements.len(), 1);
        result.told.set();
        phone.state().frozen_frame = Some(Instant::now());
        phone.state().actions.clear();
        let device = phone.clone();
        let control = control.asking_first(move || {
            let mut state = device.state();
            match case {
                "lock" => state.log.record(&Front::Locked),
                "switch" => state.log.record(&Front::App("other.app".into())),
                "touch" => state.log.changed(true),
                "rotation" => {
                    state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
                }
                "video" => state.dated_video = None,
                "disconnect" => state.without_changes = true,
                _ => unreachable!(),
            }
            state.log.record(&Front::App(CALCULATOR.into()));
            state.log.reconciled();
            Ok(())
        });
        let tap = TapRead {
            how: Read { quick: true, ..how },
            expect: Some(Expect::App(CALCULATOR.into())),
            press: Press::Once,
            wait: Wait::Seen,
            seen: None,
        };
        let pick = elements::picker(Wanted::Named(Named::only(
            CLEAR.into(),
            Some(elements::Kind::Key),
        )))
        .0;
        let report = control.tap_read(tap, pick).await;
        assert_eq!(report.outcome, Outcome::NotSent, "{case}: {report:?}");
        assert!(
            !phone.actions().iter().any(|s| s.starts_with("down")),
            "{case}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn reconnect_rejects_changed_coordinates_build_and_video_size() {
    for case in ["edit", "version", "size"] {
        let store = temporary();
        let (_, first, calls) = setup(store.dir());
        run(&first, &calls, true).await;
        drop(first);
        let (phone, control, calls) = setup(store.dir());
        match case {
            "edit" => {
                let path = store.dir().join("fixed-layout.json");
                let mut file: serde_json::Value =
                    serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                file["keys"]["1"] = serde_json::json!([140, 360]);
                fs::write(path, file.to_string()).unwrap();
            }
            "version" => phone.has_apps_of_version("other"),
            "size" => phone.state().tree.as_mut().unwrap().size = Some((480., 926.)),
            _ => unreachable!(),
        }
        run(&control, &calls, true).await;
    }
}

const MS: Duration = Duration::from_millis(1);
const SUM: &str = "1234+5678=";
const CLEAR: &str = "모두 지우기";

fn keyboard() -> RawTree {
    let mut elements: Vec<_> = "0123456789+=-*/%."
        .chars()
        .enumerate()
        .map(|(i, key)| RawElement {
            name: Some(key.to_string()),
            traits: Some(1),
            frame: Some([
                100. * (i % 4) as f64,
                220. + 100. * (i / 4) as f64,
                80.,
                80.,
            ]),
            ..RawElement::default()
        })
        .collect();
    elements.push(RawElement {
        name: Some(CLEAR.into()),
        traits: Some(1 << 5),
        frame: Some([100., 120., 80., 80.]),
        ..RawElement::default()
    });
    elements.push(RawElement {
        identifier: Some("StandardInputView;value:private-display".into()),
        frame: Some([10., 80., 80., 20.]),
        traits: Some(1 << 33),
        ..RawElement::default()
    });
    RawTree {
        app_name: Some("Calculator".into()),
        size: Some((428., 926.)),
        orientation: Some(Orientation::Portrait),
        has_ended: true,
        has_ids: true,
        elements,
        ..RawTree::default()
    }
}

fn setup(dir: &Path) -> (Fake, Control, Calls) {
    let phone = Fake::at_pace(Pace {
        front: 40 * MS,
        ready: 75 * MS,
        touch: 5 * MS,
        launch: 250 * MS,
        picture: 3000 * MS,
        change: 50 * MS,
        settle: 100 * MS,
    });
    phone.state().keypad = Some(0);
    phone.show(Front::Home);
    phone.monitors_screen();
    phone.shows(keyboard());
    phone.has_apps_of_version("private-version");
    let calls = Calls::default();
    let control = Control::start(
        Measured::new(phone.clone(), calls.clone()),
        Limits::default(),
    )
    .synchronizing("cli", || Some(vec![]))
    .with_layouts(times::LayoutFile::new(dir, "cli", 0));
    (phone, control, calls)
}

fn open_sum() -> Batch {
    let launch = Step::Open(Launch {
        app: CALCULATOR.into(),
        ready: true,
        ..Launch::default()
    });
    let taps = SUM.chars().map(|key| {
        let wanted = Wanted::Named(Named::only(key.to_string(), None));
        let pick = elements::picker_for_cli(wanted).0.for_reader("cli");
        Step::TapRead {
            pick,
            press: Press::Once,
        }
    });
    Batch {
        steps: std::iter::once(launch).chain(taps).collect(),
        ..Batch::default()
    }
}

#[tokio::test(start_paused = true)]
async fn taps_in_another_app_preserve_the_saved_calculator_pad() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    run(&control, &calls, true).await;
    let path = store.dir().join("fixed-layout.json");
    let saved = fs::read(&path).unwrap();
    phone.show(Front::Home);
    sleep(60 * MS).await;
    let mut tree = keyboard();
    tree.app_name = Some("Orchard".into());
    tree.elements.truncate(1);
    tree.elements[0].name = Some("Apples".into());
    phone.shows(tree);
    let mut batch = open_sum();
    batch.steps.truncate(1);
    batch.steps.push(Step::TapRead {
        pick: elements::picker_for_cli(Wanted::Named(Named::only("Apples".into(), None)))
            .0
            .for_reader("cli"),
        press: Press::Once,
    });
    let Step::Open(app) = &mut batch.steps[0] else {
        unreachable!()
    };
    app.app = "com.example.orchard".into();
    let report = control.tap_sequence(batch).await;
    assert_eq!(report.done.len(), 2, "{report:?}");
    assert_eq!(fs::read(path).unwrap(), saved);
}

async fn run(control: &Control, calls: &Calls, cold: bool) {
    let began = Instant::now();
    calls.clear();
    let report = control.tap_sequence(open_sum()).await;
    let calls = calls.since(began);
    assert_eq!(report.done.len(), 11, "{report:?} {calls:?}");
    let at = |name: &str| calls.iter().find(|c| c.call == name).unwrap().at_ms;
    let ax = calls.iter().filter(|c| c.call == "read elements").count();
    let first = at("touch") - at("launch");
    eprintln!("cold={cold}, launch to first down {first} ms, AX {ax}");
    assert_eq!(ax, usize::from(cold), "{calls:?}");
    if cold {
        let launch = calls.iter().find(|c| c.call == "launch").unwrap();
        assert!(at("read elements") >= launch.at_ms + launch.ms + 300);
    } else {
        assert!(first < 1000, "{calls:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn learn_open_and_clear() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    run(&control, &calls, true).await;
    let file = store.dir().join("fixed-layout.json");
    let data = fs::read_to_string(&file).unwrap();
    assert!(
        !data.contains(CLEAR) && !data.contains("private-") && data.contains(CALCULATOR),
        "{data}"
    );
    let json: serde_json::Value = serde_json::from_str(&data).unwrap();
    assert_eq!(json.as_object().unwrap().len(), 9);
    assert_eq!(json["keypad_y"].as_f64(), Some(220.));
    assert_eq!(json["check"].as_str().unwrap().len(), 64);
    assert_eq!(json["keys"].as_object().unwrap().len(), 17);
    assert_eq!(json["orientation"], "portrait");
    assert_eq!(
        (json["width"].as_f64(), json["height"].as_f64()),
        (Some(428.), Some(926.))
    );
    crate::cli::saved::check_private(&file).unwrap();
    let cold = phone.actions();
    let home = control.go(crate::control::Go::Home, vec![]).await;
    assert_eq!(home.outcome, Outcome::Sent, "{home:?}");
    phone.state().actions.clear();
    sleep(60 * MS).await;
    run(&control, &calls, false).await;
    assert_eq!(phone.actions(), cold);

    check_clear(&control, &calls, true).await;
    drop(times::forget(store.dir()).unwrap());
    assert!(!file.exists());
}

async fn check_clear(control: &Control, calls: &Calls, live: bool) {
    let how = Read {
        reader: "cli".into(),
        ..Read::default()
    };
    let result = control
        .read_tree(Read {
            is_result: true,
            ..how.clone()
        })
        .await
        .unwrap();
    result.told.set();
    let began = Instant::now();
    calls.clear();
    assert_eq!(
        control.front().await.unwrap(),
        Front::App(CALCULATOR.into())
    );
    let tap = TapRead {
        how: Read { quick: true, ..how },
        expect: Some(Expect::App(CALCULATOR.into())),
        press: Press::Once,
        wait: Wait::Sent,
        seen: None,
    };
    let pick = elements::picker(Wanted::Named(Named::only(CLEAR.into(), None))).0;
    let done = control.tap_read(tap, pick).await;
    let calls = calls.since(began);
    eprintln!("AC {:?}, {calls:?}", began.elapsed());
    assert_eq!(done.outcome, Outcome::Sent, "{done:?}");
    assert!(began.elapsed() < 500 * MS);
    let count = |name| calls.iter().filter(|c| c.call == name).count();
    let direct = usize::from(!live);
    assert_eq!(
        (
            count("app in front"),
            count("read elements"),
            count("ask orientation")
        ),
        (0, 0, direct)
    );
}

#[tokio::test(start_paused = true)]
async fn native_signals_reopen_and_clear_without_an_ax_scan() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    phone.state().no_surface = true;
    phone.state().pace.as_mut().unwrap().front = 200 * MS;
    run(&control, &calls, true).await;
    phone.show(Front::Home);
    sleep(60 * MS).await;
    run(&control, &calls, false).await;
    check_clear(&control, &calls, false).await;
}

#[tokio::test(start_paused = true)]
async fn a_layout_must_match_the_live_version_pixels_and_record() {
    for case in ["version", "picture", "size", "tampered", "forget", "detour"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        run(&control, &calls, true).await;
        let path = store.dir().join("fixed-layout.json");
        assert!(path.is_file());
        match case {
            "version" => phone.has_apps_of_version("replacement"),
            "picture" => phone.state().keypad = Some(100),
            "size" => {
                let mut tree = keyboard();
                tree.size = Some((480., 926.));
                phone.shows(tree);
            }
            "tampered" => {
                let mut file: serde_json::Value =
                    serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                file["keys"]["1"] = serde_json::json!([100, 5]);
                fs::write(&path, file.to_string()).unwrap();
            }
            "forget" => drop(times::forget(store.dir()).unwrap()),
            "detour" => phone.state().log.record(&Front::App("other.app".into())),
            _ => unreachable!(),
        }
        phone.show(Front::Home);
        sleep(60 * MS).await;
        run(&control, &calls, true).await;
    }
}

#[tokio::test(start_paused = true)]
async fn no_cached_contact_across_an_interruption_or_unsafe_target() {
    for case in [
        "protected",
        "lock",
        "switch",
        "touch",
        "turn",
        "payment",
        "secret",
        "banner",
    ] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        run(&control, &calls, true).await;
        phone.show(Front::Home);
        sleep(60 * MS).await;
        let mut batch = open_sum();
        let mut tree = keyboard();
        match case {
            "protected" => batch.keep_out.push(CALCULATOR.to_uppercase()),
            "payment" | "secret" | "banner" => {
                let key = &mut tree.elements[1];
                match case {
                    "payment" => key.name = Some("Send payment".into()),
                    "secret" => key.traits = Some(1 << 24),
                    _ => key.frame = Some([100., 5., 80., 60.]),
                }
                phone.state().keypad = Some(255);
                phone.shows(tree);
            }
            "turn" => {
                tree.orientation = Some(Orientation::LandscapeLeft);
                phone.shows(tree);
            }
            _ => {
                let log = phone.state().log.clone();
                tokio::spawn(async move {
                    sleep(400 * MS).await;
                    match case {
                        "lock" => log.record(&Front::Locked),
                        "switch" => log.record(&Front::App("other.app".into())),
                        _ => log.changed(true),
                    }
                    log.record(&Front::App(CALCULATOR.into()));
                    log.reconciled();
                });
            }
        }
        phone.state().actions.clear();
        let report = control.tap_sequence(batch).await;
        assert!(report.stopped.is_some(), "{case} {report:?}");
        assert!(
            !phone.actions().iter().any(|a| a.starts_with("down")),
            "{case}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn permission_cannot_outlive_the_verified_frame_or_listener() {
    for touch in [true, false] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        run(&control, &calls, true).await;
        phone.show(Front::Home);
        sleep(60 * MS).await;
        phone.state().actions.clear();
        let device = phone.clone();
        let control = control.asking_first(move || {
            let mut state = device.state();
            if state.front == Front::App(CALCULATOR.into()) {
                if touch {
                    state.log.changed(true);
                } else {
                    state.keypad = Some(25);
                }
            }
            Ok(())
        });
        calls.clear();
        let began = Instant::now();
        let report = control.tap_sequence(open_sum()).await;
        assert!(report.stopped.is_some(), "{report:?}");
        assert!(
            !calls
                .since(began)
                .iter()
                .any(|c| matches!(c.call.as_str(), "read elements" | "touch"))
        );
        assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
        assert!(!store.dir().join("fixed-layout.json").exists());
    }
}

async fn interrupted_clear(phone: &Fake, control: &Control, case: &str) {
    // A native device never had a local bounds report. Keep that distinct
    // from losing the report between result delivery and the next command.
    phone.state().no_surface = matches!(
        case,
        "direct turn" | "direct switch" | "native delayed" | "native epoch"
    );
    let how = Read {
        reader: "cli".into(),
        keep_out: vec!["protected.app".into()],
        ..Read::default()
    };
    let result = control
        .read_tree(Read {
            is_result: true,
            ..how.clone()
        })
        .await
        .unwrap();
    result.told.set();
    phone.state().actions.clear();
    let device = phone.clone();
    if case == "turn" {
        device.state().tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown);
    }
    if case == "lost surface" {
        let mut state = phone.state();
        state.no_surface = true;
        state.tree.as_mut().unwrap().size = Some((428., 866.));
    }
    let lose_at_permit = case == "lost at permit";
    let changed_epoch = case == "native epoch";
    let turn = matches!(case, "late turn" | "direct turn");
    let frozen = case == "frozen";
    let switch = matches!(case, "switch" | "direct switch" | "native delayed");
    let delayed_video = matches!(case, "switch" | "native delayed");
    let control = control.asking_first(move || {
        let mut state = device.state();
        if lose_at_permit {
            state.no_surface = true;
            state.tree.as_mut().unwrap().size = Some((428., 866.));
        }
        if changed_epoch {
            // The last published heartbeat still names Calculator.
            state.log.changed(false);
        }
        if turn {
            state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown);
        }
        if switch {
            state.front = Front::App("protected.app".into());
        }
        if frozen || delayed_video {
            state.frozen_frame = Some(Instant::now());
        }
        Ok(())
    });
    let tap = TapRead {
        how: Read { quick: true, ..how },
        expect: Some(Expect::App(CALCULATOR.into())),
        press: Press::Once,
        wait: Wait::Sent,
        seen: None,
    };
    let pick = elements::picker(Wanted::Named(Named::only(CLEAR.into(), None))).0;
    let done = control.tap_read(tap, pick).await;
    let downs = phone
        .actions()
        .iter()
        .filter(|a| a.starts_with("down"))
        .count();
    assert_eq!(downs, 0, "{case}: {done:?}");
    assert_eq!(done.outcome, Outcome::NotSent, "{case}: {done:?}");
}

#[tokio::test(start_paused = true)]
async fn a_delivered_clear_loses_its_surface() {
    for case in ["lost surface", "lost at permit", "native epoch"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        run(&control, &calls, true).await;
        calls.clear();
        let began = Instant::now();
        interrupted_clear(&phone, &control, case).await;
        let reads = calls
            .since(began)
            .iter()
            .filter(|c| c.call == "read elements")
            .count();
        // One result dump, plus a fresh comparison if the feed was
        // already missing at selection. Never retry after permission.
        assert_eq!(reads, 1 + usize::from(case == "lost surface"), "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_clear_cannot_use_video_from_before_permission() {
    for case in ["switch", "frozen", "direct switch", "native delayed"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        run(&control, &calls, true).await;
        interrupted_clear(&phone, &control, case).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_clear_cannot_cross_a_silent_half_turn() {
    for case in ["turn", "late turn", "direct turn"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        run(&control, &calls, true).await;
        interrupted_clear(&phone, &control, case).await;
    }
}

async fn interrupted_launch(case: &'static str) {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    phone.state().no_surface = case.starts_with("native ");
    run(&control, &calls, true).await;
    phone.show(Front::Home);
    sleep(60 * MS).await;
    phone.state().actions.clear();
    if case == "height without feed" {
        phone.state().no_surface = true;
    }
    if case == "native resize" {
        phone.state().tree.as_mut().unwrap().size = Some((480., 926.));
    }
    if matches!(case, "height" | "height without feed") {
        phone.state().tree.as_mut().unwrap().size = Some((428., 866.));
    }
    phone.state().moving_keypad = matches!(case, "moving" | "native moving");
    let device = phone.clone();
    let control = control.asking_first(move || {
        let mut state = device.state();
        if state.front == Front::App(CALCULATOR.into()) {
            match case {
                "switch" | "native switch" => {
                    state.front = Front::App("protected.app".into());
                    state.frozen_frame = Some(Instant::now());
                }
                "native epoch" => state.log.changed(false),
                "native turn" => {
                    state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
                }
                "frozen" => state.frozen_frame = Some(Instant::now()),
                _ => {}
            }
        }
        Ok(())
    });
    let mut batch = open_sum();
    batch.keep_out.push("protected.app".into());
    calls.clear();
    let began = Instant::now();
    let report = control.tap_sequence(batch).await;
    let ax = calls
        .since(began)
        .iter()
        .filter(|c| c.call == "read elements")
        .count();
    let downs = phone
        .actions()
        .iter()
        .filter(|a| a.starts_with("down"))
        .count();
    assert_eq!(downs, 0, "{case}, AX {ax}");
    assert!(report.stopped.is_some(), "{case}: {report:?}");
    if matches!(
        case,
        "height" | "height without feed" | "moving" | "native moving" | "native resize"
    ) {
        assert!(ax > 0, "{case}");
    }
    assert!(!store.dir().join("fixed-layout.json").exists());
}

#[tokio::test(start_paused = true)]
async fn reopening_cannot_use_video_from_before_permission() {
    for case in [
        "switch",
        "frozen",
        "native switch",
        "native turn",
        "native epoch",
    ] {
        interrupted_launch(case).await;
    }
}

#[tokio::test(start_paused = true)]
async fn reopening_requires_an_unmoving_foreground() {
    interrupted_launch("moving").await;
    interrupted_launch("native moving").await;
}

#[tokio::test(start_paused = true)]
async fn reopening_requires_the_same_logical_height_even_with_identical_video() {
    interrupted_launch("height").await;
    interrupted_launch("height without feed").await;
    interrupted_launch("native resize").await;
}

#[tokio::test(start_paused = true)]
async fn a_dynamic_english_clear_never_reaches_the_file() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    let mut tree = keyboard();
    tree.elements
        .iter_mut()
        .find(|e| e.name.as_deref() == Some(CLEAR))
        .unwrap()
        .name = Some("AC".into());
    phone.shows(tree);
    run(&control, &calls, true).await;
    let data = fs::read(store.dir().join("fixed-layout.json")).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&data).unwrap();
    assert!(json["keys"].get("AC").is_none());
    assert_eq!(json["keys"].as_object().unwrap().len(), 17);
}
