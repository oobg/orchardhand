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
        assert!(at("read elements") >= at("launch") + 250 + 300);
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
    assert_eq!(json.as_object().unwrap().len(), 5);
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
    assert!(!calls.iter().any(|c| matches!(
        c.call.as_str(),
        "app in front" | "read elements" | "ask orientation"
    )));
    drop(times::forget(store.dir()).unwrap());
    assert!(!file.exists());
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
