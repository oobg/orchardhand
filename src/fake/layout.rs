//! Measure the actual device boundary, including the ordinary CLI selectors.
use super::*;
use crate::{
    cli::{
        calls::{Calls, Measured},
        times,
    },
    control::{Batch, Control, Expect, Limits, Outcome, Press, Step, TapRead, Wait, tree::Read},
    elements::{self, CALCULATOR, Named, Wanted},
    serve::state::{Store, temporary},
};
use std::{fs, path::Path};
use tokio::time::{Instant, sleep, sleep_until};

mod lifelike;
mod looked;
mod waits;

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

fn publish_home_after(phone: &Fake, delay: u32) -> impl Future<Output = ()> {
    {
        let mut state = phone.state();
        state.pending_keypad_list = true;
        state.log = Default::default();
        state.log.record(&Front::Home);
    }
    async move {
        if delay > 0 {
            sleep(delay * MS).await;
        }
        phone.state().pending_keypad_list = false;
        phone.tell();
    }
}

fn dual_trait_pad(phone: &Fake) {
    stationary_pad(phone);
    let mut state = phone.state();
    let display = state.tree.as_mut().unwrap().elements.last_mut().unwrap();
    display.traits = Some((1 << 33) | (1 << 42));
}

async fn check_result_and_clears(phone: &Fake, control: &Control, calls: &Calls, single: bool) {
    let how = read_result(phone, control, calls, single).await;
    for change in [
        crate::control::Change::Changed,
        crate::control::Change::Same,
    ] {
        calls.clear();
        let start = Instant::now();
        let device = phone.clone();
        phone.during_input(move || device.state().display_pixel = 255);
        let done = clear_once(control, how.clone()).await;
        let trace = calls.since(start);
        let reads = trace.iter().filter(|c| c.call == "read elements").count();
        eprintln!(
            "clear {:?} {:?} AX={reads} {:?}",
            done.change,
            start.elapsed(),
            *calls.skips()
        );
        assert_eq!(done.outcome, Outcome::Sent, "{done:?}");
        assert_eq!(done.change, change);
        assert_eq!(reads, 0);
        assert!(start.elapsed() < 1000 * MS);
        assert_eq!(calls.skips().ac_skip, None);
    }
}

#[tokio::test(start_paused = true)]
async fn device559_completed_pulse_during_clear_permission() {
    for (native, single) in [(false, true), (true, true), (true, false)] {
        clear_during_pulse(native, single).await;
    }
}

async fn clear_during_pulse(native: bool, single: bool) {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    phone.state().no_surface = native;
    phone.state().list_faults.clear();
    if !single {
        let mut state = phone.state();
        let tree = state.tree.as_mut().unwrap();
        tree.has_ids = true;
        tree.elements.last_mut().unwrap().handle = None;
    }
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11, "{report:?}");
    let how = read_result(&phone, &control, &calls, single).await;
    for change in [
        crate::control::Change::Changed,
        crate::control::Change::Same,
    ] {
        let device = phone.clone();
        phone.during_input(move || {
            let mut state = device.state();
            state.display_pixel = 255;
            state.pulsing = false;
            state.frozen_frame = None;
        });
        calls.clear();
        let began = Instant::now();
        let pulse = async {
            // The 60 ms static selection already passed. The next
            // completed picture arrives before the 80 ms lock check.
            sleep(70 * MS).await;
            let mut state = phone.state();
            state.pulsing = true;
            state.frozen_frame = Some(Instant::now());
        };
        let (done, ()) = tokio::join!(clear_once(&control, how.clone()), pulse);
        let trace = calls.since(began);
        let ax = trace.iter().filter(|c| c.call == "read elements").count();
        eprintln!(
            "clear {:?} {:?} AX={ax} {:?}",
            done.change,
            began.elapsed(),
            *calls.skips()
        );
        assert_eq!(done.outcome, Outcome::Sent, "{done:?} {trace:?}");
        assert_eq!(done.change, change);
        assert_eq!(ax, 0);
        assert!(began.elapsed() < 1000 * MS);
    }
}

#[tokio::test(start_paused = true)]
async fn device559_a_pulse_cannot_restore_a_spent_clear() {
    for case in [
        "pixel", "decoder", "layout", "stream", "stop", "close", "takeover",
    ] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        let how = read_result(&phone, &control, &calls, true).await;
        let path = store.dir().join("fixed-layout.json");
        let saved = fs::read(&path).unwrap();
        phone.state().actions.clear();
        let interrupt = async {
            sleep(70 * MS).await;
            {
                let mut state = phone.state();
                state.pulsing = true;
                state.frozen_frame = Some(Instant::now());
            }
            match case {
                "pixel" => phone.state().keypad = Some(255),
                "decoder" => {
                    let mut picture = phone.tap_frame();
                    let crate::control::TapFrame::Current { generation, .. } = &mut picture else {
                        panic!("missing decoder");
                    };
                    *generation += 1;
                    phone.state().burst = Some(Ok(picture));
                }
                "layout" => phone.state().log.changed(false),
                "stream" => phone.state().without_changes = true,
                "stop" => assert!(control.stop().await),
                "close" => assert!(control.close().await),
                "takeover" => assert!(control.hand_over("test").await.lifted),
                _ => unreachable!(),
            }
        };
        let (done, ()) = tokio::join!(clear_once(&control, how), interrupt);
        assert_eq!(done.outcome, Outcome::NotSent, "{case} {done:?}");
        assert!(
            !phone.actions().iter().any(|a| a.starts_with("down")),
            "{case}"
        );
        // That says nothing about the pad, which every launch compares anew.
        assert_eq!(fs::read(path).unwrap(), saved, "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn device559_repeated_arrivals_and_a_late_decode_before_dispatch() {
    for case in [
        "same", "switch", "lock", "touch", "turn", "payment", "gap", "frozen", "lost",
    ] {
        late_launch_decode(case).await;
    }
}

async fn late_launch_decode(case: &'static str) {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    phone.state().list_faults.clear();
    let device = phone.clone();
    phone.after_reading(move || {
        let mut state = device.state();
        for _ in 0..2 {
            state
                .log
                .app_state(Front::App(CALCULATOR.into()), true, false);
            state.list_faults.push_back(Fault::ForegroundChanged);
        }
        state.stationary = false;
        drop(state);
        device.tell();
    });
    let device = phone.clone();
    let once = std::sync::atomic::AtomicBool::new(false);
    let control = control.asking_first(move || {
        if device.state().front == Front::App(CALCULATOR.into())
            && !once.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            device.state().frozen_frame = Some(Instant::now());
            let device = device.clone();
            tokio::spawn(async move {
                // The first direction and process replies take 370 ms.
                // Race the next decode, after both of those checks.
                sleep(385 * MS).await;
                let mut state = device.state();
                if case != "frozen" {
                    state.frozen_frame = None;
                }
                match case {
                    "same" | "frozen" => (),
                    "switch" | "lock" => {
                        state.listener_front = Some(state.front.clone());
                        state.front = if case == "switch" {
                            Front::App("other.calculator".into())
                        } else {
                            Front::Locked
                        };
                    }
                    "turn" => {
                        state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
                    }
                    "touch" => state.log.changed(true),
                    "payment" => {
                        state.tree.as_mut().unwrap().elements[1].name = Some("Send payment".into());
                        state.keypad = Some(255);
                    }
                    "gap" => state.without_changes = true,
                    "lost" => state.list_faults.push_back(Fault::Lost("test".into())),
                    _ => unreachable!(),
                }
            });
        }
        Ok(())
    });
    let began = Instant::now();
    let report = control.taps_with_result(open_sum()).await;
    let trace = calls.since(began);
    if case != "same" {
        assert!(report.stopped.is_some(), "{case}");
        assert!(!trace.iter().any(|c| c.call == "touch"), "{case}");
        assert!(!store.dir().join("fixed-layout.json").exists(), "{case}");
        return;
    }
    assert_eq!(report.done.len(), 11, "{:?} {trace:?}", report.stopped);
    assert_eq!(calls.skips().front_changed, Some(2));
    assert_eq!(
        trace.iter().filter(|c| c.call == "read elements").count(),
        1
    );
    assert_eq!(
        phone
            .actions()
            .iter()
            .filter(|a| a.starts_with("down "))
            .count(),
        10
    );
}

#[tokio::test(start_paused = true)]
async fn device559_launch_zoom_outlasts_first_quiet_window() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    let zoom = async {
        for n in 0..10 {
            sleep(120 * MS).await;
            phone.state().display_pixel = n;
            phone.stops_moving();
        }
    };
    let began = Instant::now();
    let (report, ()) = tokio::join!(control.taps_with_result(open_sum()), zoom);
    let trace = calls.since(began);
    let scan = trace.iter().find(|c| c.call == "read elements").unwrap();
    assert!((1350..1650).contains(&scan.at_ms), "{trace:?}");
    assert_eq!(report.done.len(), 11, "{:?}", report.stopped);
    assert!(store.dir().join("fixed-layout.json").is_file());
    read_result(&phone, &control, &calls, true).await;
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    run(&control, &calls, false).await;
}

#[tokio::test(start_paused = true)]
async fn device559_status_pulses_overlap_the_next_decode() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    let pulses = async {
        // The receiver periodically starts the next picture just before
        // sampling. The decoder still holds the identical post-lift frame.
        for _ in 0..18 {
            {
                let mut state = phone.state();
                state.pulsing = true;
                state.frozen_frame = Some(Instant::now());
            }
            sleep(60 * MS).await;
            phone.state().pulsing = false;
            sleep(20 * MS).await;
        }
    };
    tokio::join!(read_result(&phone, &control, &calls, true), pulses);
}

#[tokio::test(start_paused = true)]
async fn device559_last_highlight_finishes_near_the_display_deadline() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11, "{report:?}");
    phone.state().keypad = Some(128);
    let fade = async {
        sleep(1080 * MS).await;
        phone.state().keypad = Some(0);
        phone.stops_moving();
    };
    tokio::join!(read_result(&phone, &control, &calls, true), fade);
    assert_eq!(calls.skips().display_skip, None);
}

#[tokio::test(start_paused = true)]
async fn device558_home_sample_overtaken_by_the_first_arrival() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    let home = control.go(crate::control::Go::Home, vec![]).await;
    assert_eq!(home.outcome, Outcome::Sent);
    calls.clear();
    delayed_home(&phone, 62, 607);
    phone.state().pace.as_mut().unwrap().front = 83 * MS;
    phone
        .state()
        .tree
        .as_mut()
        .unwrap()
        .elements
        .last_mut()
        .unwrap()
        .traits = Some((1 << 33) | (1 << 42));
    let device = phone.clone();
    phone.state().after_home_sample = Some(Box::new(move || {
        // The listener publishes between the service returning Home and
        // the worker examining that answer.
        device.state().listener_front = None;
        device.tell();
        device.moves();
    }));
    let began = Instant::now();
    let report = control.taps_with_result(open_sum()).await;
    let trace = calls.since(began);
    assert_eq!(
        report.done.len(),
        11,
        "{:?} {report:?} {trace:?}",
        *calls.skips()
    );
    assert_eq!(calls.skips().taps_stop, None);
    assert_eq!(
        phone
            .actions()
            .iter()
            .filter(|a| a.starts_with("down "))
            .count(),
        10
    );
    let home = trace
        .iter()
        .filter(|c| c.call == "app in front")
        .nth(3)
        .unwrap();
    assert!(first_touch(&trace) > home.at_ms + home.ms);
    assert_eq!(calls.skips().front_changed, Some(2));
    assert_eq!(calls.skips().front_home, Some(1));
    assert!(store.dir().join("fixed-layout.json").is_file());
    check_result_and_clears(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn device558_motion_during_the_opening_picture() {
    let store = temporary();
    {
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        run(&control, &calls, true).await;
    }
    let (phone, control, calls) = setup(store.dir());
    delayed_home(&phone, 62, 607);
    phone.state().keypad = Some(128);
    phone.state().moving_keypad = true;
    let began = Instant::now();
    let settle = async {
        sleep(2110 * MS).await;
        phone.state().listener_front = None;
        phone.tell();
        phone.moves();
        tokio::time::sleep_until(began + 2666 * MS).await;
        phone.state().moving_keypad = false;
        phone.tell();
        tokio::time::sleep_until(began + 2745 * MS).await;
        phone.moves();
    };
    let (report, ()) = tokio::join!(control.taps_with_result(open_sum()), settle);
    let trace = calls.since(began);
    assert_eq!(
        report.done.len(),
        11,
        "{:?} {report:?} {trace:?}",
        *calls.skips()
    );
    assert_eq!(calls.skips().taps_stop, None);
    assert_eq!(
        phone
            .actions()
            .iter()
            .filter(|a| a.starts_with("down "))
            .count(),
        10
    );
    assert_eq!(calls.skips().front_home, Some(1));
    // A reading that it moved under is not the one that is used.
    assert!(last_reading(&trace) > 2806);
}

#[tokio::test(start_paused = true)]
async fn device558_cold_launch_does_not_wait_for_the_first_home_heartbeat() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    assert_eq!(control.front().await.unwrap(), Front::Home);
    let publish = publish_home_after(&phone, 280);
    calls.clear();
    let began = Instant::now();
    let ((), report) = tokio::join!(biased; publish, control.taps_with_result(open_sum()));
    let trace = calls.since(began);
    assert_eq!(trace.iter().find(|c| c.call == "launch").unwrap().at_ms, 0);
    assert_eq!(report.done.len(), 11, "{report:?} {trace:?}");
    assert!(store.dir().join("fixed-layout.json").is_file());
}

#[tokio::test(start_paused = true)]
async fn device558_unavailable_launch_proof_uses_ax_and_checks_permission() {
    for case in ["version", "decoder", "rotation", "touch", "stream"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        if case == "version" {
            phone.state().version = None;
        }
        let device = phone.clone();
        let control = control.asking_first(move || {
            let mut state = device.state();
            if case == "rotation" && state.front == Front::App(CALCULATOR.into()) {
                state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown);
            }
            Ok(())
        });
        let began = Instant::now();
        let interrupt = async {
            // It fails before the reading begins, for longer than that waits.
            let at = if case == "decoder" { 400 } else { 680 };
            sleep(at * MS).await;
            let mut state = phone.state();
            match case {
                "version" => (),
                "stream" => state.without_changes = true,
                "touch" => state.log.changed(true),
                _ => state.decoding_until = Some(Instant::now() + 1200 * MS),
            }
        };
        let (report, ()) = tokio::join!(control.tap_sequence(open_sum()), interrupt);
        let trace = calls.since(began);
        assert!(
            !store.dir().join("fixed-layout.json").exists(),
            "{case}: {trace:?}"
        );
        if matches!(case, "version" | "decoder" | "rotation") {
            assert!(
                trace.iter().any(|c| c.call == "read elements"),
                "{case}: {trace:?}"
            );
        }
        if matches!(case, "version" | "decoder") {
            assert_eq!(report.done.len(), 11, "{case}: {report:?} {trace:?}");
        } else {
            assert!(report.stopped.is_some(), "{case}: {report:?} {trace:?}");
            assert!(!trace.iter().any(|c| c.call == "touch"), "{case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device557_public_clear_with_an_empty_ax_value_and_a_sign_key() {
    for sign in [false, true] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        {
            let mut state = phone.state();
            let elements = &mut state.tree.as_mut().unwrap().elements;
            if sign {
                elements.insert(
                    0,
                    RawElement {
                        name: Some("±".into()),
                        traits: Some(1 << 5),
                        frame: Some([200., 120., 80., 80.]),
                        ..Default::default()
                    },
                );
            } else {
                elements
                    .iter_mut()
                    .find(|e| e.name.as_deref() == Some(CLEAR))
                    .unwrap()
                    .value = Some(String::new());
            }
        }
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11, "{report:?}");
        assert_eq!(calls.skips().ac_skip, None, "sign={sign}");
        check_result_and_clears(&phone, &control, &calls, true).await;
    }
}

#[tokio::test(start_paused = true)]
async fn device557_result_waits_for_the_last_marked_picture_after_lift() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11, "{report:?}");
    // The scene is still but the decoder is behind. No dated span and
    // no subsequent frame once the last marked picture is published.
    phone.state().decoding_until = Some(Instant::now() + 1020 * MS);
    read_result(&phone, &control, &calls, true).await;
    assert_eq!(calls.skips().display_skip, None);
}

#[tokio::test(start_paused = true)]
async fn device557_pulsing_status_bar_needs_matching_completed_app_frames() {
    for moving in [false, true] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11, "{report:?}");
        phone.state().pulsing = true;
        let frames = async {
            for n in 0..100 {
                sleep(16 * MS).await;
                let mut state = phone.state();
                state.frozen_frame = Some(Instant::now());
                if moving {
                    state.display_pixel = n;
                }
            }
        };
        tokio::join!(read_result(&phone, &control, &calls, !moving), frames);
        if moving {
            assert_eq!(
                calls.skips().display_skip,
                Some(crate::control::SkipReason::Moving)
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device557_wait_for_launch_pixels_before_binding_the_first_scan() {
    let store = temporary();
    {
        let (phone, control, calls) = setup(store.dir());
        phone.state().keypad = Some(128);
        let began = Instant::now();
        let fade = async {
            sleep(650 * MS).await;
            phone.state().keypad = Some(0);
        };
        let (report, ()) = tokio::join!(control.tap_sequence(open_sum()), fade);
        let trace = calls.since(began);
        assert_eq!(report.done.len(), 11, "{report:?} {trace:?}");
        assert!(
            store.dir().join("fixed-layout.json").is_file(),
            "{:?} {trace:?}",
            *calls.skips()
        );
        // The fade may end during a first reading. Then that one is only
        // compared with the one that is used.
        assert!(last_reading(&trace) > 650);
    }
    let (_phone, control, calls) = setup(store.dir());
    run(&control, &calls, false).await;
}

#[tokio::test(start_paused = true)]
async fn device557_changed_keypad_during_ax_cannot_be_learned_or_tapped() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    let device = phone.clone();
    phone.after_reading(move || {
        let mut state = device.state();
        state.tree.as_mut().unwrap().elements[1].name = Some("Send payment".into());
        state.keypad = Some(255);
    });
    let began = Instant::now();
    let report = control.tap_sequence(open_sum()).await;
    assert!(!store.dir().join("fixed-layout.json").exists());
    assert!(
        !calls.since(began).iter().any(|c| c.call == "touch"),
        "{report:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn device557_an_old_picture_cannot_confirm_a_result() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    let began = Instant::now();
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11, "{report:?}");
    let trace = calls.since(began);
    let touch = trace.iter().rfind(|c| c.call == "touch").unwrap();
    let before_up = began + Duration::from_millis(touch.at_ms + touch.ms - 1);
    {
        let mut state = phone.state();
        state.pulsing = true;
        state.frozen_frame = Some(before_up);
        state.dated_video = Some(began);
    }
    let start = Instant::now();
    read_result(&phone, &control, &calls, false).await;
    assert_eq!(
        calls.skips().display_skip,
        Some(crate::control::SkipReason::Moving)
    );
    assert!(
        !calls
            .since(start)
            .iter()
            .any(|c| c.call == "read element identifier")
    );
}

#[tokio::test(start_paused = true)]
async fn device557_first_permission_can_veto_learning_and_contact() {
    for case in ["payment", "bounds", "stream", "namesake", "turn"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        if matches!(case, "namesake" | "turn") {
            dual_trait_pad(&phone);
        }
        let device = phone.clone();
        let control = control.asking_first(move || {
            let mut state = device.state();
            if state.front == Front::App(CALCULATOR.into()) {
                match case {
                    "payment" => {
                        state.tree.as_mut().unwrap().elements[1].name = Some("Send payment".into());
                        state.keypad = Some(42);
                    }
                    "bounds" => state.tree.as_mut().unwrap().size = Some((428., 866.)),
                    "stream" => state.without_changes = true,
                    "namesake" => {
                        state.listener_front = Some(state.front.clone());
                        state.front = Front::App("other.calculator".into());
                    }
                    _ => state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown),
                }
            }
            Ok(())
        });
        let began = Instant::now();
        let report = control.tap_sequence(open_sum()).await;
        assert!(report.stopped.is_some(), "{case} {report:?}");
        assert!(!store.dir().join("fixed-layout.json").exists(), "{case}");
        assert!(
            !calls.since(began).iter().any(|c| c.call == "touch"),
            "{case}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn device556_arrival_settles_during_the_first_keypad_dump() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    phone.state().moving_keypad = true;
    // Publish 160 frames across the launch and AX dump. Frame 161
    // arrives during the 250 ms closing list and 120 ms direction check.
    let device = phone.clone();
    phone.after_reading(move || {
        tokio::spawn(async move {
            sleep(340 * MS).await;
            device.state().frozen_frame = Some(Instant::now());
        });
    });
    let device = phone.clone();
    let control = control.asking_first(move || {
        if let Some(came) = device.state().frozen_frame.take() {
            assert_eq!(came.elapsed(), 30 * MS);
        }
        Ok(())
    });
    let frames = async {
        for _ in 0..160 {
            sleep(10 * MS).await;
            phone.state().frozen_frame = Some(Instant::now());
        }
    };
    let publish = async {
        sleep(1450 * MS).await;
        phone.state().moving_keypad = false;
        phone.tell();
    };
    let began = Instant::now();
    let (report, (), ()) = tokio::join!(control.taps_with_result(open_sum()), publish, frames);
    let trace = calls.since(began);
    assert_eq!(report.done.len(), 11, "{report:?} {trace:?}");
    let ax = trace.iter().find(|c| c.call == "read elements").unwrap();
    assert!(ax.at_ms < 1450 && ax.at_ms + ax.ms > 1450, "{trace:?}");
    assert_eq!(calls.skips().display_skip, None);
    assert!(store.dir().join("fixed-layout.json").is_file());
    check_result_and_clears(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn device556_late_origin_and_a_fading_equals_key() {
    let store = temporary();
    {
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        run(&control, &calls, true).await;
    }
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    assert_eq!(control.front().await.unwrap(), Front::Home);
    let publish = publish_home_after(&phone, 320);
    // A live frame can be unavailable when the AX dump finishes.
    // Only the verified pre-touch picture can supply the original pad.
    let device = phone.clone();
    phone.after_reading(move || {
        device.state().decoding_until = Some(Instant::now() + 450 * MS);
    });
    calls.clear();
    let began = Instant::now();
    let (report, ()) = tokio::join!(control.taps_with_result(open_sum()), publish);
    let trace = calls.since(began);
    assert_eq!(report.done.len(), 11, "{report:?} {trace:?}");
    let first = trace.iter().find(|c| c.call == "touch").unwrap();
    let scans = trace
        .iter()
        .filter(|c| c.call == "read elements" && c.at_ms < first.at_ms)
        .count();
    eprintln!(
        "preTouchAX={scans} first={}ms {:?}",
        first.at_ms,
        *calls.skips()
    );
    assert_eq!(calls.skips().front_changed, Some(1));
    assert_eq!(calls.skips().layout_skip, None);
    assert_eq!(calls.skips().ac_skip, None);
    let last = trace.iter().rfind(|c| c.call == "touch").unwrap();
    let lift = began + Duration::from_millis(last.at_ms + last.ms);
    assert!(lift.elapsed() < 450 * MS);
    let fade = async {
        // The motion detector briefly reports still before the key
        // returns to its original pixels. The closing list spans the fade.
        phone.state().keypad = Some(128);
        tokio::time::sleep_until(lift + 450 * MS).await;
        phone.state().keypad = Some(0);
        phone.stops_moving();
    };
    tokio::join!(
        check_result_and_clears(&phone, &control, &calls, true),
        fade
    );
    assert_eq!(scans, 0);
    assert!(first.at_ms < 1000, "{trace:?}");
}

#[tokio::test(start_paused = true)]
async fn device556_a_late_publication_cannot_erase_a_veto() {
    for case in ["namesake", "turn", "gap", "touch", "closed"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        phone.state().moving_keypad = true;
        let device = phone.clone();
        phone.after_reading(move || {
            device.state().moving_keypad = false;
            device.tell();
        });
        let device = phone.clone();
        let control = control.asking_first(move || {
            let mut state = device.state();
            if state.front == Front::App(CALCULATOR.into()) {
                match case {
                    "namesake" => {
                        state.listener_front = Some(state.front.clone());
                        state.front = Front::App("other.calculator".into());
                    }
                    "turn" => {
                        state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
                    }
                    "gap" => state.log = Default::default(),
                    "closed" => state.heard = None,
                    _ => {
                        state.log.changed(true);
                        state.log.reconciled();
                    }
                }
            }
            Ok(())
        });
        let report = control.taps_with_result(open_sum()).await;
        assert!(report.stopped.is_some(), "{case}: {report:?}");
        assert!(
            !phone.actions().iter().any(|a| a.starts_with("down")),
            "{case}"
        );
        assert_eq!(calls.skips().display_skip, None, "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn device555_saved_layout_does_not_extend_a_persistent_home() {
    use crate::control::{Reason, TapsStop};

    for (confirmed, cached) in [(false, false), (false, true), (true, false), (true, true)] {
        for delay in [320, 300, 280, 60, 0] {
            let store = temporary();
            if cached {
                let (phone, control, calls) = setup(store.dir());
                stationary_pad(&phone);
                run(&control, &calls, true).await;
            }
            assert_eq!(store.dir().join("fixed-layout.json").is_file(), cached);
            let (phone, control, calls) = setup(store.dir());
            stationary_pad(&phone);
            assert_eq!(control.front().await.unwrap(), Front::Home);
            let publish = publish_home_after(&phone, delay);
            {
                let mut state = phone.state();
                state.listener_front = Some(Front::Home);
                state.list_faults.clear();
                // Exercise both the launch confirmation loop and the
                // keypad reconciliation after an early direct answer.
                if confirmed {
                    state
                        .launch_samples
                        .push_back(Ok(Front::App(CALCULATOR.into())));
                }
                state
                    .launch_samples
                    .extend(std::iter::repeat_n(Ok(Front::Home), 32));
            }
            calls.clear();
            let began = Instant::now();
            let ((), report) = tokio::join!(biased; publish, control.tap_sequence(open_sum()));
            let trace = calls.since(began);
            let launch = trace.iter().find(|c| c.call == "launch").unwrap();
            // Only a saved pad needs the launch to begin on a settled Home.
            let waited = if cached { u64::from(delay) } else { 0 };
            assert_eq!((launch.at_ms, launch.ms), (waited, 62));
            let reason = report
                .stopped
                .as_ref()
                .and_then(|s| s.report.reason.as_ref());
            if confirmed {
                assert_eq!(calls.skips().taps_stop, Some(TapsStop::Reconcile));
                assert!(
                    matches!(
                        reason,
                        Some(Reason::WrongApp {
                            actual: Front::Home,
                            ..
                        })
                    ),
                    "{report:?}"
                );
            } else {
                assert!(
                    matches!(reason, Some(Reason::NotInFront(Front::Home))),
                    "{report:?}"
                );
            }
            assert!(!trace.iter().any(|c| c.call == "touch"));
            // Without a saved pad, a reading overlaps the questions.
            assert!(!cached || !trace.iter().any(|c| c.call == "read elements"));
            assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
            assert_eq!(
                began.elapsed(),
                5062 * MS,
                "{confirmed} {delay}: {report:?} {trace:?}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device555_first_home_publication_precedes_the_disk_launch() {
    let store = temporary();
    {
        let (phone, control, calls) = setup(store.dir());
        stationary_pad(&phone);
        run(&control, &calls, true).await;
    }
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    assert_eq!(control.front().await.unwrap(), Front::Home);
    let publish = publish_home_after(&phone, 60);
    let began = Instant::now();
    let (report, ()) = tokio::join!(control.taps_with_result(open_sum()), publish);
    let trace = calls.since(began);
    assert_eq!(report.done.len(), 11, "{report:?} {trace:?}");
    let first = trace.iter().find(|c| c.call == "touch").unwrap();
    let scans = trace
        .iter()
        .filter(|c| c.call == "read elements" && c.at_ms < first.at_ms)
        .count();
    eprintln!(
        "preTouchAX={scans}, first={} ms, {:?}",
        first.at_ms,
        *calls.skips()
    );
    assert_eq!(scans, 0);
    assert!(first.at_ms < 1000);
    assert_eq!(calls.skips().front_changed, Some(1));
    assert_eq!(calls.skips().layout_skip, None);
    read_result(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn device555_late_monitor_before_the_first_scan() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    phone.state().moving_keypad = true;
    let publish = async {
        sleep(1080 * MS).await;
        phone.state().moving_keypad = false;
        phone.tell();
    };
    let began = Instant::now();
    let (report, ()) = tokio::join!(control.taps_with_result(open_sum()), publish);
    assert_eq!(report.done.len(), 11, "{report:?}");
    let trace = calls.since(began);
    assert_eq!(calls.skips().display_skip, None);
    assert!(first_touch(&trace) >= 1080);
    assert!(store.dir().join("fixed-layout.json").is_file());
    read_result(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn device555_two_seen_clears_after_a_delivered_result() {
    for (single, cold) in [(true, true), (true, false), (false, true), (false, false)] {
        let store = temporary();
        if !cold {
            let (phone, control, calls) = setup(store.dir());
            stationary_pad(&phone);
            run(&control, &calls, true).await;
        }
        let (phone, control, calls) = setup(store.dir());
        stationary_pad(&phone);
        if !single {
            let mut state = phone.state();
            let tree = state.tree.as_mut().unwrap();
            tree.has_ids = true;
            tree.elements.last_mut().unwrap().handle = None;
        }
        let began = Instant::now();
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11, "{report:?}");
        let trace = calls.since(began);
        let first = trace.iter().find(|c| c.call == "touch").unwrap();
        assert_eq!(
            trace
                .iter()
                .any(|c| c.call == "read elements" && c.at_ms < first.at_ms),
            cold
        );
        check_result_and_clears(&phone, &control, &calls, single).await;
    }
}

#[tokio::test(start_paused = true)]
async fn device555_second_clear_rechecks_the_result() {
    for case in [
        "touch",
        "lock",
        "rotation",
        "height",
        "width",
        "payment",
        "namesake",
        "lost",
        "bounds",
        "protected",
    ] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        stationary_pad(&phone);
        if matches!(case, "height" | "width" | "bounds") {
            phone.state().no_surface = false;
            phone.state().list_faults.clear();
        }
        run(&control, &calls, true).await;
        let how = read_result(&phone, &control, &calls, true).await;
        let device = phone.clone();
        phone.during_input(move || device.state().display_pixel = 255);
        let first = clear_once(&control, how.clone()).await;
        assert_eq!(
            first.change,
            crate::control::Change::Changed,
            "{case}: {first:?}"
        );
        {
            let mut state = phone.state();
            state.actions.clear();
            match case {
                "touch" => {
                    state.log.changed(true);
                    state.log.reconciled();
                }
                "lock" => state.front = Front::Locked,
                "rotation" => {
                    state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
                }
                "width" => state.tree.as_mut().unwrap().size = Some((480., 926.)),
                "protected" => state.front = Front::App("protected.app".into()),
                "height" | "bounds" => {
                    state.no_surface = case == "bounds";
                    state.tree.as_mut().unwrap().size = Some((428., 866.));
                }
                "payment" => {
                    state.keypad = Some(200);
                    let key = state
                        .tree
                        .as_mut()
                        .unwrap()
                        .elements
                        .iter_mut()
                        .find(|key| key.name.as_deref() == Some(CLEAR))
                        .unwrap();
                    key.name = Some("Send payment".into());
                }
                "namesake" => {
                    state.listener_front = Some(state.front.clone());
                    state.front = Front::App("other.calculator".into());
                }
                _ => state.without_changes = true,
            }
        }
        let mut again = how.clone();
        if case == "protected" {
            again.keep_out.push("protected.app".into());
            phone.tell();
        }
        let done = clear_once(&control, again).await;
        assert_eq!(done.outcome, Outcome::NotSent, "{case}: {done:?}");
        // Restore the former signals without publishing a new layout.
        // Only a new AX scan can see the replacement at the same pixels.
        {
            let mut state = phone.state();
            state.front = Front::App(CALCULATOR.into());
            state.listener_front = None;
            state.keypad = Some(0);
            state.without_changes = false;
            state.no_surface = !matches!(case, "height" | "width" | "bounds");
            let tree = state.tree.as_mut().unwrap();
            tree.orientation = Some(Orientation::Portrait);
            tree.size = Some((428., 926.));
            if let Some(key) = tree
                .elements
                .iter_mut()
                .find(|e| e.name.as_deref() == Some(CLEAR))
            {
                key.name = Some("Send payment".into());
            }
        }
        if matches!(case, "lock" | "protected") {
            phone.tell();
        }
        calls.clear();
        let began = Instant::now();
        let retry = clear_once(&control, how).await;
        let trace = calls.since(began);
        assert_eq!(retry.outcome, Outcome::NotSent, "{case}: {retry:?}");
        assert!(
            trace.iter().any(|c| c.call == "read elements"),
            "{case}: {retry:?} {trace:?}"
        );
        assert!(
            !phone.actions().iter().any(|a| a.starts_with("down")),
            "{case}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn device555_handles_finishing_during_the_last_highlight_keep_clear_evidence() {
    let store = temporary();
    {
        let (phone, control, calls) = setup(store.dir());
        stationary_pad(&phone);
        run(&control, &calls, true).await;
    }
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    let device = phone.clone();
    phone.after_reading(move || {
        device.state().decoding_until = Some(Instant::now() + 120 * MS);
    });
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    assert_eq!(calls.skips().ac_skip, None);
    result_and_seen_clear(&phone, &control, &calls, true).await;
}

#[test]
fn device553_slow_decoder_keeps_the_pad_display_and_clear() {
    let burst = crate::control::iphone::Reel::slow_burst();
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(learn_from_video(burst));
}

// Direct confirmation completes during arming, before the listener has
// published anything but Home. Keep the launch reply as the deadline anchor.
fn delayed_home(phone: &Fake, launch: u32, last: u32) {
    stationary_pad(phone);
    let mut state = phone.state();
    state.list_faults.clear();
    state.listener_front = Some(Front::Home);
    state.launch_samples.extend([
        Ok(Front::App(CALCULATOR.into())),
        Err(Fault::ForegroundChanged),
        Err(Fault::ForegroundChanged),
        Ok(Front::Home),
    ]);
    let pace = state.pace.as_mut().unwrap();
    pace.launch = launch * MS;
    pace.ready = (145 - launch) * MS;
    pace.front = 50 * MS;
    let began = Instant::now();
    let device = phone.clone();
    tokio::spawn(async move {
        let at = |ms| tokio::time::sleep_until(began + ms * MS);
        at(launch - 1).await;
        {
            // A delayed heartbeat forces direct confirmation during arming.
            let state = device.state();
            state.log.app_state(Front::Home, false, false);
            state
                .heard
                .as_ref()
                .unwrap()
                .send_modify(|h| h.as_mut().unwrap().asked -= 2000 * MS);
        }
        for (start, duration) in [(130, 782), (900, 532), (1400, last), (1900, 250)] {
            at(start).await;
            device.state().pace.as_mut().unwrap().front = duration * MS;
        }
    });
}

#[tokio::test(start_paused = true)]
async fn device554_home_before_the_first_listener_arrival() {
    let store = temporary();
    for cold in [true, false] {
        let (phone, control, calls) = setup(store.dir());
        delayed_home(&phone, 73, 533);
        phone
            .state()
            .tree
            .as_mut()
            .unwrap()
            .elements
            .last_mut()
            .unwrap()
            .traits = Some((1 << 33) | (1 << 42));
        let began = Instant::now();
        let arrive = async {
            sleep(2050 * MS).await;
            phone.state().listener_front = None;
            phone.tell();
            phone.moves();
        };
        let (report, ()) = tokio::join!(control.taps_with_result(open_sum()), arrive);
        let trace = calls.since(began);
        assert_eq!(
            report.done.len(),
            11,
            "{:?} {report:?} {trace:?}",
            *calls.skips()
        );
        let lists: Vec<_> = trace
            .iter()
            .filter(|c| c.call == "app in front")
            .map(|c| (c.at_ms, c.at_ms + c.ms))
            .collect();
        if !cold {
            assert_eq!(
                &lists[1..4],
                &[(145, 927), (927, 1459), (1459, 1992)],
                "{trace:?}"
            );
        }
        assert_eq!(calls.skips().front_changed, Some(2));
        assert_eq!(calls.skips().front_home, Some(1));
        let tap = first_touch(&trace);
        assert!(tap >= 2200);
        let reads = trace.iter().filter(|c| c.call == "read elements");
        let scan = if cold {
            // The screen moved at 2100, so an earlier reading is dropped.
            last_reading(&trace)
        } else {
            reads.map(|c| c.at_ms).next().unwrap()
        };
        assert!(scan >= 2200, "{trace:?}");
        assert_eq!(scan < tap, cold, "{trace:?}");
        assert_eq!(
            phone
                .actions()
                .iter()
                .filter(|a| a.starts_with("down "))
                .count(),
            10
        );
        assert!(
            store.dir().join("fixed-layout.json").is_file(),
            "{:?}",
            *calls.skips()
        );
        result_and_seen_clear(&phone, &control, &calls, true).await;
    }
}

#[tokio::test(start_paused = true)]
async fn device554_home_retry_cannot_hide_a_return_or_another_app() {
    use crate::control::{Reason, TapsStop};
    for case in ["returned", "persistent", "other", "protected"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        delayed_home(&phone, 62, 533);
        let mut batch = open_sum();
        batch.keep_out.push("protected.app".into());
        let began = Instant::now();
        let expected = match case {
            "returned" => {
                let device = phone.clone();
                tokio::spawn(async move {
                    sleep(900 * MS).await;
                    device.state().listener_front = None;
                    device.tell();
                    sleep(1000 * MS).await;
                    device.state().listener_front = Some(Front::Home);
                    device.tell();
                });
                // The reading that it left under has to end first.
                2180
            }
            "persistent" => {
                phone
                    .state()
                    .launch_samples
                    .extend(std::iter::repeat_n(Ok(Front::Home), 8));
                5062
            }
            _ => {
                phone
                    .state()
                    .launch_samples
                    .push_back(Ok(Front::App(format!("{case}.app"))));
                3520
            }
        };
        let report = control.tap_sequence(batch).await;
        let trace = calls.since(began);
        let reason = report
            .stopped
            .as_ref()
            .and_then(|s| s.report.reason.as_ref());
        match (case, reason) {
            ("protected", Some(Reason::KeptOut(Front::App(id)))) if id == "protected.app" => {}
            (
                "other",
                Some(Reason::WrongApp {
                    actual: Front::App(id),
                    ..
                }),
            ) if id == "other.app" => {}
            (
                "returned" | "persistent",
                Some(Reason::WrongApp {
                    actual: Front::Home,
                    ..
                }),
            ) => {}
            _ => panic!("{case}: {report:?} {trace:?}"),
        }
        assert_eq!(began.elapsed(), expected * MS, "{case}: {trace:?}");
        assert_eq!(calls.skips().taps_stop, Some(TapsStop::Reconcile));
        // With apps to keep out, nothing is read before a list names the app.
        let known = trace.iter().find(|c| c.call == "app in front").unwrap();
        let read = trace.iter().find(|c| c.call == "read elements").unwrap();
        assert!(read.at_ms >= known.at_ms + known.ms, "{trace:?}");
        assert!(!trace.iter().any(|c| c.call == "touch"));
        assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
    }
}

#[tokio::test(start_paused = true)]
async fn device553_home_list_after_listener_settled_during_launch() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    {
        let mut state = phone.state();
        state.list_faults.clear();
        state.pace.as_mut().unwrap().front = 632 * MS;
        state.pace.as_mut().unwrap().ready = 104 * MS;
        state.launch_samples.extend([
            Err(Fault::ForegroundChanged),
            Err(Fault::ForegroundChanged),
            Ok(Front::Home),
        ]);
    }
    let began = Instant::now();
    let settle = async {
        sleep(1900 * MS).await;
        let state = phone.state();
        assert!(state.pending_keypad_list);
        state.log.reconciled();
    };
    let (report, ()) = tokio::join!(control.taps_with_result(open_sum()), settle);
    let trace = calls.since(began);
    assert_eq!(calls.skips().front_changed, Some(2));
    assert_eq!(calls.skips().front_home, Some(1));
    let third = trace
        .iter()
        .filter(|c| c.call == "app in front")
        .nth(2)
        .unwrap();
    assert_eq!(
        report.done.len(),
        11,
        "{:?} {:?} {report:?} {trace:?}",
        began.elapsed(),
        *calls.skips()
    );
    assert!(first_touch(&trace) > third.at_ms + third.ms);
}

#[tokio::test]
async fn burst_recovery_learns_the_pad_reads_one_display_and_clears_without_ax() {
    let burst = crate::control::iphone::Reel::recovered_burst().await;
    learn_from_video(burst).await;
}

#[tokio::test]
async fn rtcp_ios27_keeps_the_pad_reads_one_display_and_clears_without_ax() {
    let frame = crate::control::iphone::Reel::ios27_frames().await;
    learn_from_video(Ok(frame)).await;
}

async fn learn_from_video(burst: Result<crate::control::TapFrame, crate::control::VideoSkip>) {
    tokio::time::pause();
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    {
        let mut state = phone.state();
        state.burst = Some(burst);
        state.list_faults.push_back(Fault::ForegroundChanged);
        state
            .tree
            .as_mut()
            .unwrap()
            .elements
            .last_mut()
            .unwrap()
            .traits = Some((1 << 33) | (1 << 42));
    }
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11, "{report:?}");
    assert!(
        store.dir().join("fixed-layout.json").is_file(),
        "{:?}",
        *calls.skips()
    );
    assert_eq!(calls.skips().front_changed, Some(2));
    result_and_seen_clear(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn device27_korean_display_with_both_traits_needs_only_one_identifier() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    phone
        .state()
        .tree
        .as_mut()
        .unwrap()
        .elements
        .last_mut()
        .unwrap()
        .traits = Some((1 << 33) | (1 << 42));
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    assert_eq!(calls.skips().display_skip, None);
    read_result(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn late_launch_evidence_learns_and_reads_one_display() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    let until = Instant::now() + 900 * MS;
    phone.state().moving_keypad = true;
    phone.state().decoding_until = Some(until);
    let device = phone.clone();
    tokio::spawn(async move {
        tokio::time::sleep_until(until).await;
        device.state().moving_keypad = false;
    });
    let began = Instant::now();
    let report = control.taps_with_result(open_sum()).await;
    let trace = calls.since(began);
    assert_eq!(report.done.len(), 11, "{report:?} {trace:?}");
    assert!(
        store.dir().join("fixed-layout.json").is_file(),
        "{:?} {trace:?}",
        *calls.skips()
    );
    assert_eq!(
        trace.iter().filter(|c| c.call == "read elements").count(),
        1
    );
    result_and_seen_clear(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn result_survives_the_gap_between_a_direct_answer_and_its_heartbeat() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    run(&control, &calls, true).await;
    let how = read_result(&phone, &control, &calls, true).await;
    let began = Instant::now();
    {
        let mut state = phone.state();
        state.pace.as_mut().unwrap().front = Duration::ZERO;
        state
            .heard
            .as_ref()
            .unwrap()
            .send_modify(|h| h.as_mut().unwrap().asked -= 2000 * MS);
    }
    assert_eq!(
        control.front().await.unwrap(),
        Front::App(CALCULATOR.into())
    );
    phone.state().pace.as_mut().unwrap().front = 250 * MS;
    sleep(20 * MS).await;
    let done = clear_once(&control, how).await;
    let trace = calls.since(began);
    assert_eq!(done.outcome, Outcome::Sent, "{done:?}");
    assert_eq!(calls.skips().ac_skip, None, "{trace:?}");
    assert!(
        !trace.iter().any(|c| c.call == "read elements"),
        "{trace:?}"
    );
    assert!(began.elapsed() < 1000 * MS);
}

#[tokio::test(start_paused = true)]
async fn late_result_frame_keeps_the_delivered_clear() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    run(&control, &calls, true).await;
    phone.state().decoding_until = Some(Instant::now() + 390 * MS);
    result_and_seen_clear(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn late_full_result_frame_keeps_the_delivered_clear() {
    for delay in [390, 800] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        stationary_pad(&phone);
        {
            let mut state = phone.state();
            let tree = state.tree.as_mut().unwrap();
            tree.has_ids = true;
            tree.elements.last_mut().unwrap().handle = None;
        }
        run(&control, &calls, true).await;
        phone.state().decoding_until = Some(Instant::now() + delay * MS);
        result_and_seen_clear(&phone, &control, &calls, false).await;
    }
}

#[tokio::test(start_paused = true)]
async fn relaunch_invalidated_arm_sample_only_repeats_the_question() {
    for (veto, moving) in [(false, false), (false, true), (true, false), (true, true)] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        stationary_pad(&phone);
        phone.state().list_faults.clear();
        phone.state().moving_keypad = true;
        let device = phone.clone();
        phone.after_reading(move || {
            // The closing question and the invalidated reply after
            // permission both race motion. Only a settled listener and a
            // new question may authorize the row.
            if !moving {
                let listener = device.clone();
                tokio::spawn(async move {
                    sleep(700 * MS).await;
                    listener.state().moving_keypad = false;
                    listener.tell();
                });
            }
            let mut state = device.state();
            state.launch_samples.extend([
                Ok(Front::App(CALCULATOR.into())),
                Err(Fault::ForegroundChanged),
            ]);
            if veto {
                state
                    .launch_samples
                    .push_back(Ok(Front::App("protected.app".into())));
            }
        });
        let mut batch = open_sum();
        batch.keep_out.push("protected.app".into());
        let began = Instant::now();
        let report = control.tap_sequence(batch).await;
        let trace = calls.since(began);
        assert_eq!(
            report.stopped.is_some(),
            veto || moving,
            "{report:?} {trace:?}"
        );
        // A listener that goes on moving is refused before that question.
        assert_eq!(
            calls.skips().front_changed,
            (!moving).then_some(1),
            "{trace:?}"
        );
        assert_eq!(trace.iter().filter(|c| c.call == "launch").count(), 1);
        assert_eq!(trace.iter().any(|c| c.call == "touch"), !veto && !moving);
        if veto || moving {
            assert_eq!(
                calls.skips().taps_stop,
                Some(match moving {
                    true => crate::control::TapsStop::RowDirection,
                    false => crate::control::TapsStop::Permit,
                })
            );
        }
    }
}

fn stationary_pad(phone: &Fake) {
    korean_pad(phone);
    let mut s = phone.state();
    s.stationary = true;
    s.dated_video = None;
    s.list_faults.push_back(Fault::ForegroundChanged);
    s.pace.as_mut().unwrap().front = 250 * MS;
    let tree = s.tree.as_mut().unwrap();
    // The quick first AX dump has the handle and trait, no identifiers.
    tree.has_ids = false;
    tree.elements.last_mut().unwrap().identifier = None;
}

#[tokio::test(start_paused = true)]
async fn stationary_ios27_learns_reconnects_and_clears_across_foreground_races() {
    let store = temporary();
    for cold in [true, false] {
        let (phone, control, calls) = setup(store.dir());
        stationary_pad(&phone);
        let began = Instant::now();
        let report = control.taps_with_result(open_sum()).await;
        let measured = calls.since(began);
        assert_eq!(report.done.len(), 11, "{report:?} {measured:?}");
        assert!(phone.state().list_faults.is_empty());
        assert!(store.dir().join("fixed-layout.json").is_file());
        let first = measured.iter().find(|c| c.call == "touch").unwrap();
        let scans: Vec<_> = measured
            .iter()
            .filter(|c| c.call == "read elements")
            .collect();
        assert_eq!(scans.len(), 1, "{measured:?}");
        assert_eq!(scans[0].ms, 1240);
        assert_eq!(scans[0].at_ms < first.at_ms, cold, "{measured:?}");
        if !cold {
            assert!(first.at_ms < 1000, "{measured:?}");
            eprintln!("stationary reconnect first contact {} ms", first.at_ms);
        }
        result_and_seen_clear(&phone, &control, &calls, true).await;
    }
}

#[tokio::test(start_paused = true)]
async fn stationary_reconnect_stops_at_permission_if_evidence_is_lost() {
    for case in [
        "lock",
        "touch",
        "switch",
        "namesake",
        "half turn",
        "stream",
        "decoder",
        "pixels",
    ] {
        let store = temporary();
        {
            let (phone, control, calls) = setup(store.dir());
            stationary_pad(&phone);
            run(&control, &calls, true).await;
        }
        let (phone, control, calls) = setup(store.dir());
        stationary_pad(&phone);
        let device = phone.clone();
        let control = control.asking_first(move || {
            let mut state = device.state();
            if state.front == Front::App(CALCULATOR.into()) {
                match case {
                    "lock" => state.log.record(&Front::Locked),
                    "touch" => state.log.changed(true),
                    "switch" => state.log.record(&Front::App("protected.app".into())),
                    "namesake" => {
                        state.listener_front = Some(state.front.clone());
                        state.front = Front::App("other.calculator".into());
                    }
                    "half turn" => {
                        state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
                    }
                    "stream" => state.without_changes = true,
                    "decoder" => state.frozen_frame = Some(Instant::now() - 500 * MS),
                    "pixels" => state.keypad = Some(200),
                    _ => unreachable!(),
                }
                state.log.record(&Front::App(CALCULATOR.into()));
                state.log.reconciled();
            }
            Ok(())
        });
        let began = Instant::now();
        let mut batch = open_sum();
        batch.keep_out.push("protected.app".into());
        let report = control.tap_sequence(batch).await;
        let measured = calls.since(began);
        assert!(report.stopped.is_some(), "{case}: {report:?}");
        assert!(
            !measured.iter().any(|c| c.call == "touch"),
            "{case}: {measured:?}"
        );
        assert!(
            !phone.actions().iter().any(|a| a.starts_with("down")),
            "{case}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn device548_reconcile_a_lagging_home_list_from_a_watched_app() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    phone.show(Front::App("previous.app".into()));
    phone.tell();
    {
        let mut state = phone.state();
        state.list_faults.clear();
        state.pace.as_mut().unwrap().front = 631 * MS;
        state.pace.as_mut().unwrap().ready = 79 * MS;
        state.launch_samples.extend([
            Err(Fault::ForegroundChanged),
            Err(Fault::ForegroundChanged),
            Ok(Front::Home),
        ]);
        state
            .tree
            .as_mut()
            .unwrap()
            .elements
            .last_mut()
            .unwrap()
            .traits = Some((1 << 33) | (1 << 42));
    }
    let began = Instant::now();
    let report = control.taps_with_result(open_sum()).await;
    let trace = calls.since(began);
    assert_eq!(
        report.done.len(),
        11,
        "{:?} {:?} {report:?} {trace:?}",
        began.elapsed(),
        *calls.skips()
    );
    assert_eq!(calls.skips().front_changed, Some(2));
    assert_eq!(calls.skips().front_home, Some(1));
    let actions = phone.actions();
    for edge in ["down ", "up "] {
        assert_eq!(actions.iter().filter(|a| a.starts_with(edge)).count(), 10);
    }
    // The reading overlaps the list, but nothing is tapped before it.
    assert!(first_touch(&trace) > 2055);
    read_result(&phone, &control, &calls, true).await;
}

#[tokio::test(start_paused = true)]
async fn launch_samples_wait_for_home_to_leave_before_selecting_keys() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    korean_pad(&phone);
    phone
        .state()
        .launch_samples
        .extend([Ok(Front::Home), Ok(Front::Home)]);
    let began = Instant::now();
    let report = control.tap_sequence(open_sum()).await;
    let trace = calls.since(began);
    assert_eq!(report.done.len(), 11, "{report:?} {trace:?}");
    assert!(trace.iter().find(|c| c.call == "touch").unwrap().at_ms >= 2000);
    assert_eq!(trace.iter().filter(|c| c.call == "launch").count(), 1);
    assert_eq!(calls.skips().front_home, Some(2));
}

#[tokio::test(start_paused = true)]
async fn launch_samples_stop_at_the_launch_deadline_with_the_last_home_answer() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    korean_pad(&phone);
    phone
        .state()
        .launch_samples
        .extend(std::iter::repeat_n(Ok(Front::Home), 12));
    let began = Instant::now();
    let report = control.tap_sequence(open_sum()).await;
    let elapsed = began.elapsed();
    let trace = calls.since(began);
    let launch = trace.iter().find(|c| c.call == "launch").unwrap();
    let deadline = Duration::from_millis(launch.at_ms + launch.ms) + Limits::default().settle;
    assert_eq!(report.done.len(), 1, "{report:?}");
    assert!(
        matches!(
            report
                .stopped
                .as_ref()
                .and_then(|s| s.report.reason.as_ref()),
            Some(crate::control::Reason::WrongApp {
                actual: Front::Home,
                ..
            })
        ),
        "{report:?}"
    );
    assert!(!trace.iter().any(|c| c.call == "touch"));
    assert!(calls.skips().front_home.unwrap() > 1);
    eprintln!("persistent Home stopped at {elapsed:?}, launch deadline {deadline:?}");
    assert_eq!(elapsed, deadline, "{trace:?}");
}

#[tokio::test(start_paused = true)]
async fn launch_samples_cannot_authorize_another_app_or_a_lock() {
    for answer in [
        Front::App("other.app".into()),
        Front::Locked,
        Front::App("protected.app".into()),
    ] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        korean_pad(&phone);
        let mut batch = open_sum();
        let protected = answer == Front::App("protected.app".into());
        if protected {
            batch.keep_out.push("protected.app".into());
            phone.state().launch_samples.push_back(Ok(Front::Home));
        }
        phone.state().launch_samples.push_back(Ok(answer));
        let began = Instant::now();
        let report = control.tap_sequence(batch).await;
        let trace = calls.since(began);
        // An app to keep out already ends the launch itself.
        assert_eq!(report.done.len(), usize::from(!protected), "{report:?}");
        assert!(phone.state().launch_samples.is_empty());
        if protected {
            assert_eq!(calls.skips().front_home, Some(1));
            assert!(
                matches!(
                    report
                        .stopped
                        .as_ref()
                        .and_then(|s| s.report.reason.as_ref()),
                    Some(crate::control::Reason::KeptOut(_))
                ),
                "{report:?}"
            );
        }
        assert!(!trace.iter().any(|c| c.call == "touch"));
        // A reading may overlap the question, unless an app is to be kept
        // out. Nothing that it says is used.
        assert!(!protected || !trace.iter().any(|c| c.call == "read elements"));
        assert_eq!(
            calls.skips().taps_stop,
            Some(match protected {
                true => crate::control::TapsStop::Launch,
                false => crate::control::TapsStop::Reconcile,
            })
        );
        assert!(began.elapsed() < Limits::default().settle);
    }
}

#[tokio::test(start_paused = true)]
async fn launch_samples_invalidated_after_permission_need_a_new_direct_answer() {
    for other in [false, true] {
        let store = temporary();
        {
            let (phone, control, calls) = setup(store.dir());
            stationary_pad(&phone);
            run(&control, &calls, true).await;
        }
        let (phone, control, calls) = setup(store.dir());
        stationary_pad(&phone);
        let device = phone.clone();
        let injected = std::sync::Once::new();
        let control = control.asking_first(move || {
            let mut state = device.state();
            if state.front == Front::App(CALCULATOR.into()) {
                injected.call_once(|| {
                    state
                        .launch_samples
                        .push_back(Err(Fault::ForegroundChanged));
                    if other {
                        state
                            .launch_samples
                            .push_back(Ok(Front::App("other.app".into())));
                    }
                });
            }
            Ok(())
        });
        let began = Instant::now();
        let report = control.tap_sequence(open_sum()).await;
        let trace = calls.since(began);
        assert_eq!(report.stopped.is_some(), other, "{report:?} {trace:?}");
        assert_eq!(trace.iter().any(|c| c.call == "touch"), !other);
        assert_eq!(calls.skips().front_changed, Some(2), "{trace:?}");
        assert!(phone.state().launch_samples.is_empty());
        assert!(!trace.iter().any(|c| c.call == "read elements"));
    }
}

#[tokio::test(start_paused = true)]
async fn launch_samples_invalidated_while_closing_the_scan_are_asked_again() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    korean_pad(&phone);
    let began = Instant::now();
    let invalidate = async {
        sleep(1200 * MS).await;
        phone
            .state()
            .launch_samples
            .extend([Err(Fault::ForegroundChanged), Err(Fault::ForegroundChanged)]);
    };
    let (report, ()) = tokio::join!(control.tap_sequence(open_sum()), invalidate);
    let trace = calls.since(began);
    assert_eq!(report.done.len(), 11, "{report:?} {trace:?}");
    assert!(phone.state().launch_samples.is_empty());
    assert_eq!(trace.iter().filter(|c| c.call == "launch").count(), 1);
}

#[tokio::test(start_paused = true)]
async fn launch_samples_without_video_discard_the_file_and_read_ax() {
    for case in [
        "stream",
        "missing",
        "replaced",
        "namesake",
        "turn",
        "protected",
        "locked",
    ] {
        let store = temporary();
        {
            let (phone, control, calls) = setup(store.dir());
            stationary_pad(&phone);
            run(&control, &calls, true).await;
        }
        let (phone, control, calls) = setup(store.dir());
        stationary_pad(&phone);
        {
            let mut state = phone.state();
            if case == "missing" {
                state.trouble = Trouble::Frozen;
                state.pace.as_mut().unwrap().front = 700 * MS;
                state.list_faults.clear();
                state
                    .launch_samples
                    .extend([Err(Fault::ForegroundChanged), Err(Fault::ForegroundChanged)]);
            } else {
                state.without_changes = true;
            }
            if case == "replaced" {
                state.tree.as_mut().unwrap().elements[1].name = Some("Send payment".into());
            }
        }
        let device = phone.clone();
        let intervened = Arc::new(std::sync::Once::new());
        let permit = intervened.clone();
        let control = control.asking_first(move || {
            let mut state = device.state();
            if state.front == Front::App(CALCULATOR.into()) {
                permit.call_once(|| match case {
                    "turn" => {
                        state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
                    }
                    "namesake" | "protected" | "locked" => {
                        state.listener_front = Some(state.front.clone());
                        state.front = match case {
                            "namesake" => Front::App("other.calculator".into()),
                            "protected" => Front::App("protected.app".into()),
                            _ => Front::Locked,
                        };
                    }
                    _ => (),
                });
            }
            Ok(())
        });
        let mut batch = open_sum();
        batch.keep_out.push("protected.app".into());
        let began = Instant::now();
        let report = control.tap_sequence(batch).await;
        let trace = calls.since(began);
        assert!(!store.dir().join("fixed-layout.json").exists());
        if case == "missing" {
            let timing = serde_json::json!(*calls.skips());
            assert_eq!(timing["video_skip"], "no_keyframe", "{timing}");
        }
        if !matches!(case, "stream" | "missing") {
            if case != "replaced" {
                assert!(intervened.is_completed(), "{case}: {trace:?}");
            }
            assert!(
                trace.iter().any(|c| c.call == "read elements"),
                "{case}: {trace:?}"
            );
            assert!(report.stopped.is_some(), "{case}: {report:?}");
            assert!(!trace.iter().any(|c| c.call == "touch"));
            assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
            continue;
        }
        assert_eq!(report.done.len(), 11, "{report:?} {trace:?}");
        let first = trace.iter().position(|c| c.call == "touch").unwrap();
        let scan = trace[..first]
            .iter()
            .find(|c| c.call == "read elements")
            .unwrap();
        if case == "missing" {
            assert!(scan.at_ms >= 2250, "{trace:?}");
            assert_eq!(calls.skips().front_changed, Some(2));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn timing_reports_only_fixed_codes_and_resets_between_commands() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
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
    assert_eq!(
        serde_json::json!(*calls.skips()),
        serde_json::json!({
            "display_skip": "handle",
            "front_changed": 1,
            "launch": {
                "before_ms": 0, "home_ms": 0, "home": "not_needed",
                "opened_ms": 75, "opened_by": "notice",
                "stopped_ms": 50, "still_ms": 300, "listener_ms": 600,
                "app_asked": 4, "app_unused": { "all": 1, "news": 1 },
                "text_ms": 300, "dropped": 0,
                "chosen_ms": 1910, "checked_ms": 2280, "redraws": 0,
                "late": false, "pad": "yes"
            }
        })
    );
    calls.clear();
    assert_eq!(serde_json::json!(*calls.skips()), serde_json::json!({}));
}

fn first_touch(trace: &[crate::cli::calls::Call]) -> u64 {
    trace.iter().find(|c| c.call == "touch").unwrap().at_ms
}

/// When the reading began that the first tap went by.
fn last_reading(trace: &[crate::cli::calls::Call]) -> u64 {
    let touch = first_touch(trace);
    let reads = trace.iter().filter(|c| c.call == "read elements");
    reads
        .map(|c| c.at_ms)
        .filter(|at| *at < touch)
        .max()
        .unwrap()
}

async fn read_result(phone: &Fake, control: &Control, calls: &Calls, single: bool) -> Read {
    read_result_calls(phone, control, calls, single).await.0
}

async fn read_result_calls(
    phone: &Fake,
    control: &Control,
    calls: &Calls,
    single: bool,
) -> (Read, Vec<crate::cli::calls::Call>) {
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
    let stationary = phone.state().stationary;
    if single && !stationary {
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
    (how, read)
}

async fn clear_once(control: &Control, how: Read) -> crate::control::Report {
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
    control.tap_read(tap, pick).await
}

#[tokio::test(start_paused = true)]
async fn resized_payment_key_discards_the_delivered_clear_map() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    phone.state().no_surface = false;
    phone.state().list_faults.clear();
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11, "{report:?}");
    let how = read_result(&phone, &control, &calls, true).await;
    assert_eq!(calls.skips().ac_skip, None);
    let file = store.dir().join("fixed-layout.json");
    assert!(file.is_file());
    {
        let mut state = phone.state();
        state.actions.clear();
        let tree = state.tree.as_mut().unwrap();
        assert_eq!(tree.size, Some((428., 926.)));
        tree.size = Some((428., 866.));
        let clear = tree
            .elements
            .iter_mut()
            .find(|e| e.name.as_deref() == Some(CLEAR))
            .unwrap();
        clear.name = Some("Send payment".into());
    }
    let refused = clear_once(&control, how.clone()).await;
    assert_eq!(refused.outcome, Outcome::NotSent, "{refused:?}");
    assert!(!file.exists());
    // Restore only the height. A surviving result map would still authorize
    // the old key at the same coordinates, with identical simulated pixels.
    phone.state().tree.as_mut().unwrap().size = Some((428., 926.));
    calls.clear();
    let began = Instant::now();
    let next = clear_once(&control, how).await;
    let trace = calls.since(began);
    assert_eq!(next.outcome, Outcome::NotSent, "{next:?} {trace:?}");
    assert!(trace.iter().any(|c| c.call == "read elements"), "{trace:?}");
    assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
}

#[tokio::test(start_paused = true)]
async fn rtcp_reports_without_rtp_cannot_clear_a_replaced_key() {
    replaced_key_after_reports(VideoLoss::Silence).await;
}

#[tokio::test(start_paused = true)]
async fn rtcp_expired_baseline_cannot_clear_a_replaced_key() {
    replaced_key_after_reports(VideoLoss::ExpiredTail).await;
}

#[tokio::test(start_paused = true)]
async fn rtcp_missing_tail_cannot_clear_a_replaced_key() {
    replaced_key_after_reports(VideoLoss::MissingTail).await;
}

#[tokio::test(start_paused = true)]
async fn rtcp_duplicate_rtp_cannot_clear_a_replaced_key() {
    replaced_key_after_reports(VideoLoss::Duplicates).await;
}

#[tokio::test(start_paused = true)]
async fn rtcp_late_packet_cannot_mask_a_lost_payment_key_change() {
    replaced_key_after_reports(VideoLoss::DelayedPacket).await;
}

#[tokio::test(start_paused = true)]
async fn rtcp_switching_octet_counts_cannot_clear_a_replaced_key() {
    replaced_key_after_reports(VideoLoss::Switch).await;
}

#[tokio::test(start_paused = true)]
async fn burst_incomplete_idr_cannot_clear_a_replaced_key() {
    replaced_key(VideoLoss::Incomplete, 0).await;
}

#[tokio::test(start_paused = true)]
async fn device553_queue_reset_cannot_clear_a_replaced_key() {
    replaced_key(VideoLoss::Overflow, 0).await;
}

#[derive(Clone, Copy)]
enum VideoLoss {
    Overflow,
    Switch,
    Incomplete,
    DelayedPacket,
    Silence,
    MissingTail,
    ExpiredTail,
    Duplicates,
}

async fn replaced_key_after_reports(loss: VideoLoss) {
    for header in [0, 20] {
        replaced_key(loss, header).await;
    }
}

async fn replaced_key(loss: VideoLoss, header: u32) {
    use crate::control::{VideoSkip, iphone::Reel};

    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    phone.state().no_surface = false;
    phone.state().list_faults.clear();
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11, "{report:?}");
    let how = read_result(&phone, &control, &calls, true).await;
    let crate::control::TapFrame::Current { came, .. } = phone.tap_frame() else {
        panic!("missing result picture");
    };
    let reel = if matches!(loss, VideoLoss::Overflow) {
        let reel = tokio::task::spawn_blocking(move || Reel::overloaded(came))
            .await
            .unwrap();
        tokio::time::sleep_until(came + 2330 * MS).await;
        reel
    } else if matches!(loss, VideoLoss::Incomplete) {
        let reel = Reel::incomplete_key(came);
        tokio::time::sleep_until(came + 2330 * MS).await;
        reel
    } else if matches!(loss, VideoLoss::ExpiredTail) {
        tokio::time::sleep_until(came + 2330 * MS).await;
        Reel::lost_tail_after_timeout(came, header)
    } else if matches!(loss, VideoLoss::Silence) {
        let (mut reel, octets) = Reel::reported_key(came, header, false);
        for second in 0..=12 {
            tokio::time::sleep_until(came + second * 1000 * MS).await;
            reel.sender_report(second, 14 + second, octets + (100 + header) * second);
            if second > 0 {
                reel.assert_rtcp_skip(VideoSkip::RtcpPackets);
            }
        }
        tokio::time::sleep_until(came + 12330 * MS).await;
        reel
    } else {
        let (mut reel, packets, octets, reason) = if matches!(loss, VideoLoss::DelayedPacket) {
            let (reel, octets) = Reel::delayed_packet_key(came, header);
            (reel, 15, octets, VideoSkip::RtcpOctets)
        } else {
            let duplicate = matches!(loss, VideoLoss::Duplicates);
            let (reel, octets) = Reel::reported_key(came, header, duplicate);
            if matches!(loss, VideoLoss::Switch) {
                // Count the five key packets in the opposite convention.
                let switched = octets - 5 * header + 5 * (20 - header);
                (reel, 14, switched, VideoSkip::RtcpOctets)
            } else {
                // A missing tail, or a one-packet advance hidden by replays.
                let packets = if duplicate { 15 } else { 74 };
                (
                    reel,
                    packets,
                    14_000 + packets * header,
                    VideoSkip::RtcpPackets,
                )
            }
        };
        for second in 1..=2 {
            tokio::time::sleep_until(came + second * 1000 * MS).await;
            reel.sender_report(second, packets, octets);
            reel.assert_rtcp_skip(reason);
        }
        tokio::time::sleep_until(came + 2330 * MS).await;
        reel
    };
    {
        let mut s = phone.state();
        s.reel = Some(Box::new(reel));
        let keys = &mut s.tree.as_mut().unwrap().elements;
        let clear = keys
            .iter_mut()
            .find(|e| e.name.as_deref() == Some(CLEAR))
            .unwrap();
        clear.name = Some("Send payment".into());
        s.actions.clear();
    }
    calls.clear();
    let done = clear_once(&control, how).await;
    let trace = calls.since(came);
    assert!(
        !phone.actions().iter().any(|a| a.starts_with("down")),
        "{done:?} {trace:?}"
    );
    assert_eq!(done.outcome, Outcome::NotSent);
}

async fn retry_after_permission(ac: bool, lost: bool) {
    let store = temporary();
    {
        let (phone, control, calls) = setup(store.dir());
        stationary_pad(&phone);
        run(&control, &calls, true).await;
    }
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    let how = if ac {
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        Some(read_result(&phone, &control, &calls, true).await)
    } else {
        None
    };
    phone.state().actions.clear();
    calls.clear();
    let device = phone.clone();
    let once = std::sync::atomic::AtomicBool::new(false);
    let control = control.asking_first(move || {
        let mut state = device.state();
        if state.front == Front::App(CALCULATOR.into())
            && !once.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            state.list_faults.push_back(Fault::ForegroundChanged);
            if lost {
                state.list_faults.push_back(Fault::Lost("tunnel".into()));
            }
        }
        Ok(())
    });
    let began = Instant::now();
    let reason = if let Some(how) = how {
        let done = clear_once(&control, how).await;
        assert_eq!(done.outcome == Outcome::Sent, !lost, "{done:?}");
        done.reason
    } else {
        let report = control.tap_sequence(open_sum()).await;
        assert_eq!(report.done.len(), if lost { 1 } else { 11 }, "{report:?}");
        report.stopped.and_then(|stop| stop.report.reason)
    };
    if lost {
        assert!(
            matches!(reason, Some(crate::control::Reason::Phone(Fault::Lost(_)))),
            "{reason:?}"
        );
    } else {
        assert!(reason.is_none(), "{reason:?}");
    }
    let trace = calls.since(began);
    assert!(phone.state().list_faults.is_empty());
    assert!(
        !trace.iter().any(|c| c.call == "read elements"),
        "{trace:?}"
    );
    assert_eq!(
        phone
            .actions()
            .iter()
            .filter(|a| a.starts_with("down"))
            .count(),
        if lost {
            0
        } else if ac {
            1
        } else {
            10
        }
    );
}

#[tokio::test(start_paused = true)]
async fn retry_after_permission_on_reconnect() {
    retry_after_permission(false, false).await;
}

#[tokio::test(start_paused = true)]
async fn retry_after_permission_on_clear() {
    retry_after_permission(true, false).await;
}

#[tokio::test(start_paused = true)]
async fn retry_after_permission_preserves_tunnel_loss_and_sends_nothing() {
    for ac in [false, true] {
        retry_after_permission(ac, true).await;
    }
}

#[tokio::test(start_paused = true)]
async fn stationary_clear_stops_if_the_stream_disappears_after_the_result() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    stationary_pad(&phone);
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    let how = read_result(&phone, &control, &calls, true).await;
    phone.state().without_changes = true;
    calls.clear();
    let began = Instant::now();
    let done = clear_once(&control, how).await;
    assert_eq!(done.outcome, Outcome::NotSent, "{done:?}");
    assert!(!calls.since(began).iter().any(|c| c.call == "touch"));
}

async fn result_and_seen_clear(phone: &Fake, control: &Control, calls: &Calls, single: bool) {
    let how = read_result(phone, control, calls, single).await;
    let stationary = phone.state().stationary;
    let began = Instant::now();
    // Static decoded picture, live dated packets and lock heartbeats.
    if stationary {
        let mut state = phone.state();
        // One overdue publication forces a direct sample before AC.
        state
            .heard
            .as_ref()
            .unwrap()
            .send_modify(|h| h.as_mut().unwrap().asked -= 2000 * MS);
        state.list_faults.push_back(Fault::ForegroundChanged);
    } else {
        phone.state().frozen_frame.get_or_insert(began);
    }
    assert_eq!(
        control.front().await.unwrap(),
        Front::App(CALCULATOR.into())
    );
    let done = clear_once(control, how).await;
    let clear = calls.since(began);
    assert_eq!(done.outcome, Outcome::Sent, "{done:?} {clear:?}");
    assert!(
        !clear.iter().any(|c| c.call == "read elements"),
        "{clear:?}"
    );
    assert!(clear.iter().any(|c| c.call == "ask orientation"));
    if stationary {
        assert!(
            matches!(
                done.change,
                crate::control::Change::Changed | crate::control::Change::Same
            ),
            "{done:?}"
        );
        assert_eq!(calls.skips().ac_skip, None);
    }
    assert_eq!(
        clear.iter().filter(|c| c.call == "app in front").count(),
        1 + if stationary { 2 } else { 0 },
        "{clear:?}"
    );
    let app = clear.iter().rfind(|c| c.call == "app in front").unwrap();
    let direction = clear.iter().find(|c| c.call == "ask orientation").unwrap();
    assert_eq!(app.at_ms, direction.at_ms, "{clear:?}");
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
async fn idle_refresh_only_preserves_the_saved_pad_for_an_agreed_other_app() {
    for case in ["other", "conflict", "lock", "resize"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        run(&control, &calls, true).await;
        let path = store.dir().join("fixed-layout.json");
        let saved = fs::read(&path).unwrap();
        if case == "resize" {
            phone.state().tree.as_mut().unwrap().size = Some((428., 866.));
        } else {
            let mut other = keyboard();
            other.app_name = Some("Other".into());
            other.size = Some((428., 866.));
            let app = Front::App("com.example.other".into());
            phone.show(app.clone());
            phone.shows(other);
            if case != "other" {
                phone.state().listener_front = Some(app);
                phone.show(if case == "lock" {
                    Front::Locked
                } else {
                    Front::App("com.example.third".into())
                });
            }
        }
        calls.clear();
        let began = Instant::now();
        sleep(Duration::from_secs(3)).await;
        if case != "resize" {
            assert!(
                calls.since(began).iter().any(|c| c.call == "app in front"),
                "{case}"
            );
        }
        if case == "other" {
            assert_eq!(fs::read(path).unwrap(), saved);
        } else {
            assert!(!path.exists(), "{case}");
        }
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

    check_clear(&control, &calls).await;
    drop(times::forget(store.dir()).unwrap());
    assert!(!file.exists());
}

async fn check_clear(control: &Control, calls: &Calls) {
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
    assert_eq!(
        (
            count("app in front"),
            count("read elements"),
            count("ask orientation")
        ),
        (1, 0, 1)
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
    check_clear(&control, &calls).await;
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
        // Another app in between says nothing about the pad on disk.
        run(&control, &calls, case != "detour").await;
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
    if case == "native resize without file" {
        std::fs::remove_file(store.dir().join("fixed-layout.json")).unwrap();
    }
    if case.starts_with("native resize") {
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
    interrupted_launch("native resize without file").await;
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

#[tokio::test(start_paused = true)]
async fn device560_unsettled_arrival_and_a_lagging_home_list() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    {
        let mut state = phone.state();
        state.list_faults.clear();
        let pace = state.pace.as_mut().unwrap();
        pace.launch = 75 * MS;
        pace.ready = 72 * MS;
        pace.front = 650 * MS;
        state.launch_samples.extend([
            Err(Fault::ForegroundChanged),
            Err(Fault::ForegroundChanged),
            Ok(Front::Home),
        ]);
    }
    let began = Instant::now();
    let lists = async {
        sleep(76 * MS).await;
        let app = Front::App(CALCULATOR.into());
        let log = phone.state().log.clone();
        phone.state().listener_front = Some(app.clone());
        log.app_state(app.clone(), true, false);
        log.record_cached(&app);
        sleep(924 * MS).await;
        // The listener's list still sees the origin. No Home notification,
        // departure, or settled Calculator publication has intervened.
        phone.state().listener_front = Some(Front::Home);
        log.record(&Front::Home);
        log.reconciled();
        sleep(400 * MS).await;
        phone.state().listener_front = Some(app.clone());
        log.app_state(app.clone(), true, false);
        log.record_cached(&app);
        phone.state().pace.as_mut().unwrap().front = 654 * MS;
        sleep(700 * MS).await;
        phone.state().listener_front = None;
        phone.moves();
        phone.state().pace.as_mut().unwrap().front = 250 * MS;
    };
    let (report, ()) = tokio::join!(control.taps_with_result(open_sum()), lists);
    let trace = calls.since(began);
    let lists: Vec<_> = trace
        .iter()
        .filter(|c| c.call == "app in front")
        .map(|c| (c.at_ms, c.at_ms + c.ms))
        .collect();
    assert!(first_touch(&trace) > lists[2].1);
    assert_eq!(calls.skips().front_changed, Some(2));
    assert_eq!(report.done.len(), 11, "{:?}", report.stopped);
    assert_eq!(calls.skips().taps_stop, None);
    assert_eq!(calls.skips().front_home, Some(1));
    assert_eq!(
        phone
            .actions()
            .iter()
            .filter(|s| s.starts_with("down "))
            .count(),
        10
    );
    assert!(store.dir().join("fixed-layout.json").is_file());
    check_result_and_clears(&phone, &control, &calls, true).await;
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    run(&control, &calls, false).await;
}

#[tokio::test(start_paused = true)]
async fn device560_launch_quiet_after_the_last_keypad_redraw() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    let zoom = async {
        for n in 1..=15 {
            sleep(120 * MS).await;
            phone.state().keypad = Some(n);
            phone.stops_moving();
        }
        phone.state().keypad = Some(0);
    };
    let began = Instant::now();
    let (report, ()) = tokio::join!(control.taps_with_result(open_sum()), zoom);
    let trace = calls.since(began);
    assert_eq!(report.done.len(), 11, "{:?}", report.stopped);
    assert!(
        store.dir().join("fixed-layout.json").is_file(),
        "{:?} {trace:?}",
        *calls.skips()
    );
    assert_eq!(calls.skips().layout_skip, None);
    assert!(last_reading(&trace) >= 1950);
    check_result_and_clears(&phone, &control, &calls, true).await;
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    run(&control, &calls, false).await;
}

#[tokio::test(start_paused = true)]
async fn device560_eighty_decodes_during_key_feedback() {
    use crate::control::TapFrame;
    // Reproduce the size and extent of the observed luma delta, without
    // assuming anything about which key or animation produced it.
    let frame = |picture| TapFrame::Current {
        came: Instant::now(),
        picture: Arc::new(picture),
        generation: 1,
    };
    let plain = rusty_h265::Picture::new(1284, 2778, 1, 8, 8);
    let mut changed = plain.clone();
    for i in 0..458_361_usize {
        let offset = i * (1250 * 1874 - 1) / 458_360;
        changed.planes[0].row_mut(750 + offset / 1250)[31 + offset % 1250] = 190;
    }
    let (plain, changed) = (frame(plain), frame(changed));
    for restored in [true, false] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        phone.state().burst = Some(Ok(plain.clone()));
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        let stream = async {
            for n in 1..=80 {
                sleep(18 * MS).await;
                let mut state = phone.state();
                let current = if restored && n >= 70 {
                    &plain
                } else {
                    &changed
                };
                state.burst = Some(Ok(current.clone()));
                state.frozen_frame = Some(Instant::now());
                state.pulsing = n == 80;
            }
        };
        let ((_, trace), ()) = tokio::join!(
            read_result_calls(&phone, &control, &calls, restored),
            stream
        );
        assert_eq!(
            calls.skips().display_skip,
            (!restored).then_some(crate::control::SkipReason::Moving)
        );
        assert_eq!(
            trace.iter().filter(|c| c.call == "read elements").count(),
            usize::from(!restored)
        );
        assert_eq!(
            trace
                .iter()
                .filter(|c| c.call == "read element identifier")
                .count(),
            usize::from(restored)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn device560_clear_waits_for_an_in_flight_picture_at_lock_check() {
    for native in [false, true] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        phone.state().no_surface = native;
        phone.state().list_faults.clear();
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        let how = read_result(&phone, &control, &calls, true).await;
        for _ in 0..2 {
            calls.clear();
            let began = Instant::now();
            let device = phone.clone();
            phone.during_input(move || {
                let mut state = device.state();
                state.pulsing = false;
                state.frozen_frame = None;
                state.display_pixel = 255;
            });
            let stream = async {
                sleep(if native { 170 } else { 70 } * MS).await;
                phone.state().frozen_frame = Some(Instant::now());
                sleep(25 * MS).await;
                phone.state().pulsing = true;
            };
            let (done, ()) = tokio::join!(clear_once(&control, how.clone()), stream);
            let trace = calls.since(began);
            eprintln!("{:?} {:?} {trace:?}", began.elapsed(), *calls.skips());
            assert_eq!(done.outcome, Outcome::Sent, "{done:?}");
            assert!(!trace.iter().any(|c| c.call == "read elements"));
            assert!(began.elapsed() < 1000 * MS);
        }
    }
}

/// A comparison that fails without any news costs one reading and another
/// permission. Everything that says more than that still ends the request.
#[tokio::test(start_paused = true)]
async fn a_clear_is_read_once_more_if_nothing_speaks_against_it() {
    for (case, sent) in [
        ("refined", true),
        ("restless", true),
        ("gap", true),
        ("aged", true),
        ("aged for good", false),
        ("late", true),
        ("late for good", false),
        ("late, then visible", false),
        ("late, then revoked", false),
        ("refined twice", false),
        ("visible", false),
        ("touch", false),
        ("layout", false),
        ("unnamed", false),
        ("switch", false),
        ("protected", false),
        ("lock", false),
        ("silent switch", false),
        ("silent lock", false),
        ("silent turn", false),
        ("other key", false),
        ("changed after", false),
        ("switched after", false),
        ("turned after", false),
        ("revoked", false),
    ] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        phone.state().no_surface = true;
        phone.state().list_faults.clear();
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        let mut how = read_result(&phone, &control, &calls, true).await;
        how.keep_out.clear();
        let path = store.dir().join("fixed-layout.json");
        let saved = fs::read(&path).unwrap();
        calls.clear();
        phone.state().actions.clear();
        let began = Instant::now();
        let device = phone.clone();
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = asked.clone();
        let control = control.asking_first(move || {
            let turn = count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut state = device.state();
            if turn == 0 {
                let app = Front::App("com.example.bank".into());
                match case {
                    "gap" => state.log.misses_a_beat(),
                    "touch" => state.log.is_touched(),
                    "layout" => state.log.changed(false),
                    "unnamed" => state.log.changed(true),
                    "switch" => state.log.record(&app),
                    "lock" => state.log.record(&Front::Locked),
                    "protected" => {
                        state
                            .log
                            .protect_apps(Arc::new(["com.example.bank".into()]));
                        state.log.app_state(app, false, false);
                    }
                    _ => {}
                }
                if matches!(case, "switch" | "lock" | "gap") {
                    state.log.record(&Front::App(CALCULATOR.into()));
                    state.log.reconciled();
                }
                if case == "restless" {
                    let now = Instant::now();
                    state.screen.send_replace(Scene {
                        is_still: true,
                        changed: Some(now),
                        settled: Some(now),
                    });
                } else if case.starts_with("aged") {
                    // A picture from during the answer about the app gets
                    // older than 150 ms before it is known to be the last.
                    state.pace.as_mut().unwrap().front = 250 * MS;
                    let phone = device.clone();
                    let then = move || {
                        let mut state = phone.state();
                        (state.reel, state.pulsing) = (None, false);
                        state.frozen_frame = Some(Instant::now());
                        drop(state);
                        if case == "aged" {
                            tokio::spawn(async move {
                                sleep(200 * MS).await;
                                phone.state().frozen_frame = None;
                            });
                        }
                    };
                    state.at_question = Some((state.questions + 1, Box::new(then)));
                } else if !case.starts_with("late") {
                    state.keypad = Some(if case == "visible" { 222 } else { 1 });
                }
                if case.starts_with("silent ") {
                    state.listener_front = Some(state.front.clone());
                }
                match case {
                    "silent switch" => state.front = Front::App("com.example.bank".into()),
                    "silent lock" => state.front = Front::Locked,
                    "silent turn" => {
                        state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown);
                    }
                    "other key" => {
                        let tree = state.tree.as_mut().unwrap();
                        let key = tree.elements.iter_mut().find(|e| {
                            e.name.as_deref() == Some("All Clear")
                                || e.name.as_deref() == Some(CLEAR)
                        });
                        key.unwrap().name = Some("Send payment".into());
                    }
                    _ => {}
                }
            } else {
                match case {
                    "refined twice" => {
                        let now = Instant::now();
                        state.screen.send_replace(Scene {
                            is_still: true,
                            changed: Some(now),
                            settled: Some(now),
                        });
                    }
                    "changed after" | "late, then visible" => state.keypad = Some(222),
                    "switched after" => {
                        state.listener_front = Some(state.front.clone());
                        state.front = Front::App("com.example.bank".into());
                    }
                    "turned after" => {
                        state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown);
                    }
                    "revoked" | "late, then revoked" => return Err("revoked".into()),
                    _ => {}
                }
            }
            Ok(())
        });
        if case.starts_with("late") {
            comes_late(&phone, case == "late for good");
        }
        let done = clear_once(&control, how).await;
        let trace = calls.since(began);
        eprintln!("{case}: {done:?} {:?}", *calls.skips());
        let reads = trace.iter().filter(|c| c.call == "read elements").count();
        let asked = asked.load(std::sync::atomic::Ordering::Relaxed);
        let downs = phone
            .actions()
            .iter()
            .filter(|a| a.starts_with("down"))
            .count();
        assert_eq!(downs, usize::from(sent), "{case} {trace:?}");
        assert!(reads <= 1 && asked <= 2, "{case} {trace:?}");
        let again = Some(!matches!(
            case,
            "visible" | "touch" | "layout" | "unnamed" | "switch" | "protected" | "lock"
        ));
        assert_eq!(calls.skips().read_again, again, "{case} {trace:?}");
        if case.starts_with("aged") {
            use crate::control::{PermitWhy, RepeatWhy};
            let skips = *calls.skips();
            assert_eq!(skips.permit_why, Some(PermitWhy::Foreground));
            assert_eq!(skips.repeat_why, Some(RepeatWhy::Unproven));
        }
        if case.starts_with("late") {
            use crate::control::{PadFile, PadGone, PermitWhy, RepeatWhy};
            let skips = *calls.skips();
            assert_eq!(skips.permit_why, Some(PermitWhy::DeadlineDynamic));
            assert_eq!(skips.repeat_why, Some(RepeatWhy::Unproven));
            // Even if it ends well, a later launch does not go by the old points.
            let gone = (PadGone::ClearTimeout, PadFile::SizeOnly);
            assert_eq!(skips.pad_gone.zip(skips.pad_file), Some(gone), "{case}");
        }
        if sent {
            assert_eq!(done.outcome, Outcome::Sent, "{case} {done:?}");
            assert_eq!((reads, asked), (1, 2), "{case} {trace:?}");
            // Permission, then the app once more, and only then the finger.
            let at = |name| trace.iter().rfind(|c| c.call == name).unwrap();
            let front = at("app in front");
            assert!(front.at_ms >= at("read elements").at_ms + at("read elements").ms);
            assert!(at("touch").at_ms >= front.at_ms + front.ms);
        } else {
            assert_eq!(done.outcome, Outcome::NotSent, "{case} {done:?}");
        }
        if !case.starts_with("late") && !matches!(case, "silent switch" | "silent lock") {
            assert_eq!(fs::read(path).ok(), Some(saved), "{case}");
        }
    }
}

/// The last picture comes right before permission, and no newer one in time
/// after it. Not a pixel differs.
fn comes_late(phone: &Fake, for_good: bool) {
    let mut state = phone.state();
    (state.reel, state.pulsing, state.ready) = (None, false, false);
    state.pace.as_mut().unwrap().ready = 10 * MS;
    drop(state);
    let phone = phone.clone();
    tokio::spawn(async move {
        sleep(15 * MS).await;
        phone.state().frozen_frame = Some(Instant::now());
        if !for_good {
            sleep(200 * MS).await;
            phone.state().frozen_frame = None;
        }
    });
}

/// That a picture was late counts for one second try of one request. It is no
/// reason for anything that stops later, nor once the finger was down.
#[tokio::test(start_paused = true)]
async fn a_late_picture_is_no_reason_for_a_later_stop() {
    use crate::control::{PermitWhy, RepeatWhy};
    use std::sync::atomic::{AtomicBool, Ordering};
    for case in ["touch", "layout", "visible", "down"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        phone.state().list_faults.clear();
        let device = phone.clone();
        let is_next = Arc::new(AtomicBool::new(false));
        let next = is_next.clone();
        let control = control.asking_first(move || {
            if next.swap(false, Ordering::Relaxed) {
                match case {
                    "visible" => device.state().keypad = Some(222),
                    event => tells(&device, event),
                }
            }
            Ok(())
        });
        let counts = |calls: &Calls| {
            let trace = calls.since(Instant::now() - Duration::from_secs(30));
            let reads = trace.iter().filter(|c| c.call == "read elements").count();
            let downs = phone.actions();
            (
                reads,
                downs.iter().filter(|a| a.starts_with("down")).count(),
            )
        };
        assert_eq!(control.taps_with_result(open_sum()).await.done.len(), 11);
        let how = read_result(&phone, &control, &calls, true).await;
        calls.clear();
        phone.state().actions.clear();
        if case == "down" {
            let device = phone.clone();
            phone.during_input(move || device.state().log.misses_a_beat());
            comes_late(&phone, false);
            clear_once(&control, how).await;
            assert_eq!(counts(&calls), (1, 1), "{case}");
            continue;
        }
        let before = {
            let state = phone.state();
            let pace = state.pace.as_ref().unwrap().ready;
            (state.pulsing, state.ready, pace, state.frozen_frame)
        };
        comes_late(&phone, true);
        let done = clear_once(&control, how).await;
        assert_eq!(done.outcome, Outcome::NotSent, "{case}");
        let skips = *calls.skips();
        assert_eq!(skips.permit_why, Some(PermitWhy::DeadlineDynamic));
        assert_eq!(skips.repeat_why, Some(RepeatWhy::Unproven));
        assert_eq!(skips.read_again, Some(true));

        {
            let mut state = phone.state();
            let pace;
            (state.pulsing, state.ready, pace, state.frozen_frame) = before;
            state.pace.as_mut().unwrap().ready = pace;
        }
        phone.show(Front::Home);
        sleep(Duration::from_secs(5)).await;
        calls.clear();
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11, "{report:?} {:?}", *calls.skips());
        let how = read_result(&phone, &control, &calls, true).await;
        calls.clear();
        phone.state().actions.clear();
        is_next.store(true, Ordering::Relaxed);
        let done = clear_once(&control, how).await;
        let skips = *calls.skips();
        assert_eq!(done.outcome, Outcome::NotSent, "{case} {skips:?}");
        assert!(!is_next.load(Ordering::Relaxed), "{case}");
        assert_ne!(skips.read_again, Some(true), "{case} {skips:?}");
        assert_ne!(skips.repeat_why, Some(RepeatWhy::Unproven), "{case}");
        assert_eq!(counts(&calls), (0, 0), "{case} {skips:?}");
    }
}

/// The second try begins with a question about the app. Whatever the iPhone
/// tells from then on ends the request, also if Calculator is back in front
/// by the time the answer comes.
#[test]
fn a_second_clear_counts_everything_since_the_first_one() {
    const ASKING: u32 = 250;
    for late in [false, true] {
        counts_everything(late, ASKING);
    }
}

fn counts_everything(late: bool, asking: u32) {
    let run = |event, at| paused(second_clear(late, event, at));
    let down = run(None, 0).expect("nothing came in between");
    assert!(down > asking * MS, "{down:?}");
    let down = down.as_millis() as u32;
    // While that answer is on its way, and from then on up to the finger.
    let times = (0..asking).step_by(60).chain((asking..down).step_by(90));
    let times = times.chain([down - 10]);
    for event in ["touch", "app", "home", "lock", "protected", "layout"] {
        let times = times.clone();
        let tapped: Vec<_> = times.filter(|at| run(Some(event), *at).is_some()).collect();
        assert!(
            tapped.is_empty(),
            "{event}, late {late}, after {tapped:?} ms"
        );
    }
}

/// On a clock of its own, which costs no time.
fn paused<T>(what: impl Future<Output = T>) -> T {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build();
    runtime.unwrap().block_on(what)
}

/// Something happens, and the same Calculator is soon settled again.
fn tells(phone: &Fake, event: &str) {
    let state = phone.state();
    let log = &state.log;
    let app = Front::App("com.example.bank".into());
    match event {
        "touch" => log.is_touched(),
        "app" => log.record(&app),
        "home" => log.record(&Front::Home),
        "lock" => log.record(&Front::Locked),
        "layout" => log.changed(false),
        _ => {
            log.protect_apps(Arc::new(["com.example.bank".into()]));
            log.app_state(app, false, false);
        }
    }
    log.record(&Front::App(CALCULATOR.into()));
    log.reconciled();
}

/// News can come between any two looks at it, without anything that waits in
/// between. No look may take it for something from before.
#[test]
fn a_clear_counts_news_between_any_two_looks() {
    counts_news(false);
}

#[test]
fn a_late_clear_counts_news_between_any_two_looks() {
    counts_news(true);
}

fn counts_news(late: bool) {
    // One kind of news all the way to the finger, and the others while the
    // first try begins.
    for (event, looks) in [
        ("touch", usize::MAX),
        ("app", 12),
        ("home", 12),
        ("lock", 12),
        ("protected", 12),
        ("layout", 12),
    ] {
        let mut seen = 0;
        let mut tapped = vec![];
        for look in 1..=looks {
            let Some(is_down) = paused(news_at_look(late, event, look)) else {
                break;
            };
            seen = look;
            if is_down {
                tapped.push(look);
            }
        }
        assert!(tapped.is_empty(), "{event}, late {late}: looks {tapped:?}");
        assert!(seen >= looks.min(40), "{event}, late {late}: {seen}");
    }
}

/// Whether the finger went down after the news. `None` if it was down before.
async fn news_at_look(late: bool, event: &'static str, look: usize) -> Option<bool> {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    phone.state().no_surface = true;
    phone.state().list_faults.clear();
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    let mut how = read_result(&phone, &control, &calls, true).await;
    how.keep_out.clear();
    phone.state().actions.clear();
    let device = phone.clone();
    let control = control.asking_first(move || {
        if !late {
            // Single pixels, which say nothing against another look.
            device.state().keypad = Some(1);
        }
        Ok(())
    });
    let is_down = |phone: &Fake| phone.actions().iter().any(|a| a.starts_with("down"));
    let came_first = Arc::new(Mutex::new(false));
    let (device, first) = (phone.clone(), came_first.clone());
    phone.at_look(look, move || {
        *first.lock().unwrap() = !is_down(&device);
        tells(&device, event);
    });
    if late {
        comes_late(&phone, false);
    }
    clear_once(&control, how).await;
    let came_first = *came_first.lock().unwrap();
    came_first.then(|| is_down(&phone))
}

/// When the finger went down, counted from the question that the second try
/// begins with.
async fn second_clear(late: bool, event: Option<&'static str>, at: u32) -> Option<Duration> {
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
    let began = Instant::now();
    let asked = Arc::new(Mutex::new(None));
    let (device, asks) = (phone.clone(), asked.clone());
    let control = control.asking_first(move || {
        let mut state = device.state();
        if asks.lock().unwrap().is_some() {
            return Ok(());
        }
        state.pace.as_mut().unwrap().front = 250 * MS;
        let (phone, asks) = (device.clone(), asks.clone());
        state.at_question = Some((
            state.questions + 1,
            Box::new(move || {
                *asks.lock().unwrap() = Some(Instant::now());
                tokio::spawn(async move {
                    sleep(at * MS).await;
                    if let Some(event) = event {
                        tells(&phone, event);
                    }
                });
            }),
        ));
        if !late {
            // Single pixels, which say nothing against another look.
            state.keypad = Some(1);
        }
        Ok(())
    });
    if late {
        comes_late(&phone, false);
    }
    let done = clear_once(&control, how).await;
    let trace = calls.since(began);
    let asked = asked.lock().unwrap().expect("a second try");
    let downs = phone.actions();
    let downs = downs.iter().filter(|a| a.starts_with("down")).count();
    let sent = done.outcome == Outcome::Sent;
    assert_eq!(downs, usize::from(sent), "{event:?} {at} {done:?}");
    let touch = trace.iter().find(|call| call.call == "touch")?;
    Some(began + Duration::from_millis(touch.at_ms) - asked)
}

async fn dynamic_result(
    dir: &Path,
    native: bool,
    single: bool,
) -> (Fake, Control, Calls, Read, Instant) {
    let (phone, control, calls) = setup(dir);
    dual_trait_pad(&phone);
    {
        let mut state = phone.state();
        state.no_surface = native;
        state.list_faults.clear();
        if !single {
            let tree = state.tree.as_mut().unwrap();
            tree.has_ids = true;
            tree.elements.last_mut().unwrap().handle = None;
        }
    }
    assert_eq!(control.taps_with_result(open_sum()).await.done.len(), 11);
    let how = read_result(&phone, &control, &calls, single).await;
    calls.clear();
    let began = Instant::now();
    {
        let mut state = phone.state();
        state.actions.clear();
        state.reel = None;
        state.pulsing = false;
        state.pending_marker = None;
        state.frozen_frame = Some(began);
    }
    (phone, control, calls, how, began)
}

#[tokio::test(start_paused = true)]
async fn a_late_dynamic_clear_reselects_once_with_new_permission_and_direct_checks() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for (interval, case) in [
        (40, "same"),
        (79, "same"),
        (40, "denied"),
        (40, "switch"),
        (40, "lock"),
        (40, "changed"),
        (40, "stalled"),
    ] {
        let store = temporary();
        let (phone, control, calls, how, began) = dynamic_result(store.dir(), false, true).await;
        let permits = std::sync::Arc::new(AtomicUsize::new(0));
        let count = permits.clone();
        let device = phone.clone();
        let control = control.asking_first(move || {
            if count.fetch_add(1, Ordering::Relaxed) == 1 {
                assert!(began.elapsed() >= 60 * MS);
                let mut state = device.state();
                match case {
                    "denied" => return Err("revoked".into()),
                    "switch" | "lock" => {
                        state.listener_front = Some(state.front.clone());
                        state.front = if case == "lock" {
                            Front::Locked
                        } else {
                            Front::App("com.example.bank".into())
                        };
                    }
                    "changed" => state.keypad = Some(222),
                    _ => {}
                }
            }
            Ok(())
        });
        let stream = async {
            loop {
                sleep(interval * MS).await;
                phone.state().frozen_frame = Some(Instant::now());
                if case == "stalled" {
                    std::future::pending::<()>().await;
                }
            }
        };
        let done = tokio::select! {
            done = clear_once(&control, how) => done,
            () = stream => unreachable!(),
        };
        let trace = calls.since(began);
        let downs = phone
            .actions()
            .iter()
            .filter(|a| a.starts_with("down"))
            .count();
        assert_eq!(
            permits.load(Ordering::Relaxed),
            if interval == 40 { 2 } else { 1 },
            "{case} {trace:?}"
        );
        assert!(
            !trace.iter().any(|c| c.call == "read elements"),
            "{trace:?}"
        );
        // That was the second try already.
        assert_ne!(calls.skips().read_again, Some(true), "{case}");
        if case == "same" {
            assert_eq!((done.outcome, downs), (Outcome::Sent, 1), "{trace:?}");
            let at = |name| trace.iter().find(|c| c.call == name).unwrap().at_ms;
            assert_eq!(at("app in front"), at("ask orientation"));
            assert!((80..120).contains(&at("app in front")), "{trace:?}");
            assert!(at("touch") > at("app in front"));
            assert!(began.elapsed() < 1000 * MS);
        } else {
            assert_eq!(
                (done.outcome, downs),
                (Outcome::NotSent, 0),
                "{case} {trace:?}"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_second_clear_permission_requires_independent_bounds_through_dispatch() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for native in [true, false] {
        for single in [true, false] {
            for case in ["same", "resize", "switch", "lock", "turn", "lost"] {
                let store = temporary();
                let (phone, control, calls, how, began) =
                    dynamic_result(store.dir(), native, single).await;
                let permits = Arc::new(AtomicUsize::new(0));
                let count = permits.clone();
                let device = phone.clone();
                let control = control.asking_first(move || {
                    if count.fetch_add(1, Ordering::Relaxed) == 1 && case == "resize" {
                        device.state().tree.as_mut().unwrap().size = Some((428., 866.));
                    }
                    Ok(())
                });
                let video = async {
                    for i in 1..=10 {
                        sleep(40 * MS).await;
                        let mut state = phone.state();
                        state.frozen_frame = Some(Instant::now());
                        // The foreground list took its sample at 205 ms.
                        if i == 6 {
                            match case {
                                "turn" => {
                                    state.tree.as_mut().unwrap().orientation =
                                        Some(Orientation::UpsideDown)
                                }
                                "lost" => state.no_surface = true,
                                "switch" | "lock" => {
                                    state.listener_front = Some(state.front.clone());
                                    state.front = if case == "lock" {
                                        Front::Locked
                                    } else {
                                        Front::App("com.example.bank".into())
                                    };
                                }
                                _ => {}
                            }
                        }
                    }
                };
                let (done, ()) = tokio::join!(clear_once(&control, how), video);
                let trace = calls.since(began);
                let asked = permits.load(Ordering::Relaxed);
                let reads = trace.iter().filter(|c| c.call == "read elements").count();
                if native {
                    // Only a new reading can lead to another permission.
                    assert!(reads <= 1 && asked <= 1 + reads, "{case} {trace:?}");
                } else {
                    assert_eq!((asked, reads), (2, 0), "{case} {trace:?}");
                }
                let downs = phone
                    .actions()
                    .iter()
                    .filter(|a| a.starts_with("down"))
                    .count();
                if !native && case == "same" {
                    assert_eq!((done.outcome, downs), (Outcome::Sent, 1), "{trace:?}");
                } else {
                    assert_eq!(
                        (done.outcome, downs),
                        (Outcome::NotSent, 0),
                        "{case} {native} {single} {trace:?}"
                    );
                }
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_reverted_change_while_waiting_for_clear_still_vetoes_the_contact() {
    // Exercise the original native timeout, a live retry and an ordinary
    // native first selection that waits for both orientation and process.
    for (native, period) in [(true, 40), (false, 40), (true, 20)] {
        for single in [true, false] {
            for begin in [50, 70, 100, 140, 200, 250] {
                for case in ["pixel", "stream", "epoch"] {
                    let store = temporary();
                    let (phone, control, calls, how, began) =
                        dynamic_result(store.dir(), native, single).await;
                    let video = async {
                        for t in (10..=400).step_by(10) {
                            sleep(10 * MS).await;
                            let mut state = phone.state();
                            if t % period == 0 {
                                state.frozen_frame = Some(Instant::now());
                            }
                            if t == begin || t == begin + 40 {
                                match case {
                                    "pixel" => {
                                        state.keypad = Some(if t == begin { 222 } else { 0 })
                                    }
                                    "stream" => state.without_changes = t == begin,
                                    _ if t == begin => state.log.changed(false),
                                    _ => state.log.reconciled(),
                                }
                            }
                        }
                    };
                    let (done, ()) = tokio::join!(clear_once(&control, how), video);
                    let trace = calls.since(began);
                    let downs = phone
                        .actions()
                        .iter()
                        .filter(|a| a.starts_with("down"))
                        .count();
                    assert_eq!(
                        (done.outcome, downs),
                        (Outcome::NotSent, 0),
                        "{case} {begin} {native} {single} {period} {trace:?}"
                    );
                    if period == 20 && begin >= 100 {
                        assert!(
                            trace.iter().any(|c| c.call == "ask orientation"),
                            "{trace:?}"
                        );
                        assert!(trace.iter().any(|c| c.call == "app in front"), "{trace:?}");
                    }
                }
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device560_clear_uses_a_post_permit_decode_before_selection_expires() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    let how = read_result(&phone, &control, &calls, true).await;
    calls.clear();
    {
        let mut state = phone.state();
        state.ready = false;
        state.pace.as_mut().unwrap().ready = 20 * MS;
    }
    let began = Instant::now();
    let stream = async {
        sleep(54 * MS).await;
        phone.state().frozen_frame = Some(Instant::now());
        sleep(18 * MS).await;
        for _ in 0..18 {
            phone.state().frozen_frame = Some(Instant::now());
            sleep(16 * MS).await;
        }
        phone.state().frozen_frame = None;
    };
    let (done, ()) = tokio::join!(clear_once(&control, how), stream);
    eprintln!("AC finished at {:?} {:?}", began.elapsed(), *calls.skips());
    let trace = calls.since(began);
    assert_eq!(done.outcome, Outcome::Sent, "{done:?} {trace:?}");
    assert!(!trace.iter().any(|c| c.call == "read elements"));
    assert!(began.elapsed() < 1000 * MS);
}

#[tokio::test(start_paused = true)]
async fn device560_replacement_scan_brings_its_own_proof() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    let log = phone.state().log.clone();
    phone.after_reading(move || log.changed(false));
    let began = Instant::now();
    let report = control.taps_with_result(open_sum()).await;
    let trace = calls.since(began);
    assert_eq!(report.done.len(), 11, "{:?} {trace:?}", report.stopped);
    assert_eq!(
        trace.iter().filter(|c| c.call == "read elements").count(),
        2
    );
    // The second reading has its own proof, from before it began.
    assert!(store.dir().join("fixed-layout.json").is_file());
    assert_eq!(calls.skips().layout_skip, None);
}

#[tokio::test(start_paused = true)]
async fn device560_moving_listener_vetoes_the_row_even_without_a_disk_candidate() {
    for native in [false, true] {
        for case in ["available", "busy", "removed", "cold"] {
            let store = temporary();
            let (phone, control, calls) = setup(store.dir());
            phone.state().no_surface = native;
            let file = store.dir().join("fixed-layout.json");
            if case != "cold" {
                run(&control, &calls, true).await;
                assert!(file.is_file());
                phone.show(Front::Home);
                sleep(60 * MS).await;
                phone.state().actions.clear();
            }
            let _held = match case {
                "busy" => Some(crate::cli::saved::lock(store.dir(), "fixed-layout.json").unwrap()),
                "removed" => {
                    fs::remove_file(&file).unwrap();
                    None
                }
                _ => None,
            };
            phone.state().moving_keypad = true;
            let mut batch = open_sum();
            batch.keep_out.push("protected.app".into());
            calls.clear();
            let began = Instant::now();
            let report = control.tap_sequence(batch).await;
            let trace = calls.since(began);
            let downs = phone
                .actions()
                .iter()
                .filter(|a| a.starts_with("down"))
                .count();
            let ax = trace.iter().filter(|c| c.call == "read elements").count();
            eprintln!(
                "{native} {case} AX={ax} downs={downs} stopped={}",
                report.stopped.is_some()
            );
            assert!(phone.state().moving_keypad);
            assert_eq!(ax, 1);
            assert_eq!(downs, 0, "{native} {case}");
            assert!(report.stopped.is_some(), "{native} {case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device561_cached_home_during_launch() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    {
        let mut state = phone.state();
        state.list_faults.clear();
        let pace = state.pace.as_mut().unwrap();
        pace.launch = 77 * MS;
        pace.ready = MS;
        pace.front = 620 * MS;
        state.listener_front = Some(Front::Home);
        state.launch_samples.extend([
            Err(Fault::ForegroundChanged),
            Err(Fault::ForegroundChanged),
            Ok(Front::Home),
        ]);
    }
    let began = Instant::now();
    let replies = async {
        let at = |ms| tokio::time::sleep_until(began + ms * MS);
        let app = Front::App(CALCULATOR.into());
        let log = phone.state().log.clone();
        at(166).await;
        log.app_state(app.clone(), true, false);
        phone.state().listener_front = Some(app.clone());
        phone.tell();
        at(786).await;
        phone.state().pace.as_mut().unwrap().front = 249 * MS;
        at(787).await;
        log.app_state(app.clone(), false, false);
        phone.state().listener_front = Some(Front::Home);
        phone.tell();
        at(1035).await;
        phone.state().pace.as_mut().unwrap().front = 543 * MS;
        at(1036).await;
        log.app_state(app.clone(), false, false);
        at(1600).await;
        phone.state().pace.as_mut().unwrap().front = 250 * MS;
        phone.state().listener_front = Some(app.clone());
        log.app_state(app, true, false);
        phone.tell();
        phone.moves();
    };
    let (report, ()) = tokio::join!(control.taps_with_result(open_sum()), replies);
    let trace = calls.since(began);
    let lists: Vec<_> = trace
        .iter()
        .filter(|c| c.call == "app in front")
        .map(|c| (c.at_ms, c.at_ms + c.ms))
        .collect();
    assert_eq!(report.done.len(), 11);
    assert!(first_touch(&trace) > lists[2].1);
    assert_eq!(calls.skips().taps_stop, None);
    assert_eq!(
        phone
            .actions()
            .iter()
            .filter(|a| a.starts_with("down "))
            .count(),
        10
    );
    assert!(store.dir().join("fixed-layout.json").is_file());
    check_result_and_clears(&phone, &control, &calls, true).await;
    let file = store.dir().join("fixed-layout.json");
    phone.state().listener_front = None;
    assert_eq!(
        control.go(crate::control::Go::Home, vec![]).await.outcome,
        Outcome::Sent
    );
    assert!(file.is_file());
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    let began = Instant::now();
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11, "{:?}", report.stopped);
    let trace = calls.since(began);
    let first = trace.iter().find(|c| c.call == "touch").unwrap();
    assert!(first.at_ms < 1000, "{trace:?}");
    assert!(
        !trace
            .iter()
            .any(|c| c.call == "read elements" && c.at_ms < first.at_ms)
    );
    eprintln!("R2 first tap {} ms", first.at_ms);
    check_result_and_clears(&phone, &control, &calls, true).await;
    assert!(file.is_file());
}

#[tokio::test(start_paused = true)]
async fn device561_idle_home_refresh_preserves_saved_pad() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    run(&control, &calls, true).await;
    let file = store.dir().join("fixed-layout.json");
    let bytes = fs::read(&file).unwrap();
    phone.show(Front::Home);
    phone.tell();
    sleep(2500 * MS).await;
    assert_eq!(fs::read(file).unwrap(), bytes);
}

async fn home_timeout(dir: &Path) {
    let (phone, control, calls) = setup(dir);
    dual_trait_pad(&phone);
    {
        let mut state = phone.state();
        state.listener_front = Some(Front::Home);
        state.list_faults.clear();
        state
            .launch_samples
            .extend(std::iter::repeat_n(Ok(Front::Home), 32));
    }
    let start = Instant::now();
    let report = control.tap_sequence(open_sum()).await;
    assert!(report.stopped.is_some());
    assert_eq!(start.elapsed(), 5062 * MS);
    assert!(
        !calls
            .since(start)
            .iter()
            .any(|c| matches!(c.call.as_str(), "touch" | "read elements"))
    );
}

#[tokio::test(start_paused = true)]
async fn device561_home_timeout_preserves_untried_pad() {
    let store = temporary();
    let file = store.dir().join("fixed-layout.json");
    {
        let (_, control, calls) = setup(store.dir());
        run(&control, &calls, true).await;
    }
    let bytes = fs::read(&file).unwrap();
    home_timeout(store.dir()).await;
    assert_eq!(fs::read(file).unwrap(), bytes);
}

#[tokio::test(start_paused = true)]
async fn device561_timeout_requires_fresh_native_bounds() {
    for result in [false, true] {
        let store = temporary();
        {
            let (phone, control, calls) = setup(store.dir());
            dual_trait_pad(&phone);
            run(&control, &calls, true).await;
        }
        assert!(store.dir().join("fixed-layout.json").is_file());
        home_timeout(store.dir()).await;
        let file = store.dir().join("fixed-layout.json");
        let bounds: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(
            bounds,
            serde_json::json!({"width":428., "height":926., "orientation":"portrait"})
        );
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        // Same video geometry, app version and keypad pixels. Only AX
        // can reveal the new logical height on this connection.
        phone.state().tree.as_mut().unwrap().size = Some((428., 866.));
        let start = Instant::now();
        let report = if result {
            control.taps_with_result(open_sum()).await
        } else {
            control.tap_sequence(open_sum()).await
        };
        let trace = calls.since(start);
        let first = trace.iter().find(|c| c.call == "touch").map(|c| c.at_ms);
        let ax = trace
            .iter()
            .find(|c| c.call == "read elements")
            .map(|c| c.at_ms);
        eprintln!(
            "result={result} first={first:?} AX={ax:?} done={}",
            report.done.len()
        );
        assert!(report.stopped.is_some());
        assert!(ax.is_some());
        assert_eq!(first, None);
        assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
        assert!(!file.exists());
    }
}

#[tokio::test(start_paused = true)]
async fn device561_timeout_relearns_only_after_matching_native_bounds() {
    let store = temporary();
    for attempt in 0..3 {
        if attempt == 1 {
            home_timeout(store.dir()).await;
            home_timeout(store.dir()).await;
        }
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        run(&control, &calls, attempt < 2).await;
    }
}

#[tokio::test(start_paused = true)]
async fn device561_replaced_key_above_clear_blocks_contact() {
    for footer in [true, false] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        {
            let mut state = phone.state();
            let keys = &mut state.tree.as_mut().unwrap().elements;
            let ac = keys
                .iter()
                .position(|e| e.name.as_deref() == Some(CLEAR))
                .unwrap();
            let frame = keys[5].frame;
            keys[5].frame = keys[ac].frame;
            keys[ac].frame = frame;
        }
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        sleep(160 * MS).await;
        let mut frame = phone.tap_frame();
        let crate::control::TapFrame::Current { picture, .. } = &mut frame else {
            panic!()
        };
        let luma = &mut Arc::make_mut(picture).planes[0];
        luma.row_mut(18)[9] = 191;
        if footer {
            luma.row_mut(63)[16] = 200;
        }
        {
            let mut state = phone.state();
            state.actions.clear();
            state.tree.as_mut().unwrap().elements[1].name = Some("Send payment".into());
            state.burst = Some(Ok(frame));
        }
        let (how, trace) = read_result_calls(&phone, &control, &calls, false).await;
        let ax = trace.iter().filter(|c| c.call == "read elements").count();
        let ids = trace
            .iter()
            .filter(|c| c.call == "read element identifier")
            .count();
        let done = clear_once(&control, how).await;
        eprintln!(
            "footer={footer} result AX={ax} identifiers={ids} clear={:?}",
            done.outcome
        );
        assert_eq!((ax, ids), (1, 0));
        assert_eq!(
            calls.skips().display_why,
            Some(crate::control::DisplayWhy::KeypadChanged)
        );
        assert!(!store.dir().join("fixed-layout.json").exists());
        assert_eq!(done.outcome, Outcome::NotSent);
        assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
    }
}

#[tokio::test(start_paused = true)]
async fn device561_quiet_result_with_a_redrawn_home_indicator() {
    let store = temporary();
    for cold in [true, false] {
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        let began = Instant::now();
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        let trace = calls.since(began);
        let first = trace.iter().find(|c| c.call == "touch").unwrap();
        if !cold {
            assert!(first.at_ms < 1000);
            assert!(
                !trace
                    .iter()
                    .any(|c| c.call == "read elements" && c.at_ms < first.at_ms)
            );
        }
        phone.state().stationary = false;
        let mut frame = phone.tap_frame();
        let crate::control::TapFrame::Current { picture, .. } = &mut frame else {
            panic!()
        };
        Arc::make_mut(picture).planes[0].row_mut(63)[16] = 200;
        phone.state().burst = Some(Ok(frame));
        phone.state().dated_video = Some(Instant::now());
        let frames = async {
            for _ in 0..80 {
                sleep(22 * MS).await;
                phone.state().frozen_frame = Some(Instant::now());
            }
        };
        let (how, ()) = tokio::join!(read_result(&phone, &control, &calls, true), frames);
        assert_eq!(calls.skips().ac_skip, None);
        phone.state().stationary = true;
        phone.state().frozen_frame = None;
        calls.clear();
        let start = Instant::now();
        let done = clear_once(&control, how).await;
        assert_eq!(done.outcome, Outcome::Sent);
        assert!(!calls.since(start).iter().any(|c| c.call == "read elements"));
        assert!(store.dir().join("fixed-layout.json").is_file());
    }
}

#[tokio::test(start_paused = true)]
async fn device561_clear_during_a_packet_after_a_retained_result() {
    let store = temporary();
    for native in [false, true] {
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        phone.state().no_surface = native;
        phone.state().list_faults.clear();
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        let how = read_result(&phone, &control, &calls, true).await;
        let crate::control::TapFrame::Current { came, .. } = phone.tap_frame() else {
            panic!()
        };
        let packet = async {
            sleep(if native { 170 } else { 70 } * MS).await;
            // Reception has advanced, but the last decoded picture is still the
            // same retained frame, too old to count as a fresh comparison.
            phone.state().frozen_frame = Some(came);
            sleep(25 * MS).await;
            let mut state = phone.state();
            state.frozen_frame = Some(Instant::now());
            state.pulsing = true;
        };
        let device = phone.clone();
        phone.during_input(move || {
            let mut state = device.state();
            state.pulsing = false;
            state.frozen_frame = None;
            state.display_pixel = 255;
        });
        calls.clear();
        let start = Instant::now();
        let (done, ()) = tokio::join!(clear_once(&control, how.clone()), packet);
        let trace = calls.since(start);
        eprintln!("AC {:?} {:?} {trace:?}", start.elapsed(), *calls.skips());
        assert_eq!(done.outcome, Outcome::Sent);
        assert!(start.elapsed() < 1000 * MS);
        assert!(!trace.iter().any(|c| c.call == "read elements"));
        calls.clear();
        let start = Instant::now();
        let second = clear_once(&control, how).await;
        assert_eq!(second.outcome, Outcome::Sent);
        assert!(start.elapsed() < 1000 * MS);
        assert!(!calls.since(start).iter().any(|c| c.call == "read elements"));
        assert!(store.dir().join("fixed-layout.json").is_file());
    }
}

#[tokio::test(start_paused = true)]
async fn device561_a_pending_clear_cannot_spend_an_old_or_changed_picture() {
    for case in ["stalled", "pixel", "disconnect", "rotation", "touch"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        phone.state().no_surface = false;
        phone.state().list_faults.clear();
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        let how = read_result(&phone, &control, &calls, true).await;
        let crate::control::TapFrame::Current { came, .. } = phone.tap_frame() else {
            panic!()
        };
        phone.state().actions.clear();
        let packet = async {
            sleep(70 * MS).await;
            phone.state().frozen_frame = Some(came);
            sleep(25 * MS).await;
            let mut state = phone.state();
            match case {
                "stalled" => return,
                "pixel" => state.keypad = Some(222),
                "disconnect" => state.without_changes = true,
                "rotation" => {
                    state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
                }
                "touch" => state.log.changed(true),
                _ => unreachable!(),
            }
            state.frozen_frame = Some(Instant::now());
            state.pulsing = true;
        };
        let (done, ()) = tokio::join!(clear_once(&control, how), packet);
        assert_eq!(done.outcome, Outcome::NotSent, "{case}");
        assert!(
            !phone.actions().iter().any(|a| a.starts_with("down")),
            "{case}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn device561_quiet_detector_cannot_hide_motion_or_a_button_at_the_bottom() {
    for moving in [true, false] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        if !moving {
            phone.state().tree.as_mut().unwrap().elements[0].frame = Some([0., 842., 80., 84.]);
        }
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        phone.state().stationary = false;
        phone.state().dated_video = Some(Instant::now());
        let frames = async {
            for n in 1..=90 {
                sleep(20 * MS).await;
                if moving {
                    phone.state().display_pixel = n;
                } else {
                    let mut frame = phone.tap_frame();
                    let crate::control::TapFrame::Current { picture, .. } = &mut frame else {
                        panic!()
                    };
                    Arc::make_mut(picture).planes[0].row_mut(63)[1] = 1;
                    phone.state().burst = Some(Ok(frame));
                }
            }
        };
        let ((_, trace), ()) =
            tokio::join!(read_result_calls(&phone, &control, &calls, false), frames);
        assert_eq!(
            trace.iter().filter(|c| c.call == "read elements").count(),
            1
        );
        assert!(!trace.iter().any(|c| c.call == "read element identifier"));
    }
}

#[tokio::test(start_paused = true)]
async fn device562_fragment_at_the_end_of_the_launch_scan() {
    let store = temporary();
    let file = store.dir().join("fixed-layout.json");
    for cold in [true, false] {
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        let began = Instant::now();
        if cold {
            let device = phone.clone();
            phone.after_reading(move || {
                tokio::spawn(async move {
                    // Race the closing list and direction check (370 ms).
                    sleep(360 * MS).await;
                    let start = Instant::now();
                    {
                        let mut state = device.state();
                        state.decoding_until = Some(start + 70 * MS);
                        state.pending_marker = Some(start);
                        state.frozen_frame = Some(start);
                        state.pulsing = true;
                    }
                    sleep(450 * MS).await;
                    let mut state = device.state();
                    state.frozen_frame = None;
                    state.pulsing = false;
                    state.pending_marker = None;
                });
            });
        }
        let report = control.taps_with_result(open_sum()).await;
        let trace = calls.since(began);
        assert_eq!(report.done.len(), 11, "{:?} {trace:?}", report.stopped);
        assert_eq!(calls.skips().video_skip, None);
        assert_eq!(
            phone
                .actions()
                .iter()
                .filter(|a| a.starts_with("down "))
                .count(),
            10
        );
        let first = trace.iter().find(|c| c.call == "touch").unwrap();
        assert_eq!(
            trace
                .iter()
                .filter(|c| c.call == "read elements" && c.at_ms < first.at_ms)
                .count(),
            usize::from(cold)
        );
        if cold {
            assert_eq!(first.at_ms, 2402);
        } else {
            assert!(first.at_ms < 1000);
        }
        eprintln!("cold={cold} first contact {} ms", first.at_ms);
        assert!(file.is_file());
        check_result_and_clears(&phone, &control, &calls, true).await;
        assert!(file.is_file());
    }
}

#[tokio::test(start_paused = true)]
async fn device562_late_mark_at_launch_permission() {
    for case in [
        "same",
        "no report",
        "revoked",
        "stalled",
        "too late",
        "fragment deadline",
        "superseded",
        "unmarked",
        "pixel",
        "generation",
        "turn",
        "switch",
        "touch",
        "video",
        "lost",
    ] {
        late_permission_frame(case).await;
    }
}

async fn late_permission_frame(case: &'static str) {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    let device = phone.clone();
    let once = std::sync::atomic::AtomicBool::new(false);
    let control = control.asking_first(move || {
        if device.state().front == Front::App(CALCULATOR.into())
            && !once.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            // The first two replies take 370 ms. The previous picture
            // is still visible when the 150 ms wait expires at 520 ms.
            device.state().frozen_frame = Some(Instant::now());
            if case == "fragment deadline" {
                device.state().pace.as_mut().unwrap().front = 2740 * MS;
            }
            let device = device.clone();
            tokio::spawn(async move {
                if case == "fragment deadline" {
                    // A picture that is never complete.
                    sleep(2820 * MS).await;
                    let mut state = device.state();
                    state.pending_marker = Some(Instant::now());
                    state.decoding_until = Some(Instant::now() + 80 * MS);
                    return;
                }
                sleep(470 * MS).await;
                let came = Instant::now();
                if case != "no report" {
                    device.state().pending_marker = Some(came);
                }
                sleep(if case == "too late" {
                    151 * MS
                } else {
                    80 * MS
                })
                .await;
                let mut picture = device.tap_frame();
                let mut state = device.state();
                state.frozen_frame = Some(came);
                state.pulsing = true;
                match case {
                    "same" | "no report" | "too late" => (),
                    "revoked" => state.pending_marker = None,
                    "stalled" => state.decoding_until = Some(came + 200 * MS),
                    "superseded" => {
                        state.pending_marker = Some(Instant::now());
                        state.frozen_frame = state.pending_marker;
                    }
                    "unmarked" => state.pulsing = false,
                    "pixel" => state.keypad = Some(255),
                    "generation" => {
                        let crate::control::TapFrame::Current { generation, .. } = &mut picture
                        else {
                            panic!()
                        };
                        *generation += 1;
                        state.burst = Some(Ok(picture));
                    }
                    "turn" => {
                        state.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
                    }
                    "switch" => {
                        state.listener_front = Some(state.front.clone());
                        state.front = Front::App("other.calculator".into());
                    }
                    "touch" => state.log.changed(true),
                    "video" => state.without_changes = true,
                    "lost" => state.list_faults.push_back(Fault::Lost("test".into())),
                    _ => unreachable!(),
                }
            });
        }
        Ok(())
    });
    let began = Instant::now();
    let report = control.taps_with_result(open_sum()).await;
    let trace = calls.since(began);
    let first = trace.iter().find(|c| c.call == "touch");
    // Another output of the same screen, as long as one is complete.
    if matches!(
        case,
        "same" | "no report" | "revoked" | "superseded" | "stalled" | "too late"
    ) {
        assert_eq!(report.done.len(), 11, "{case} {:?}", report.stopped);
        // A second orientation and foreground check must follow completion.
        let late = match case {
            "stalled" => 120,
            "too late" => 80,
            _ => 0,
        };
        assert_eq!(first.unwrap().at_ms, 1972 + 550 + 370 + late, "{case}");
        assert_eq!(calls.skips().video_skip, None);
    } else {
        assert!(report.stopped.is_some(), "{case}");
        assert!(first.is_none(), "{case}");
        assert!(!store.dir().join("fixed-layout.json").exists(), "{case}");
        if case == "fragment deadline" {
            assert_eq!(began.elapsed(), 7832 * MS);
        }
        if case == "unmarked" {
            assert_eq!(began.elapsed(), 5892 * MS);
            assert_eq!(
                calls.skips().video_skip,
                Some(crate::control::VideoSkip::StaleAge)
            );
            assert_eq!(
                calls.skips().taps_stop,
                Some(crate::control::TapsStop::Permit)
            );
        }
    }
}

#[tokio::test]
async fn device562_launch_requires_exact_rtcp_packet_counts() {
    use crate::control::{VideoSkip, iphone::Reel};

    for header in [0, 12] {
        for packets in [14, 15, 16] {
            // Five packets per second, reported as 5, 10, then 14/15/16.
            // The octet total is always exact in the selected convention.
            let (picture, skip) = Reel::launch_report(header, packets).await;
            tokio::time::pause();
            let store = temporary();
            let (phone, control, calls) = setup(store.dir());
            dual_trait_pad(&phone);
            phone.state().burst = Some(Ok(picture));
            let device = phone.clone();
            let once = std::sync::Once::new();
            let control = control.asking_first(move || {
                if device.state().front == Front::App(CALCULATOR.into()) {
                    once.call_once(|| {
                        device.state().frozen_frame = Some(Instant::now());
                        let device = device.clone();
                        tokio::spawn(async move {
                            sleep(470 * MS).await;
                            let came = Instant::now();
                            if let Some(reason) = skip {
                                device.state().burst = Some(Err(reason));
                                return;
                            }
                            device.state().pending_marker = Some(came);
                            sleep(80 * MS).await;
                            let mut state = device.state();
                            state.frozen_frame = Some(came);
                            state.pulsing = true;
                        });
                    });
                }
                Ok(())
            });
            let began = Instant::now();
            let report = control.taps_with_result(open_sum()).await;
            let trace = calls.since(began);
            let first = trace.iter().find(|c| c.call == "touch").map(|c| c.at_ms);
            let downs = phone
                .actions()
                .iter()
                .filter(|a| a.starts_with("down "))
                .count();
            let saved = store.dir().join("fixed-layout.json").is_file();
            eprintln!(
                "header={header} packets={packets} {skip:?} {first:?} downs={downs} saved={saved}"
            );
            if packets == 15 {
                assert_eq!((skip, first, downs, saved), (None, Some(2892), 10, true));
                assert_eq!(report.done.len(), 11);
            } else {
                assert_eq!(
                    (skip, first, downs, saved),
                    (Some(VideoSkip::RtcpPackets), None, 0, false),
                    "header={header} packets={packets}"
                );
                assert!(report.stopped.is_some());
                assert_eq!(calls.skips().video_skip, skip);
            }
            tokio::time::resume();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device563_identical_marked_frames_through_the_display_read() {
    let store = temporary();
    for cold in [true, false] {
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        let began = Instant::now();
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        let trace = calls.since(began);
        let first = trace.iter().find(|c| c.call == "touch").unwrap().at_ms;
        let scans = trace
            .iter()
            .filter(|c| c.call == "read elements" && c.at_ms < first)
            .count();
        eprintln!("cold={cold} first={first} preTouchAX={scans}");
        assert_eq!(scans, usize::from(cold));
        if !cold {
            assert_eq!(first, 930);
        }
        // The decoder continues to publish complete, identical pictures
        // during the query. None is retained for a full quiet interval.
        let frames = async {
            sleep(170 * MS).await;
            for _ in 0..80 {
                {
                    let mut state = phone.state();
                    state.pulsing = true;
                    state.frozen_frame = Some(Instant::now());
                    state.pending_marker = state.frozen_frame;
                }
                sleep(20 * MS).await;
            }
        };
        let start = Instant::now();
        let (how, trace) = tokio::select! {
            result = read_result_calls(&phone, &control, &calls, true) => result,
            () = frames => panic!("display fell back: {:?}", *calls.skips()),
        };
        eprintln!("{trace:?} {:?}", *calls.skips());
        assert!(
            trace
                .iter()
                .find(|c| c.call == "read element identifier")
                .unwrap()
                .at_ms
                < 1000
        );
        assert_eq!(calls.skips().display_skip, None);
        assert!(start.elapsed() < 2000 * MS);
        calls.clear();
        let device = phone.clone();
        phone.during_input(move || {
            let mut state = device.state();
            state.burst = None;
            state.pulsing = false;
            state.frozen_frame = None;
            state.pending_marker = None;
            state.display_pixel = 255;
        });
        for _ in 0..2 {
            let began = Instant::now();
            let done = clear_once(&control, how.clone()).await;
            assert_eq!(done.outcome, Outcome::Sent, "{done:?}");
            let trace = calls.since(began);
            eprintln!("AC {:?} {trace:?}", began.elapsed());
            assert!(!trace.iter().any(|c| c.call == "read elements"));
            assert!(began.elapsed() < 1000 * MS);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device563_final_frame_between_selection_and_permission() {
    for case in ["complete", "fragment", "marked"] {
        early_clear(case, temporary().dir()).await;
    }
}

#[tokio::test(start_paused = true)]
async fn device563_review_timeout_requires_ax_on_reconnect() {
    for result in [false, true] {
        for (resize, replace) in [(true, false), (false, true), (true, true)] {
            let store = temporary();
            early_clear("timeout", store.dir()).await;
            // Keep the video and app version identical across connections.
            let (phone, control, calls) = setup(store.dir());
            dual_trait_pad(&phone);
            {
                let mut state = phone.state();
                assert!(state.no_surface);
                let tree = state.tree.as_mut().unwrap();
                if resize {
                    tree.size = Some((428., 866.));
                }
                if replace {
                    tree.elements[1].name = Some("Send payment".into());
                }
            }
            let start = Instant::now();
            let report = if result {
                control.taps_with_result(open_sum()).await
            } else {
                control.tap_sequence(open_sum()).await
            };
            let trace = calls.since(start);
            let scans = trace.iter().filter(|c| c.call == "read elements").count();
            let first = trace.iter().find(|c| c.call == "touch").map(|c| c.at_ms);
            let downs = phone
                .actions()
                .iter()
                .filter(|a| a.starts_with("down"))
                .count();
            assert_eq!(
                (scans, first, downs),
                (1, None, 0),
                "result={result} resize={resize} replace={replace} {trace:?}"
            );
            assert!(report.stopped.is_some());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device563_review_footer_change_during_display_requires_ax() {
    for kind in ["button", "banner", "text", "unbounded"] {
        for change in ["pixel", "marker", "wide"] {
            let store = temporary();
            let (phone, control, calls) = setup(store.dir());
            dual_trait_pad(&phone);
            let footer = |name: &str| RawElement {
                name: Some(name.into()),
                traits: Some(if kind == "button" { 1 } else { 1 << 33 }),
                frame: (kind != "unbounded").then_some([0., 880., 420., 46.]),
                ..RawElement::default()
            };
            let existing = matches!(kind, "text" | "unbounded");
            if existing {
                phone
                    .state()
                    .tree
                    .as_mut()
                    .unwrap()
                    .elements
                    .insert(0, footer("Notice"));
            }
            let report = control.taps_with_result(open_sum()).await;
            assert_eq!(report.done.len(), 11);
            phone.state().actions.clear();
            let packet = async {
                sleep(480 * MS).await;
                let mut frame = phone.tap_frame();
                let crate::control::TapFrame::Current { picture, .. } = &mut frame else {
                    panic!()
                };
                let luma = &mut Arc::make_mut(picture).planes[0];
                luma.row_mut(62)[2] = 191;
                if change == "wide" {
                    for y in 61..64 {
                        luma.row_mut(y)[1..31].fill(191);
                    }
                }
                let mut state = phone.state();
                state.burst = Some(Ok(frame));
                if change == "marker" {
                    state.frozen_frame = Some(Instant::now());
                    state.pending_marker = state.frozen_frame;
                    state.pulsing = true;
                    state.decoding_until = Some(Instant::now() + 70 * MS);
                }
                let elements = &mut state.tree.as_mut().unwrap().elements;
                if existing {
                    elements[0] = footer("Send payment");
                } else {
                    elements.insert(0, footer("Send payment"));
                }
            };
            let ((how, trace), ()) =
                tokio::join!(read_result_calls(&phone, &control, &calls, false), packet);
            let done = clear_once(&control, how).await;
            let scans = trace.iter().filter(|c| c.call == "read elements").count();
            let ids = trace
                .iter()
                .filter(|c| c.call == "read element identifier")
                .count();
            let downs = phone
                .actions()
                .iter()
                .filter(|a| a.starts_with("down"))
                .count();
            assert_eq!(
                (ids, scans, downs, done.outcome),
                (1, 1, 0, Outcome::NotSent),
                "kind={kind} change={change} {trace:?}"
            );
            assert_eq!(
                calls.skips().display_why,
                Some(crate::control::DisplayWhy::MarkUnstable)
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device563_stationary_promotion_cannot_cross_a_veto() {
    for case in [
        "digit",
        "key",
        "generation",
        "revoked",
        "replacement",
        "turn",
        "switch",
        "lock",
        "touch",
        "moving",
        "stop",
        "close",
        "takeover",
    ] {
        early_clear(case, temporary().dir()).await;
    }
}

async fn early_clear(case: &'static str, dir: &Path) {
    let (phone, control, calls) = setup(dir);
    let overlap = case.starts_with("decoding overlap");
    let toolbar = if case.ends_with("toolbar") {
        Some(toolbar_pad(&phone, false, overlap))
    } else {
        dual_trait_pad(&phone);
        None
    };
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    let how = read_result(&phone, &control, &calls, true).await;
    let path = dir.join("fixed-layout.json");
    let saved = fs::read(&path).unwrap();
    calls.clear();
    phone.state().actions.clear();
    let device = phone.clone();
    phone.during_input(move || {
        let mut state = device.state();
        state.reel = None;
        state.pulsing = false;
        state.frozen_frame = None;
        state.pending_marker = None;
        state.display_pixel = 255;
    });
    phone.state().ready = false;
    let decoding = case.starts_with("decoding");
    phone.state().pace.as_mut().unwrap().ready = if decoding { 36 * MS } else { 10 * MS };
    tokio::time::advance(std::time::Duration::from_micros(150)).await;
    let began = Instant::now();
    let packet = async {
        sleep(if decoding { 53 * MS } else { 25 * MS }).await;
        {
            let mut state = phone.state();
            state.frozen_frame = Some(Instant::now());
            state.pulsing = case != "timeout";
            if !matches!(case, "timeout" | "marked") {
                state.pending_marker = state.frozen_frame;
            }
        }
        if decoding {
            // At the 96 ms selection deadline the visible output is 43 ms
            // old. Two AUs 18.35 ms apart each take 30 ms to decode.
            let first = Instant::now();
            let second = first + Duration::from_micros(18_350);
            let last = first
                + if case == "decoding late" {
                    50 * MS
                } else {
                    Duration::from_micros(36_700)
                };
            tokio::time::sleep_until(second).await;
            {
                let mut state = phone.state();
                state.pending_marker = Some(second);
                state.decoding_until = Some(last);
            }
            tokio::time::sleep_until(last).await;
            {
                let mut state = phone.state();
                state.pending_marker = Some(last);
                if case != "decoding unmarked" {
                    state.reel = Some(Box::new(crate::control::iphone::Reel::quiet_key(last).0));
                } else {
                    state.pulsing = false;
                }
            }
            for came in [second, last] {
                sleep(30 * MS).await;
                let mut state = phone.state();
                state.frozen_frame = Some(came);
                if case == "decoding toolbar" || overlap && !case.contains("quiet") {
                    let changed = came == second || case == "decoding overlap persistent toolbar";
                    let (frame, name) = toolbar_output(toolbar.as_ref().unwrap(), changed);
                    state.burst = Some(Ok(frame));
                    state.tree.as_mut().unwrap().elements[0].name = Some(name.into());
                }
                if case == "decoding changed" {
                    state.keypad = Some(u16::from(came == second));
                }
                if case == "decoding stalled" {
                    return;
                }
            }
            if case.ends_with("quiet toolbar") {
                for changed in [true, false] {
                    sleep(30 * MS).await;
                    let (frame, name) = toolbar_output(toolbar.as_ref().unwrap(), changed);
                    let mut state = phone.state();
                    state.burst = Some(Ok(frame));
                    state.tree.as_mut().unwrap().elements[0].name = Some(name.into());
                }
            }
            return;
        }
        if case == "fragment" {
            sleep(20 * MS).await;
            let mut state = phone.state();
            state.pending_marker = Some(Instant::now());
            state.frozen_frame = state.pending_marker;
            state.decoding_until = Some(Instant::now() + 75 * MS);
            return;
        }
        if matches!(case, "complete" | "marked" | "timeout") {
            return;
        }
        sleep(65 * MS).await;
        match case {
            "digit" => phone.state().display_pixel = 1,
            "key" => phone.state().keypad = Some(1),
            "generation" => {
                let mut frame = phone.tap_frame();
                let crate::control::TapFrame::Current { generation, .. } = &mut frame else {
                    panic!()
                };
                *generation += 1;
                phone.state().burst = Some(Ok(frame));
            }
            "revoked" => phone.state().pending_marker = None,
            "replacement" => phone.state().pending_marker = Some(Instant::now()),
            "turn" => {
                phone.state().tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
            }
            "switch" => {
                let mut state = phone.state();
                state.listener_front = Some(state.front.clone());
                state.front = Front::App("other.calculator".into());
            }
            "lock" => phone.state().front = Front::Locked,
            "touch" => phone.state().log.changed(true),
            "moving" => phone.moves(),
            "stop" => assert!(control.stop().await),
            "close" => assert!(control.close().await),
            "takeover" => assert!(control.hand_over("test").await.lifted),
            _ => unreachable!(),
        }
    };
    let (done, ()) = tokio::join!(clear_once(&control, how.clone()), packet);
    let trace = calls.since(began);
    eprintln!(
        "{case} {:?} {:?} {trace:?} cache={}",
        began.elapsed(),
        *calls.skips(),
        path.is_file()
    );
    // An ambiguous control or failed direction check can request a
    // fresh observation, never another tap.
    if overlap {
        assert_eq!(
            trace.iter().filter(|c| c.call == "read elements").count(),
            1,
            "{case}"
        );
        assert_eq!(
            calls.skips().permit_why,
            Some(crate::control::PermitWhy::FrameChanged)
        );
    } else if case != "turn" {
        let reads: Vec<_> = trace.iter().filter(|c| c.call == "read elements").collect();
        if matches!(case, "revoked" | "replacement" | "decoding late") {
            // Only the proof that no later picture came went missing. So a
            // new reading and every check after it decide, all from scratch.
            use crate::control::{PermitWhy, RepeatWhy};
            let skips = *calls.skips();
            assert_eq!(skips.permit_why, Some(PermitWhy::IncompleteFrame));
            assert_eq!(skips.repeat_why, Some(RepeatWhy::Unproven), "{case}");
            assert_eq!((reads.len(), skips.read_again), (1, Some(true)), "{case}");
            assert_eq!(done.outcome, Outcome::Sent, "{case} {done:?}");
            let read = (reads[0].at_ms, reads[0].at_ms + reads[0].ms);
            let down = trace.iter().find(|c| c.call == "touch").unwrap().at_ms;
            let asked = |name, from, to| {
                let mut all = trace.iter().filter(|c| c.call == name);
                all.any(|c| c.at_ms >= from && c.at_ms + c.ms <= to)
            };
            assert!(asked("app in front", 0, read.0), "{case} {trace:?}");
            assert!(asked("app in front", read.1, down), "{case} {trace:?}");
            assert!(asked("ask orientation", read.1, down), "{case} {trace:?}");
            assert_eq!(fs::read(path).unwrap(), saved, "{case}");
            return;
        }
        assert!(reads.is_empty(), "{case}");
        // Only a picture that may still come or be finished is worth a wait.
        let is_open = matches!(case, "timeout" | "decoding unmarked" | "decoding stalled");
        let most = if is_open { 3300 } else { 1000 };
        assert!(began.elapsed() < most * MS, "{case} {:?}", began.elapsed());
    }
    if !matches!(case, "complete" | "marked" | "fragment" | "decoding") {
        assert_eq!(done.outcome, Outcome::NotSent, "{case}");
        assert!(
            !phone.actions().iter().any(|a| a.starts_with("down")),
            "{case}"
        );
        use crate::control::{PadFile, PadGone};
        let skips = *calls.skips();
        // Only the timeout costs the saved points.
        let gone = match case {
            "timeout" => (PadGone::ClearTimeout, PadFile::SizeOnly),
            "decoding unmarked" | "decoding stalled" => (PadGone::ReadAgain, PadFile::Kept),
            _ => (PadGone::Clear, PadFile::Kept),
        };
        assert_eq!(skips.pad_gone.zip(skips.pad_file), Some(gone), "{case}");
        // Something has to tell why, whatever it was.
        let is_told = skips.repeat_why.is_some()
            || skips.broken_by.is_some()
            || !matches!(
                skips.permit_why,
                None | Some(crate::control::PermitWhy::IncompleteFrame)
            );
        assert!(is_told, "{case} {skips:?}");
        if case != "timeout" {
            if matches!(case, "digit" | "key" | "generation") {
                assert_eq!(
                    calls.skips().permit_why,
                    Some(crate::control::PermitWhy::FrameChanged)
                );
            }
            assert_eq!(fs::read(path).unwrap(), saved, "{case}");
            return;
        }
        assert_eq!(
            calls.skips().permit_why,
            Some(crate::control::PermitWhy::DeadlineDynamic)
        );
        assert_eq!(
            calls.skips().taps_stop,
            Some(crate::control::TapsStop::Permit)
        );
        let bounds: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(
            bounds,
            serde_json::json!({"width":428., "height":926., "orientation":"portrait"})
        );
        return;
    } else {
        assert_eq!(done.outcome, Outcome::Sent, "{done:?}");
        let start = Instant::now();
        let again = clear_once(&control, how).await;
        assert_eq!(again.outcome, Outcome::Sent, "{again:?}");
        assert!(!calls.since(start).iter().any(|c| c.call == "read elements"));
        assert!(start.elapsed() < 1000 * MS);
    }
    assert_eq!(fs::read(path).unwrap(), saved);
}

#[tokio::test(start_paused = true)]
async fn device563_last_marker_overtakes_display_close() {
    for same in [true, false] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        let packet = async {
            sleep(480 * MS).await;
            let mut state = phone.state();
            state.pending_marker = Some(Instant::now());
            state.frozen_frame = state.pending_marker;
            state.pulsing = true;
            state.decoding_until = Some(Instant::now() + 110 * MS);
            if !same {
                state.keypad = Some(1);
            }
        };
        let ((_, trace), ()) =
            tokio::join!(read_result_calls(&phone, &control, &calls, same), packet);
        assert_eq!(
            trace.iter().filter(|c| c.call == "read elements").count(),
            usize::from(!same),
            "{trace:?}"
        );
        assert_eq!(
            calls.skips().display_why,
            (!same).then_some(crate::control::DisplayWhy::KeypadChanged)
        );
    }
}

#[tokio::test]
async fn device564_quiet_replaykit_launch_display_and_clear() {
    use crate::control::iphone::Reel;
    let lag = Reel::stopped_animation().await;
    tokio::time::pause();
    let store = temporary();
    for cold in [true, false] {
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        let device = phone.clone();
        let once = std::sync::Once::new();
        let control = control.asking_first(move || {
            if cold && device.state().front == Front::App(CALCULATOR.into()) {
                once.call_once(|| {
                    // Foreground and orientation take 370 ms after permission.
                    let marker = Instant::now() - 76 * MS;
                    let (reel, _) = Reel::quiet_key(marker);
                    let mut state = device.state();
                    state.frozen_frame = Some(marker - lag);
                    state.reel = Some(Box::new(reel));
                    drop(state);
                    let tapped = device.clone();
                    device.during_input(move || {
                        let mut state = tapped.state();
                        state.frozen_frame = None;
                        state.reel = None;
                    });
                });
            }
            Ok(())
        });
        let mut scenes = phone.state().screen.subscribe();
        // Each settled picture has a matching report 46 ms later. Only
        // unchanged sender totals follow until another actual redraw.
        let reports = async {
            loop {
                scenes.changed().await.unwrap();
                let scene = *scenes.borrow_and_update();
                if !scene.is_still {
                    continue;
                }
                let came = scene.changed.unwrap() + phone.state().pace.unwrap().settle;
                tokio::time::sleep_until(came + 46 * MS).await;
                if scenes.has_changed().unwrap() {
                    continue;
                }
                let (reel, bytes) = Reel::quiet_key(came);
                phone.state().reel = Some(Box::new(reel));
                for second in 10.. {
                    tokio::select! {
                        _ = scenes.changed() => {
                            scenes.mark_changed();
                            break;
                        },
                        _ = sleep(1000 * MS) => {
                            let mut state = phone.state();
                            if state.frozen_frame.is_some() { break; }
                            state.reel.as_mut().unwrap().sender_report(second, 1664, bytes);
                        }
                    }
                }
            }
        };
        let run = async {
            let began = Instant::now();
            let report = control.taps_with_result(open_sum()).await;
            let trace = calls.since(began);
            assert_eq!(calls.skips().permit_why, None);
            assert_eq!(calls.skips().video_skip, None);
            assert_eq!(report.done.len(), 11, "{:?} {trace:?}", report.stopped);
            assert_eq!(lag, Duration::ZERO);
            let first = trace.iter().find(|c| c.call == "touch").unwrap().at_ms;
            assert_eq!(
                trace
                    .iter()
                    .filter(|c| c.call == "read elements" && c.at_ms < first)
                    .count(),
                usize::from(cold)
            );
            assert_eq!(
                phone
                    .actions()
                    .iter()
                    .filter(|a| a.starts_with("down "))
                    .count(),
                10
            );
            assert!(cold || first < 1000);
            assert!(store.dir().join("fixed-layout.json").is_file());
            eprintln!("cold={cold} lag={lag:?} first={first}ms");
            // Read during silence and let another SR cross the two ACs.
            sleep(612 * MS).await;
            let how = read_result(&phone, &control, &calls, true).await;
            assert_eq!(calls.skips().display_skip, None);
            for expected in [
                crate::control::Change::Changed,
                crate::control::Change::Same,
            ] {
                calls.clear();
                let start = Instant::now();
                let touched = phone.clone();
                phone.during_input(move || touched.state().display_pixel = 255);
                let done = clear_once(&control, how.clone()).await;
                let trace = calls.since(start);
                assert_eq!(done.outcome, Outcome::Sent, "{done:?} {trace:?}");
                assert_eq!(done.change, expected);
                assert!(!trace.iter().any(|c| c.call.starts_with("read element")));
                assert!(start.elapsed() < 1000 * MS);
                eprintln!("AC {expected:?} {:?} AX=0", start.elapsed());
            }
            assert!(store.dir().join("fixed-layout.json").is_file());
        };
        tokio::select! {
            () = run => (),
            () = reports => unreachable!(),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device564_silent_launch_needs_a_matching_advancing_report() {
    use crate::control::{PermitWhy, VideoSkip, iphone::Reel};
    for case in ["absent", "repeated", "backwards", "pixels", "touch"] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        let device = phone.clone();
        let control = control.asking_first(move || {
            if device.state().front == Front::App(CALCULATOR.into()) {
                let came = Instant::now() - 92 * MS;
                let (mut reel, bytes) = Reel::quiet_key(came);
                let mut state = device.state();
                match case {
                    "absent" => reel = Reel::still_key(came),
                    "repeated" => reel.sender_report(9, 1664, bytes),
                    "backwards" => reel.sender_report(8, 1664, bytes),
                    "pixels" => state.display_pixel = 255,
                    "touch" => state.log.changed(true),
                    _ => unreachable!(),
                }
                state.reel = Some(Box::new(reel));
                state.frozen_frame = Some(came);
            }
            Ok(())
        });
        let began = Instant::now();
        let report = control.taps_with_result(open_sum()).await;
        assert!(report.stopped.is_some(), "{case}");
        assert!(
            !phone.actions().iter().any(|a| a.starts_with("down ")),
            "{case}"
        );
        assert!(!store.dir().join("fixed-layout.json").exists());
        if matches!(case, "absent" | "repeated" | "backwards") {
            assert_eq!(began.elapsed(), 5342 * MS);
            assert_eq!(calls.skips().video_skip, Some(VideoSkip::StaleAge));
            assert_eq!(calls.skips().permit_why, Some(PermitWhy::Launch));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device564_disputed_reports_cannot_authorize_launch() {
    use crate::control::{PermitWhy, VideoSkip, iphone::Reel};
    for header in [0, 12] {
        for case in ["duplicate", "backwards", "truncated"] {
            let store = temporary();
            let (phone, control, calls) = setup(store.dir());
            dual_trait_pad(&phone);
            let device = phone.clone();
            let once = std::sync::Once::new();
            let control = control.asking_first(move || {
                if device.state().front == Front::App(CALCULATOR.into()) {
                    once.call_once(|| {
                        let came = Instant::now() - 92 * MS;
                        let reel = Reel::disputed_key(came, header, case);
                        let mut state = device.state();
                        state.reel = Some(Box::new(reel));
                        state.frozen_frame = Some(came);
                        drop(state);
                        let tapped = device.clone();
                        device.during_input(move || {
                            let mut state = tapped.state();
                            state.frozen_frame = None;
                            state.reel = None;
                        });
                    });
                }
                Ok(())
            });
            let began = Instant::now();
            let report = control.taps_with_result(open_sum()).await;
            let trace = calls.since(began);
            let first = trace.iter().find(|c| c.call == "touch").map(|c| c.at_ms);
            let downs = phone
                .actions()
                .iter()
                .filter(|a| a.starts_with("down "))
                .count();
            let saved = store.dir().join("fixed-layout.json").is_file();
            eprintln!("{header} {case} {first:?} downs={downs} saved={saved}");
            assert!(report.stopped.is_some(), "{header} {case}");
            assert_eq!((first, downs, saved), (None, 0, false), "{header} {case}");
            assert_eq!(began.elapsed(), 5342 * MS);
            assert_eq!(calls.skips().video_skip, Some(VideoSkip::StaleAge));
            assert_eq!(calls.skips().permit_why, Some(PermitWhy::Launch));
        }
    }
}

fn toolbar_frame(picture: Arc<rusty_h265::Picture>) -> crate::control::TapFrame {
    crate::control::TapFrame::Current {
        came: Instant::now(),
        generation: 1,
        picture,
    }
}

// Change only the History button above the usual app mark, then restore
// it before dispatch. Exercise both the decode and stillness waits.
fn toolbar_output(
    original: &Arc<rusty_h265::Picture>,
    changed: bool,
) -> (crate::control::TapFrame, &'static str) {
    if !changed {
        return (toolbar_frame(original.clone()), "History");
    }
    let mut picture = (**original).clone();
    for row in 155..220 {
        picture.planes[0].row_mut(row)[34..145].fill(191);
    }
    (toolbar_frame(Arc::new(picture)), "Send payment")
}

fn toolbar_pad(phone: &Fake, narrow: bool, overlap: bool) -> Arc<rusty_h265::Picture> {
    dual_trait_pad(phone);
    let picture = Arc::new(rusty_h265::Picture::new(1296, 2816, 1, 8, 8));
    let mut state = phone.state();
    state.burst = Some(Ok(toolbar_frame(picture.clone())));
    let keys = &mut state.tree.as_mut().unwrap().elements;
    let y = |n: f64| n * 926. / 2816.;
    for key in keys.iter_mut().take(17) {
        key.frame.as_mut().unwrap()[1] += 260.;
    }
    keys[17].frame = Some([117., y(1161.), 93., y(275.)]);
    let (left, width) = if narrow { (107., 214.) } else { (0., 428.) };
    keys[18].frame = Some([left, y(600.), width, y(540.)]);
    if overlap {
        keys.insert(
            0,
            RawElement {
                name: Some("Copy".into()),
                traits: Some(1),
                frame: Some([0., y(850.), 80., 80.]),
                ..Default::default()
            },
        );
    }
    keys.insert(
        0,
        RawElement {
            name: Some("History".into()),
            traits: Some(1),
            frame: Some([10., y(155.), 40., 40.]),
            ..Default::default()
        },
    );
    picture
}

#[tokio::test(start_paused = true)]
async fn device566_toolbar_above_the_result_is_still_a_control() {
    use crate::control::TapFrame;
    for change in [
        "result",
        "history",
        "clear",
        "digit",
        "banner",
        "overlap",
        "after",
        "footer after",
    ] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        let picture = toolbar_pad(&phone, false, change == "overlap");
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11, "{:?}", report.stopped);
        let mut next = (*picture).clone();
        // Keep the measured count outside AC, confined to display rows.
        for i in 0..444_266 {
            next.planes[0].row_mut(680 + i / 1296)[i % 1296] = 240;
        }
        let single = change == "result" || change.ends_with("after");
        {
            let mut state = phone.state();
            state.actions.clear();
            let keys = &mut state.tree.as_mut().unwrap().elements;
            if !single {
                let index = match change {
                    "history" => {
                        next.planes[0].row_mut(155)[45] = 127;
                        0
                    }
                    "clear" => {
                        for i in 0..15_050 {
                            next.planes[0].row_mut(1161 + i / 282)[354 + i % 282] = 127;
                        }
                        18
                    }
                    "digit" => {
                        next.planes[0].row_mut(1500)[100] = 127;
                        1
                    }
                    "overlap" => 1,
                    _ => {
                        keys.insert(
                            0,
                            RawElement {
                                traits: Some(1),
                                frame: Some([0., 850., 420., 30.]),
                                ..Default::default()
                            },
                        );
                        next.planes[0].row_mut(2600)[400] = 127;
                        0
                    }
                };
                keys[index].name = Some("Send payment".into());
            }
            state.burst = Some(Ok(toolbar_frame(Arc::new(next))));
        }
        let (how, trace) = read_result_calls(&phone, &control, &calls, single).await;
        if change.ends_with("after") {
            let mut frame = phone.tap_frame();
            let TapFrame::Current { picture, .. } = &mut frame else {
                panic!()
            };
            let row = if change == "after" { 155 } else { 2700 };
            Arc::make_mut(picture).planes[0].row_mut(row)[45] = 127;
            phone.state().burst = Some(Ok(frame));
            let mut replacement = phone.state().tree.as_ref().unwrap().elements[0].clone();
            replacement.name = Some("Send payment".into());
            if change == "after" {
                phone.state().tree.as_mut().unwrap().elements[0] = replacement;
            } else {
                replacement.frame = Some([0., 880., 420., 44.]);
                phone
                    .state()
                    .tree
                    .as_mut()
                    .unwrap()
                    .elements
                    .insert(0, replacement);
            }
            calls.clear();
            let start = Instant::now();
            assert_eq!(clear_once(&control, how).await.outcome, Outcome::NotSent);
            assert_eq!(
                calls
                    .since(start)
                    .iter()
                    .filter(|c| c.call == "read elements")
                    .count(),
                1
            );
            assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
        } else if !single {
            assert_eq!(
                calls.skips().display_why,
                Some(crate::control::DisplayWhy::KeypadChanged)
            );
            assert_eq!(
                trace.iter().filter(|c| c.call == "read elements").count(),
                1
            );
            assert!(!trace.iter().any(|c| c.call == "read element identifier"));
            assert_eq!(
                clear_once(&control, how).await.outcome,
                Outcome::NotSent,
                "{change}"
            );
            assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device566_only_the_display_rectangle_can_redraw() {
    // Display x=[324,972), y=[600,1140). Two overlays sit entirely
    // outside, two straddle an edge, and a result fits inside.
    for x in [12, 990, 220, 820, 450] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        let mut picture = toolbar_pad(&phone, true, false);
        assert_eq!(control.taps_with_result(open_sum()).await.done.len(), 11);
        let single = x == 450;
        let plane = &mut Arc::make_mut(&mut picture).planes[0];
        for row in 720..912 {
            plane.row_mut(row)[x..x + 300].fill(191);
        }
        {
            let mut state = phone.state();
            state.actions.clear();
            state.burst = Some(Ok(toolbar_frame(picture)));
            if !single {
                let y = |n: f64| n * 926. / 2816.;
                state.tree.as_mut().unwrap().elements.insert(
                    0,
                    RawElement {
                        name: Some("Send payment".into()),
                        traits: Some(1),
                        frame: Some([
                            x as f64 * 428. / 1296.,
                            y(720.),
                            300. * 428. / 1296.,
                            y(192.),
                        ]),
                        ..Default::default()
                    },
                );
            }
        }
        let (how, trace) = read_result_calls(&phone, &control, &calls, single).await;
        if !single {
            assert_eq!(
                trace.iter().filter(|c| c.call == "read elements").count(),
                1,
                "x={x}"
            );
            assert!(!trace.iter().any(|c| c.call == "read element identifier"));
            assert_eq!(
                clear_once(&control, how).await.outcome,
                Outcome::NotSent,
                "x={x}"
            );
            assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device566_invalid_display_bounds_keep_the_original_controls() {
    // The screen is 428 points wide. Exercise both edges, a display
    // wider than the screen, and two valid controls for comparison.
    for (x, width) in [
        (-1., 214.),
        (107., 322.),
        (0., 429.),
        (0., 428.),
        (107., 214.),
    ] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        let mut picture = toolbar_pad(&phone, true, false);
        {
            let mut state = phone.state();
            let elements = &mut state.tree.as_mut().unwrap().elements;
            let frame = elements.last_mut().unwrap().frame.as_mut().unwrap();
            frame[0] = x;
            frame[2] = width;
        }
        assert_eq!(control.taps_with_result(open_sum()).await.done.len(), 11);
        Arc::make_mut(&mut picture).planes[0].row_mut(1500)[100] = 191;
        {
            let mut state = phone.state();
            state.actions.clear();
            state.tree.as_mut().unwrap().elements[1].name = Some("Send payment".into());
            state.burst = Some(Ok(toolbar_frame(picture)));
        }
        let (how, trace) = read_result_calls(&phone, &control, &calls, false).await;
        assert_eq!(
            trace.iter().filter(|c| c.call == "read elements").count(),
            1,
            "{x} {width}"
        );
        assert!(!trace.iter().any(|c| c.call == "read element identifier"));
        let start = Instant::now();
        assert_eq!(
            clear_once(&control, how).await.outcome,
            Outcome::NotSent,
            "{x} {width}"
        );
        assert!(!calls.since(start).iter().any(|c| c.call == "read elements"));
        assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
    }
}

#[tokio::test(start_paused = true)]
async fn device566_decode_two_received_pictures_before_clear() {
    for case in [
        "decoding",
        "decoding changed",
        "decoding toolbar",
        "decoding quiet toolbar",
        "decoding overlap toolbar",
        "decoding overlap persistent toolbar",
        "decoding overlap quiet toolbar",
        "decoding late",
        "decoding unmarked",
        "decoding stalled",
    ] {
        early_clear(case, temporary().dir()).await;
    }
}

#[tokio::test(start_paused = true)]
async fn device566_launch_drains_a_confirmed_backlog() {
    use crate::control::iphone::Reel;
    let store = temporary();
    for (case, front, step) in [
        ("cold", 250, 30),
        ("cached", 250, 30),
        ("stalled", 250, 30),
        ("changed", 250, 30),
        ("revoked", 250, 30),
        ("generation", 250, 30),
        ("no report", 250, 30),
        ("deadline", 250, 75),
        // Outputs that end close to the end of the old launch window, and
        // after it. Neither ends the launch any more.
        ("late", 2720, 57),
        ("late", 2731, 57),
        ("late", 2740, 57),
        ("late", 2740, 58),
        ("late", 2740, 60),
        ("late", 2752, 56),
        ("late", 2788, 57),
        ("late", 2800, 57),
        ("late marker", 2800, 57),
        ("late", 2720, 56),
        ("settled", 2740, 56),
    ] {
        let cold = case != "cached";
        let other = temporary();
        let store = if matches!(case, "cold" | "cached") {
            &store
        } else {
            &other
        };
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        let device = phone.clone();
        let once = std::sync::Once::new();
        let control = control.asking_first(move || {
            if cold && device.state().front == Front::App(CALCULATOR.into()) {
                once.call_once(|| {
                    let marker = Instant::now();
                    let lag = Duration::from_micros(892_200);
                    let (reel, _) = Reel::quiet_key(marker);
                    {
                        let mut state = device.state();
                        state.pace.as_mut().unwrap().front = front * MS;
                        state.reel = Some(Box::new(reel));
                        if !matches!(case, "no report" | "late marker") {
                            state.pending_marker = Some(marker);
                        }
                        state.frozen_frame = Some(marker - lag);
                    }
                    let tapped = device.clone();
                    device.during_input(move || {
                        let mut state = tapped.state();
                        state.frozen_frame = None;
                        state.reel = None;
                        state.pending_marker = None;
                    });
                    let decoder = device.clone();
                    tokio::spawn(async move {
                        for i in 1..=51 {
                            sleep(step * MS).await;
                            if case == "late marker" && i == 3 {
                                decoder.state().pending_marker = Some(marker);
                            }
                            if i == 5 {
                                decoder.state().pace.as_mut().unwrap().front = 250 * MS;
                            }
                            if i == 24 {
                                match case {
                                    "stalled" => return,
                                    "revoked" => decoder.state().pending_marker = None,
                                    "changed" => decoder.state().keypad = Some(1),
                                    "generation" => {
                                        let mut frame = decoder.tap_frame();
                                        let crate::control::TapFrame::Current {
                                            generation, ..
                                        } = &mut frame
                                        else {
                                            panic!()
                                        };
                                        *generation += 1;
                                        decoder.state().burst = Some(Ok(frame));
                                    }
                                    _ => {}
                                }
                            } else if i == 25 {
                                decoder.state().keypad = Some(0);
                                decoder.state().burst = None;
                            }
                            decoder.state().frozen_frame = Some(marker - lag * (51 - i) / 51);
                        }
                    });
                });
            }
            Ok(())
        });
        let start = Instant::now();
        let report = control.taps_with_result(open_sum()).await;
        let trace = calls.since(start);
        // It gets three seconds from permission, whenever the launch was.
        // Then direction and foreground are asked for, after the last output.
        if case == "stalled" || cold && step * 51 > 3000 {
            assert!(report.stopped.is_some(), "{case} {step}");
            assert!(!trace.iter().any(|c| c.call == "touch"), "{case} {step}");
            assert!(!store.dir().join("fixed-layout.json").exists());
            assert_eq!(start.elapsed(), 4972 * MS, "{case} {step}");
            continue;
        }
        assert_eq!(
            report.done.len(),
            11,
            "{:?} {:?} {trace:?}",
            report.stopped,
            *calls.skips()
        );
        let first = trace.iter().find(|c| c.call == "touch").unwrap().at_ms;
        assert_eq!(
            trace
                .iter()
                .filter(|c| c.call == "read elements" && c.at_ms < first)
                .count(),
            usize::from(cold)
        );
        assert_eq!(
            phone
                .actions()
                .iter()
                .filter(|a| a.starts_with("down "))
                .count(),
            10
        );
        assert!(store.dir().join("fixed-layout.json").is_file());
        if cold {
            assert!(first > u64::from(1972 + 51 * step + 300), "{case} {step}");
        } else {
            assert!(first < 1000);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn device567_last_launch_output_before_the_quiet_deadline() {
    last_launch_output(
        40,
        &[
            "cold", "cached", "pixels", "marker", "report", "turn", "missing", "motion",
        ],
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn calculator_launch_with_an_earlier_final_picture() {
    last_launch_output(
        38,
        &[
            "cold",
            "cached",
            "pixels",
            "marker",
            "report",
            "late marker",
            "rotate",
            "switch",
            "lock",
            "protected",
        ],
    )
    .await;
}

async fn last_launch_output(frames: u32, cases: &[&'static str]) {
    use crate::control::iphone::Reel;
    let store = temporary();
    for &case in cases {
        let cold = case != "cached";
        let other = temporary();
        let store = if matches!(case, "cold" | "cached") {
            &store
        } else {
            &other
        };
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        let control = if matches!(case, "rotate" | "switch" | "lock" | "protected") {
            let device = phone.clone();
            control.asking_first(move || {
                let mut s = device.state();
                if s.front == Front::App(CALCULATOR.into()) {
                    s.listener_front = Some(s.front.clone());
                    match case {
                        "rotate" => {
                            s.tree.as_mut().unwrap().orientation = Some(Orientation::LandscapeLeft)
                        }
                        "switch" => s.front = Front::App("other.app".into()),
                        "lock" => s.front = Front::Locked,
                        "protected" => s.front = Front::App("protected.app".into()),
                        _ => unreachable!(),
                    }
                }
                Ok(())
            })
        } else {
            control
        };
        let device = phone.clone();
        phone.after_reading(move || {
            let mut s = device.state();
            match case {
                "pixels" => s.keypad = Some(1),
                "marker" => s.pending_marker = Some(Instant::now()),
                "late marker" => s.pending_marker = s.frozen_frame,
                "report" => s.reel = None,
                "turn" => s.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown),
                "missing" => s.tree.as_mut().unwrap().orientation = None,
                _ => (),
            }
        });
        let start = Instant::now();
        let animation = async {
            if !cold {
                return;
            }
            for n in 1..=frames {
                tokio::time::sleep_until(start + n * 120 * MS).await;
                phone.state().keypad = Some(n as u16);
                phone.stops_moving();
            }
            // The sender report precedes decode. With 40 frames only 62 ms
            // remain at publication, with 38 the entire quiet interval fits.
            let marker = Instant::now();
            let (reel, _) = Reel::quiet_key(marker);
            {
                let mut s = phone.state();
                s.frozen_frame = Some(marker - 250 * MS);
                s.pending_marker = (case != "late marker").then_some(marker);
                s.reel = Some(Box::new(reel));
            }
            sleep(200 * MS).await;
            phone.state().keypad = Some(0);
            phone.state().frozen_frame = Some(marker);
            if case == "motion" {
                // Orientation is in flight from 6552 to 6672 ms. A
                // successful answer cannot overrule listener motion.
                tokio::time::sleep_until(start + 6600 * MS).await;
                phone.state().moving_keypad = true;
                phone.tell();
            }
            let device = phone.clone();
            phone.during_input(move || {
                let mut s = device.state();
                s.frozen_frame = None;
                s.pending_marker = None;
                s.reel = None;
            });
        };
        let mut batch = open_sum();
        if case == "protected" {
            batch.keep_out.push("protected.app".into());
        }
        let (report, ()) = tokio::join!(control.taps_with_result(batch), animation);
        let trace = calls.since(start);
        if cold {
            let read = trace
                .iter()
                .find(|c| c.call == "read elements")
                .unwrap()
                .at_ms;
            // Right after the last output, whatever is left of the window.
            assert_eq!(read, u64::from(frames) * 120 + 200);
        }
        if !matches!(
            case,
            "cold" | "cached" | "pixels" | "marker" | "late marker"
        ) {
            assert!(report.stopped.is_some(), "{case}");
            assert!(!trace.iter().any(|c| c.call == "touch"), "{case}");
            assert!(!store.dir().join("fixed-layout.json").exists());
            if matches!(case, "rotate" | "switch" | "lock" | "protected") {
                assert_eq!(
                    calls.skips().permit_why,
                    Some(crate::control::PermitWhy::Launch),
                    "{case} {:?} {trace:?}",
                    report.stopped
                );
            }
            if matches!(case, "turn" | "missing" | "motion") {
                let reason = report
                    .stopped
                    .as_ref()
                    .unwrap()
                    .report
                    .reason
                    .as_ref()
                    .unwrap();
                let why = crate::cli::answer::Why::from(reason);
                use crate::control::RowWhy;
                assert_eq!(
                    calls.skips().row_why,
                    Some(if case == "motion" {
                        RowWhy::LaunchWait
                    } else {
                        RowWhy::OrientationMissing
                    })
                );
                if case == "motion" {
                    // It never ends, so the limit for the whole launch does.
                    assert_eq!(*reason, crate::control::Reason::TooSlow);
                    let launch = calls.skips().launch.unwrap();
                    assert_eq!(launch.stop, Some(crate::control::LaunchStop::TimeLimit));
                    assert_eq!(launch.waited_for, Some(crate::control::LaunchWait::App));
                } else {
                    assert_eq!(why.code, "orientation_unknown");
                }
                assert_eq!(
                    calls.skips().taps_stop,
                    Some(crate::control::TapsStop::RowDirection)
                );
                assert_eq!(
                    trace.iter().filter(|c| c.call == "ask orientation").count(),
                    1
                );
            }
            continue;
        }
        assert_eq!(
            report.done.len(),
            11,
            "{:?} {:?} {trace:?}",
            report.stopped,
            *calls.skips()
        );
        let first = trace.iter().find(|c| c.call == "touch").unwrap().at_ms;
        let scans = trace
            .iter()
            .filter(|c| c.call == "read elements" && c.at_ms < first)
            .count();
        eprintln!(
            "cold={cold} first={first} preTouchAX={scans} {:?}",
            *calls.skips()
        );
        assert_eq!(scans, usize::from(cold));
        assert!(cold || first < 1000);
        assert_eq!(
            phone
                .actions()
                .iter()
                .filter(|a| a.starts_with("down "))
                .count(),
            10
        );
        // One level on one pixel is a refined picture. The next launch has
        // to find the refined one.
        let file = store.dir().join("fixed-layout.json");
        assert!(file.is_file(), "{case} {:?} {trace:?}", *calls.skips());
        if case == "pixels" {
            continue;
        }
        check_result_and_clears(&phone, &control, &calls, true).await;
        assert!(file.is_file());
    }
}

#[tokio::test(start_paused = true)]
async fn device567_confirmed_result_behind_a_key_highlight() {
    use crate::control::iphone::Reel;
    for case in [
        "restored",
        "no toolbar",
        "changed",
        "replaced",
        "revoked",
        "late",
        "toolbar",
    ] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        let pad = toolbar_pad(&phone, false, false);
        let single = matches!(case, "restored" | "no toolbar");
        if case == "no toolbar" {
            phone.state().tree.as_mut().unwrap().elements.remove(0);
        }
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        let start = Instant::now();
        let mut result = (*pad).clone();
        for i in 0..444_266 {
            result.planes[0].row_mut(680 + i / 1296)[i % 1296] = 240;
        }
        let mut intermediate = result.clone();
        for i in 0..15_050 {
            intermediate.planes[0].row_mut(1161 + i / 282)[354 + i % 282] = 127;
        }
        if case == "toolbar" {
            intermediate.planes[0].row_mut(155)[45] = 127;
        }
        phone.state().burst = Some(Ok(toolbar_frame(Arc::new(intermediate))));
        let decode = async {
            sleep(1400 * MS).await;
            let marker = Instant::now();
            let (reel, _) = Reel::quiet_key(marker);
            {
                let mut state = phone.state();
                state.dated_video = Some(start);
                state.pending_marker = Some(marker);
                state.reel = Some(Box::new(reel));
                state.frozen_frame = Some(marker - 160 * MS);
            }
            sleep(if case == "late" { 400 } else { 280 } * MS).await;
            {
                let mut s = phone.state();
                if case == "changed" {
                    s.tree.as_mut().unwrap().elements[18].name = Some("Send payment".into());
                } else {
                    s.burst = Some(Ok(toolbar_frame(Arc::new(result))));
                }
                s.frozen_frame = Some(marker);
                if case == "replaced" {
                    s.pending_marker = Some(Instant::now());
                }
                if case == "revoked" {
                    s.reel = None;
                }
            }
            let device = phone.clone();
            phone.during_input(move || {
                let mut state = device.state();
                state.dated_video = None;
                state.pending_marker = None;
                state.reel = None;
                state.frozen_frame = None;
                state.burst = Some(Ok(toolbar_frame(pad)));
            });
        };
        phone.state().actions.clear();
        let ((how, trace), ()) =
            tokio::join!(read_result_calls(&phone, &control, &calls, single), decode);
        if !single {
            assert_eq!(
                trace.iter().filter(|c| c.call == "read elements").count(),
                1,
                "{case}"
            );
            assert!(!trace.iter().any(|c| c.call == "read element identifier"));
            if case == "changed" {
                assert_eq!(clear_once(&control, how).await.outcome, Outcome::NotSent);
            }
            assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
            continue;
        }
        assert_eq!(calls.skips().display_why, None);
        for _ in 0..2 {
            let start = Instant::now();
            let done = clear_once(&control, how.clone()).await;
            assert_eq!(done.outcome, Outcome::Sent, "{done:?}");
            assert!(
                !calls
                    .since(start)
                    .iter()
                    .any(|c| c.call.starts_with("read element"))
            );
            assert!(start.elapsed() < 1000 * MS);
        }
        assert!(store.dir().join("fixed-layout.json").is_file());
    }
}

#[tokio::test(start_paused = true)]
async fn device567_delayed_poll_cannot_renew_the_result_budget() {
    // Wake between the two deadlines, then beyond both with the
    // restored output already available on the first poll.
    check_result_fallback(false, 95, 1780, 1735).await;
    check_result_fallback(false, 215, 1790, 1790).await;
}

#[tokio::test(start_paused = true)]
async fn device567_unsplit_history_is_not_a_key_highlight() {
    check_result_fallback(true, 0, 1680, 1585).await;
}

async fn check_result_fallback(unsplit: bool, delay: u32, publish: u32, fallback: u64) {
    use crate::control::iphone::Reel;
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    let pad = toolbar_pad(&phone, false, false);
    if unsplit {
        let mut state = phone.state();
        let keys = &mut state.tree.as_mut().unwrap().elements;
        keys[0].frame.as_mut().unwrap()[1] = 100.; // History, above the display.
        keys.last_mut().unwrap().frame.as_mut().unwrap()[2] = 429.; // Screen width 428.
    }
    assert_eq!(control.taps_with_result(open_sum()).await.done.len(), 11);
    phone.state().actions.clear();
    let start = Instant::now();
    let mut intermediate = (*pad).clone();
    let (row, col) = if unsplit { (340, 45) } else { (1161, 354) };
    intermediate.planes[0].row_mut(row)[col] = 127;
    phone.state().burst = Some(Ok(toolbar_frame(Arc::new(intermediate))));
    let decode = async {
        sleep(1400 * MS).await;
        let marker = Instant::now();
        let (reel, _) = Reel::quiet_key(marker);
        {
            let mut state = phone.state();
            state.dated_video = Some(start);
            state.pending_marker = Some(marker);
            state.reel = Some(Box::new(reel));
            state.frozen_frame = Some(marker - 160 * MS);
        }
        if delay > 0 {
            tokio::time::sleep_until(start + 1575 * MS).await;
            tokio::time::advance(delay * MS).await;
        }
        tokio::time::sleep_until(start + publish * MS).await;
        let mut state = phone.state();
        state.burst = Some(Ok(toolbar_frame(pad)));
        state.frozen_frame = Some(marker);
    };
    let ((_, trace), ()) = tokio::join!(read_result_calls(&phone, &control, &calls, false), decode);
    assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
    assert_eq!(
        trace
            .iter()
            .filter(|c| c.call == "read elements")
            .map(|c| c.at_ms)
            .collect::<Vec<_>>(),
        [fallback],
        "{trace:?}"
    );
    assert!(!trace.iter().any(|c| c.call == "read element identifier"));
}

#[tokio::test(start_paused = true)]
async fn launch_cache_budget_does_not_restart_on_decoder_output() {
    for case in [
        "quiet",
        "switch",
        "lock",
        "protected",
        "rotate",
        "pixels",
        "motion",
        "stream",
        "redraw",
    ] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        let start = Instant::now();
        let mut batch = open_sum();
        batch.keep_out.push("protected.app".into());
        let device = phone.clone();
        let control = control.asking_first(move || {
            let mut s = device.state();
            if s.front == Front::App(CALCULATOR.into()) {
                s.listener_front = Some(s.front.clone());
                match case {
                    "switch" => s.front = Front::App("other.app".into()),
                    "lock" => s.front = Front::Locked,
                    "protected" => s.front = Front::App("protected.app".into()),
                    "rotate" => {
                        s.tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
                    }
                    "pixels" => s.keypad = Some(99),
                    "stream" => s.without_changes = true,
                    "motion" => {
                        // Begin during the 40 ms post-permit front check.
                        s.pace.as_mut().unwrap().change = 5 * MS;
                        drop(s);
                        device.moves();
                    }
                    _ => (),
                }
            }
            Ok(())
        });
        let animation = async {
            // Detector already quiet, decoder still catching up. Only its
            // final marker can prove the exact picture from before the scan.
            for n in 1..=14 {
                tokio::time::sleep_until(start + n * 120 * MS).await;
                let mut s = phone.state();
                s.keypad = Some(n as u16);
                if n == 14 {
                    s.pulsing = true;
                    s.frozen_frame = Some(Instant::now());
                }
            }
            if case == "redraw" {
                sleep(220 * MS).await;
                phone.state().frozen_frame = Some(Instant::now());
            }
        };
        let (report, ()) = tokio::join!(control.taps_with_result(batch), animation);
        let trace = calls.since(start);
        let read = trace.iter().find(|c| c.call == "read elements").unwrap();
        assert!(read.at_ms <= 1800, "{case} {trace:?}");
        // Another output with the same pixels is not a change.
        let is_same = matches!(case, "quiet" | "redraw");
        let file = store.dir().join("fixed-layout.json");
        assert_eq!(file.is_file(), is_same, "{case} {trace:?}");
        if is_same {
            assert_eq!(report.done.len(), 11, "{report:?} {trace:?}");
        } else {
            assert!(report.stopped.is_some(), "{case} {trace:?}");
            assert!(!trace.iter().any(|c| c.call == "touch"), "{case}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn result_refusal_reports_only_the_observed_evidence() {
    use crate::control::ResultIssue;
    for expected in [
        ResultIssue::Monitor,
        ResultIssue::Layout,
        ResultIssue::App,
        ResultIssue::Channel,
    ] {
        let store = temporary();
        let (phone, control, _) = setup(store.dir());
        dual_trait_pad(&phone);
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        let invalidate = async {
            match expected {
                ResultIssue::Monitor => phone.state().log = Default::default(),
                ResultIssue::LayoutOnly => unreachable!("that one is read again"),
                ResultIssue::Layout => {
                    phone.state().tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown)
                }
                ResultIssue::App => {
                    // Keep the listener steady. Only the closing direct
                    // question sees the other app.
                    let mut s = phone.state();
                    s.tree
                        .as_mut()
                        .unwrap()
                        .elements
                        .last_mut()
                        .unwrap()
                        .identifier = Some("StandardInputView;value:6,912".into());
                    s.launch_samples
                        .push_back(Ok(Front::App("other.app".into())));
                }
                ResultIssue::Channel => {
                    // Hold the decoder behind the lift while the pinned
                    // stream disappears during the settling loop.
                    phone.state().decoding_until = Some(Instant::now() + 900 * MS);
                    sleep(340 * MS).await;
                    phone.hide_changes();
                }
            }
        };
        let how = Read {
            reader: "cli".into(),
            is_result: true,
            ..Read::default()
        };
        let ((), (tree, _, issue)) =
            tokio::join!(biased; invalidate, control.read_for_state(how, false));
        assert!(tree.is_err(), "{expected:?}");
        assert_eq!(issue, Some(expected));
    }
}

/// When only the listener lost track after the last tap, the result is read
/// once more, and a direct question follows. That never taps anything.
#[tokio::test(start_paused = true)]
async fn a_result_is_read_once_more_if_only_the_listener_lost_track() {
    use crate::control::{Break, ResultIssue};
    for (case, is_read, again) in [
        ("gap", true, true),
        ("unclear", true, true),
        ("repeated", true, true),
        ("touch", false, false),
        ("switch", false, false),
        ("home", false, false),
        ("lock", false, false),
        ("protected", false, false),
        ("touch later", false, true),
        ("switch later", false, true),
        ("silent switch later", false, true),
        ("turn later", false, true),
    ] {
        let store = temporary();
        let (phone, control, calls) = setup(store.dir());
        dual_trait_pad(&phone);
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        calls.clear();
        phone.state().actions.clear();
        let calculator = Front::App(CALCULATOR.into());
        let bank = Front::App("com.example.bank".into());
        let change = async {
            let log = phone.state().log.clone();
            match case {
                "unclear" => log.record(&Front::Unclear("unnamed".into())),
                "repeated" => log.app_state(calculator.clone(), true, false),
                "touch" => log.is_touched(),
                "switch" => log.record(&bank),
                "home" => log.record(&Front::Home),
                "lock" => log.record(&Front::Locked),
                "protected" => {
                    log.protect_apps(Arc::new(["com.example.bank".into()]));
                    log.app_state(bank.clone(), false, false);
                }
                _ => log.misses_a_beat(),
            }
            if matches!(case, "switch" | "home" | "lock" | "unclear") {
                log.record(&calculator);
            }
            if !case.ends_with("later") {
                return;
            }
            // While the second reading is under way.
            sleep(700 * MS).await;
            match case {
                "touch later" => log.is_touched(),
                "switch later" => {
                    log.record(&bank);
                    log.record(&calculator);
                }
                "silent switch later" => phone.state().front = bank.clone(),
                _ => {
                    let way = Some(Orientation::UpsideDown);
                    phone.state().tree.as_mut().unwrap().orientation = way;
                }
            }
        };
        let how = Read {
            reader: "cli".into(),
            is_result: true,
            ..Read::default()
        };
        let ((), (tree, _, issue)) =
            tokio::join!(biased; change, control.read_for_state(how, false));
        let skips = *calls.skips();
        eprintln!("{case}: {} {issue:?} {skips:?}", tree.is_ok());
        assert_eq!(tree.is_ok(), is_read, "{case} {skips:?}");
        assert_eq!(skips.result_again, Some(again), "{case}");
        let found = match case {
            // The second reading knew better.
            "silent switch later" => ResultIssue::App,
            "turn later" => ResultIssue::Layout,
            _ => ResultIssue::Monitor,
        };
        assert_eq!(issue, (!is_read).then_some(found), "{case}");
        match case {
            "gap" => assert_eq!(skips.broken_by, Some(Break::Gap)),
            "touch" => assert_eq!(skips.broken_by, Some(Break::Touch)),
            _ => {}
        }
        assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
    }
}

/// When the video was not still during a reading of the result, it is read
/// once more as soon as it is. That never taps anything either.
#[tokio::test(start_paused = true)]
async fn a_result_is_read_once_more_when_the_screen_is_still_again() {
    use crate::control::{MapKept, ResultUnread, UnsureWhy};
    for (case, is_read, reads, again) in [
        ("settled", true, 2, Some(true)),
        ("moving", true, 2, Some(true)),
        ("moving on", false, 1, Some(false)),
        ("settled twice", false, 2, Some(true)),
        ("touch", false, 1, None),
        ("app", false, 1, None),
        ("home", false, 1, None),
        ("lock", false, 1, None),
        ("protected", false, 1, None),
        ("touch in between", false, 1, Some(false)),
        ("app in between", false, 1, Some(false)),
        ("home in between", false, 1, Some(false)),
        ("lock in between", false, 1, Some(false)),
        ("protected in between", false, 1, Some(false)),
        ("layout in between", false, 1, Some(false)),
        ("gap in between", false, 1, Some(false)),
        ("channel in between", false, 1, Some(false)),
        ("touch later", false, 2, Some(true)),
        ("app later", false, 2, Some(true)),
        ("home later", false, 2, Some(true)),
        ("lock later", false, 2, Some(true)),
        ("protected later", false, 2, Some(true)),
        ("layout later", false, 2, Some(true)),
        ("gap later", false, 2, Some(true)),
        ("channel later", false, 2, Some(true)),
        ("silent app later", false, 2, Some(true)),
        ("turn later", false, 2, Some(true)),
        ("root in between", false, 2, Some(true)),
        ("error in between", false, 2, Some(true)),
    ] {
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
            display.identifier = Some("StandardInputView;value:6,912".into());
        }
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11);
        calls.clear();
        phone.state().actions.clear();
        let scene = |is_still| {
            let now = Instant::now();
            let scene = Scene {
                is_still,
                changed: Some(now),
                settled: is_still.then_some(now),
            };
            phone.state().screen.send_replace(scene);
        };
        let event = |what: &str| match what {
            "gap" => phone.state().log.misses_a_beat(),
            "channel" => {
                let mut state = phone.state();
                let scene = *state.screen.borrow();
                state.screen = watch::Sender::new(scene);
            }
            "silent app" => {
                let mut state = phone.state();
                state.listener_front = Some(state.front.clone());
                state.front = Front::App("com.example.bank".into());
            }
            "turn" => {
                phone.state().tree.as_mut().unwrap().orientation = Some(Orientation::UpsideDown);
            }
            "root" => phone.state().tree.as_mut().unwrap().app_name = Some("Bank".into()),
            "error" => phone.state().tree.as_mut().unwrap().has_ended = false,
            what => tells(&phone, what),
        };
        let reading = |which: usize| {
            let calls = calls.clone();
            async move {
                while calls.begun("read elements") < which {
                    sleep(10 * MS).await;
                }
                sleep(20 * MS).await;
            }
        };
        let (what, when) = case
            .split_once(" in between")
            .map(|(what, _)| (what, 1))
            .or_else(|| case.strip_suffix(" later").map(|what| (what, 2)))
            .unwrap_or((case, 0));
        let change = async {
            reading(1).await;
            let moves = case.starts_with("moving") || when == 1;
            scene(!moves);
            if matches!(what, "touch" | "app" | "home" | "lock" | "protected") && when == 0 {
                event(what);
            }
            if case == "moving" || when == 1 {
                // The first reading is over, and the screen still moves.
                while calls.skips().result_again.is_none() {
                    sleep(10 * MS).await;
                }
                sleep(50 * MS).await;
                if when == 1 {
                    event(what);
                }
                sleep(200 * MS).await;
                assert_eq!(calls.begun("read elements"), 1, "{case}");
                scene(true);
            }
            if when == 2 || case == "settled twice" {
                reading(2).await;
                match what {
                    "settled twice" => scene(true),
                    what => event(what),
                }
            }
            std::future::pending::<()>().await;
        };
        let how = Read {
            reader: "cli".into(),
            is_result: true,
            ..Read::default()
        };
        let (tree, _, issue) = tokio::select! {
            biased;
            () = change => unreachable!(),
            read = control.read_for_state(how, false) => read,
        };
        let skips = *calls.skips();
        let count = calls.begun("read elements");
        eprintln!("{case}: {} {issue:?} {count} {skips:?}", tree.is_ok());
        assert_eq!((tree.is_ok(), count), (is_read, reads), "{case} {skips:?}");
        if when == 0 && !is_read && again.is_none() {
            assert_ne!(skips.result_again, Some(true), "{case} {skips:?}");
        } else {
            assert_eq!(skips.result_again, again, "{case} {skips:?}");
        }
        let unread = match what {
            _ if again.is_none() || is_read => None,
            "moving on" => Some(ResultUnread::NotStill),
            "settled twice" => Some(ResultUnread::Moved),
            "gap" | "layout" => Some(ResultUnread::Monitor),
            "channel" => Some(ResultUnread::Video),
            "silent app" | "turn" | "root" | "error" => Some(ResultUnread::Layout),
            _ => Some(ResultUnread::News),
        };
        assert_eq!(skips.result_unread, unread, "{case} {skips:?}");
        let moved = skips.unsure_again.map(|unsure| unsure.why);
        let expected = match case {
            "settled twice" => Some(UnsureWhy::Moved),
            "channel later" => Some(UnsureWhy::Ended),
            _ => None,
        };
        assert_eq!(moved, expected, "{case}");
        if let Ok(tree) = tree {
            let says = tree.elements.last().unwrap().identifier.as_deref();
            assert_eq!(says, Some("StandardInputView;value:6,912"), "{case}");
            let unsure = skips.unsure.unwrap();
            assert_eq!(unsure.why, UnsureWhy::Moved, "{case}");
            assert!(unsure.moved_ms.is_some_and(|ms| ms >= 0), "{unsure:?}");
            assert_eq!(skips.map.and_then(|map| map.kept), Some(MapKept::No));
        }
        assert!(!phone.actions().iter().any(|a| a.starts_with("down")));
    }
}

/// Keys that came with a result are compared with a new reading if they
/// cannot be gone by alone. If that fails, it tells in what, but not what.
#[tokio::test(start_paused = true)]
async fn a_failed_comparison_of_the_keys_tells_only_the_kind_of_difference() {
    use crate::control::{KeyBy, MapDiffers, MapStop, MapUnused, Moved, SkipReason};
    let none = MapDiffers::default();
    for (case, stop, differs) in [
        ("same", None, None),
        ("primed", None, None),
        (
            "name",
            Some(MapStop::Differs),
            Some(MapDiffers { name: true, ..none }),
        ),
        ("withheld", Some(MapStop::Withheld), None),
        (
            "value",
            Some(MapStop::Differs),
            Some(MapDiffers {
                value: true,
                ..none
            }),
        ),
        (
            "place",
            Some(MapStop::Differs),
            Some(MapDiffers {
                place: true,
                moved_others: Some(Moved {
                    count: 1,
                    tenths: 10,
                }),
                ..none
            }),
        ),
        (
            "state",
            Some(MapStop::Differs),
            Some(MapDiffers {
                state: true,
                ..none
            }),
        ),
        (
            "identifier",
            Some(MapStop::Differs),
            Some(MapDiffers {
                identifier: true,
                ..none
            }),
        ),
        (
            "count",
            Some(MapStop::Differs),
            Some(MapDiffers {
                count: true,
                ..none
            }),
        ),
        (
            "size",
            Some(MapStop::Differs),
            Some(MapDiffers {
                screen: true,
                ..none
            }),
        ),
        ("root", Some(MapStop::ScreenMoved), None),
    ] {
        let store = temporary();
        let (phone, control, calls, how, began) = dynamic_result(store.dir(), true, false).await;
        {
            let mut state = phone.state();
            // A quick reading of a phone has no identifiers.
            let tree = state.tree.as_mut().unwrap();
            tree.has_ids = false;
            tree.elements.iter_mut().for_each(|e| e.identifier = None);
            let last = tree.elements.last_mut().unwrap();
            match case {
                "primed" => state.needs_frame = true,
                "name" => last.name = Some("private-name".into()),
                // Without a name, nobody knows what it is the value of.
                "withheld" => last.value = Some("private-value".into()),
                "value" => {
                    let key = tree.elements.iter_mut().find(|e| e.name.is_some());
                    key.unwrap().value = Some("private-value".into());
                }
                "place" => last.frame.as_mut().unwrap()[3] -= 1.,
                "state" => last.traits = last.traits.map(|bits| bits | 1 << 8),
                "identifier" => last.identifier = Some("private-id".into()),
                "count" => drop(tree.elements.pop()),
                "size" => tree.size = Some((429., 926.)),
                "root" => tree.app_name = Some("private-app".into()),
                _ => {}
            }
        }
        let done = clear_once(&control, how).await;
        let trace = calls.since(began);
        let skips = *calls.skips();
        let map = skips.map.unwrap();
        assert_eq!((map.stop, map.differs), (stop, differs), "{case}");
        let unused = match case {
            "size" => MapUnused::NotCurrent,
            _ => MapUnused::Late,
        };
        assert_eq!(map.unused, Some(unused), "{case}");
        assert_eq!(map.primed_ms.is_some(), case == "primed", "{case}");
        let reads = trace.iter().filter(|c| c.call == "read elements").count();
        let downs = phone.actions();
        let downs = downs.iter().filter(|a| a.starts_with("down")).count();
        let sent = stop.is_none();
        assert_eq!(downs, usize::from(sent), "{case} {trace:?}");
        // A Clear without a picture in time is read once more.
        assert!(reads == 1 || sent && reads == 2, "{case} {trace:?}");
        assert_eq!(done.outcome == Outcome::Sent, sent, "{case} {done:?}");
        if sent {
            assert_eq!(skips.ac_skip, Some(SkipReason::Recheck), "{case}");
        }
        if case == "primed" {
            // No picture comes, so all of that time goes by.
            assert_eq!(map.primed_ms, Some(300));
            assert!(phone.key_asked().is_some_and(|(_, by)| by == KeyBy::Tap));
        }
        let told = serde_json::to_string(&skips).unwrap();
        assert!(!told.contains("private"), "{told}");
    }
}

const SHOWN: &str = "StandardInputView;value:6,912";

/// How a result went out, and what was left of its keys.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Given {
    WithKeys,
    WithoutKeys,
    /// With its keys, but something else was asked before the Clear.
    KeysLost,
    AfterGap,
    AfterMotion,
}

/// A whole sum and its result, read by the one that clears it later.
async fn given(given: Given) -> (Fake, Control, Calls, Read, Store) {
    use crate::control::MapKept;
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    {
        let mut state = phone.state();
        state.no_surface = true;
        state.list_faults.clear();
        let tree = state.tree.as_mut().unwrap();
        if given == Given::WithoutKeys {
            // What is called so now can be something else after the sum.
            let clear = tree.elements.iter_mut();
            let mut clear = clear.filter(|e| e.name.as_deref() == Some(CLEAR));
            clear.next().unwrap().name = Some("지우기".into());
        } else if given != Given::KeysLost {
            // Then the whole screen is read for the result.
            tree.has_ids = true;
            let display = tree.elements.last_mut().unwrap();
            display.identifier = Some(SHOWN.into());
            display.handle = None;
        }
    }
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    calls.clear();
    {
        let mut state = phone.state();
        let elements = &mut state.tree.as_mut().unwrap().elements;
        let clear = elements.iter_mut();
        let mut clear = clear.filter(|e| e.name.as_deref() == Some("지우기"));
        if let Some(clear) = clear.next() {
            clear.name = Some(CLEAR.into());
        }
        elements.last_mut().unwrap().identifier = Some(SHOWN.into());
    }
    if given == Given::AfterGap {
        phone.state().log.misses_a_beat();
    } else if given == Given::AfterMotion {
        let (phone, calls) = (phone.clone(), calls.clone());
        tokio::spawn(async move {
            while calls.begun("read elements") < 1 {
                sleep(5 * MS).await;
            }
            sleep(20 * MS).await;
            moves(&phone, false);
            sleep(250 * MS).await;
            moves(&phone, true);
        });
    }
    let how = Read {
        reader: "cli".into(),
        ..Read::default()
    };
    let result = Read {
        is_result: true,
        ..how.clone()
    };
    let tree = control.read_tree(result).await.expect("a result");
    tree.told.set();
    let kept = calls.skips().map.and_then(|map| map.kept);
    let has_keys = matches!(given, Given::WithKeys | Given::KeysLost);
    let expected = match has_keys {
        true => MapKept::WithPicture,
        false => MapKept::No,
    };
    assert_eq!(kept, Some(expected), "{given:?}");
    shows_number(&phone, Some(SHOWN));
    calls.clear();
    phone.state().actions.clear();
    sleep(300 * MS).await;
    (phone, control, calls, how, store)
}

fn moves(phone: &Fake, is_still: bool) {
    let now = Instant::now();
    phone.state().screen.send_replace(Scene {
        is_still,
        changed: Some(now),
        settled: is_still.then_some(now),
    });
}

/// A quick reading has no identifier, and the iPhone tells it when asked.
fn shows_number(phone: &Fake, number: Option<&'static str>) {
    let mut state = phone.state();
    let display = state.tree.as_mut().unwrap().elements.last_mut().unwrap();
    display.handle = Some(vec![60, 7]);
    display.identifier = None;
    let device = phone.clone();
    state.after_reading = Some(Box::new(move || {
        let mut state = device.state();
        let display = state.tree.as_mut().unwrap().elements.last_mut().unwrap();
        display.identifier = number.map(Into::into);
    }));
}

/// From now on, in a reading as well as to a question.
fn tells_number(phone: &Fake, number: &str) {
    let mut state = phone.state();
    state.after_reading = None;
    let display = state.tree.as_mut().unwrap().elements.last_mut().unwrap();
    display.identifier = Some(number.into());
}

fn redraws(phone: &Fake, is_other: bool) {
    phone.state().display_pixel = 222;
    if is_other {
        moves(phone, true);
        shows_number(phone, Some("StandardInputView;value:7"));
    }
}

async fn clear_given(how: Given, event: &'static str) {
    use crate::control::{AfterResult, UnknownWhy};
    let (phone, control, calls, read, _store) = given(how).await;
    match event {
        "nothing" => {}
        "gap" | "gap, no number" => {
            let log = phone.state().log.clone();
            log.misses_a_beat();
            log.record(&Front::App(CALCULATOR.into()));
            log.reconciled();
            if event != "gap" {
                shows_number(&phone, None);
            }
        }
        "no picture" => phone.state().keypad = None,
        "redrawn" | "number" => redraws(&phone, event == "number"),
        event => tells(&phone, event),
    }
    sleep(300 * MS).await;
    if how == Given::KeysLost {
        let _ = control.capture().await;
    }
    let _ = control.front().await;
    let done = clear_once(&control, read.clone()).await;
    let tag = format!("{how:?} {event} {done:?} {:?}", *calls.skips());
    let downs = |phone: &Fake| {
        let all = phone.actions();
        all.iter().filter(|a| a.starts_with("down")).count()
    };
    let asked = calls.begun("read element identifier");
    let after = calls.skips().after_result;
    let is_kept = how == Given::WithKeys;
    let (taps, expected, asks) = match event {
        "nothing" => (true, AfterResult::Quiet, 0),
        // The reading finds the keys where they are now.
        "layout" => (true, AfterResult::Quiet, 0),
        "gap" | "redrawn" | "no picture" => (true, AfterResult::SameNumber, 1),
        "gap, no number" => (true, AfterResult::Unknown, 1),
        "number" => (false, AfterResult::OtherNumber, 1),
        _ => (false, AfterResult::News, 0),
    };
    // Where the keys are that came with it has to be as it was, too.
    let taps = match is_kept {
        true => matches!(event, "nothing" | "redrawn" | "no picture"),
        false => taps,
    };
    assert_eq!(downs(&phone), usize::from(taps), "{tag}");
    if !is_kept {
        assert_eq!(after, Some(expected), "{tag}");
        let why = (event == "gap, no number").then_some(UnknownWhy::NoAnswer);
        assert_eq!(calls.skips().after_unknown, why, "{tag}");
        assert_eq!(asked, asks, "{tag}");
        assert_eq!(calls.begun("read elements"), 1, "{tag}");
    }
    if !taps {
        // Whoever asks again knows that something was different, so that stops it
        // only once. The key comes from a reading after that.
        shows_number(&phone, Some(SHOWN));
        calls.clear();
        let _ = control.front().await;
        let done = clear_once(&control, read).await;
        let tag = format!("{tag} {done:?} {:?}", *calls.skips());
        assert_eq!(done.outcome, Outcome::Sent, "{tag}");
        assert_eq!(downs(&phone), 1, "{tag}");
        assert_eq!(calls.begun("read elements"), 1, "{tag}");
    }
}

/// Nothing may have happened since the result that the caller saw, whichever
/// way the key is found. Without any sign of that, the Clear goes out.
#[test]
fn a_clear_counts_everything_since_its_result() {
    for how in [
        Given::WithKeys,
        Given::WithoutKeys,
        Given::KeysLost,
        Given::AfterGap,
        Given::AfterMotion,
    ] {
        for event in [
            "nothing",
            "gap",
            "gap, no number",
            "redrawn",
            "no picture",
            "layout",
            "touch",
            "app",
            "home",
            "lock",
            "protected",
            "number",
        ] {
            paused(clear_given(how, event));
        }
    }
}

/// A tap that ended for a reason of its own says nothing about what came, so the
/// next one still counts it. Another app in front does say it.
#[tokio::test(start_paused = true)]
async fn a_clear_still_counts_what_the_one_before_did_not_tell() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for how in [Given::WithKeys, Given::WithoutKeys, Given::AfterGap] {
        for (case, expected) in [("denied", [0, 0, 1]), ("other app", [0, 1, 0])] {
            let (phone, control, _calls, read, _store) = given(how).await;
            tells_number(&phone, SHOWN);
            let (device, is_denied) = (phone.clone(), Arc::new(AtomicBool::new(case == "denied")));
            let control = control.asking_first(move || {
                if is_denied.swap(false, Ordering::Relaxed) {
                    tells(&device, "touch");
                    return Err("revoked".into());
                }
                Ok(())
            });
            if case == "other app" {
                phone.show(Front::App("com.example.bank".into()));
                sleep(300 * MS).await;
            }
            for tap in expected {
                phone.state().actions.clear();
                let done = clear_once(&control, read.clone()).await;
                let downs = phone.actions();
                let downs = downs.iter().filter(|a| a.starts_with("down")).count();
                assert_eq!(downs, tap, "{how:?} {case} {done:?}");
                if tap == 1 {
                    break;
                }
                phone.show(Front::App(CALCULATOR.into()));
                sleep(300 * MS).await;
            }
        }
    }
}

/// The same up to the finger, between any two looks at the news.
#[test]
fn a_clear_read_anew_counts_news_between_any_two_looks() {
    for (how, event) in [
        (Given::WithoutKeys, "touch"),
        (Given::WithoutKeys, "app"),
        (Given::AfterGap, "touch"),
        (Given::AfterGap, "home"),
        (Given::AfterMotion, "lock"),
        (Given::AfterMotion, "protected"),
    ] {
        let mut looks = 0;
        let mut tapped = vec![];
        while let Some(is_down) = paused(given_at_look(how, event, looks + 1)) {
            looks += 1;
            if is_down {
                tapped.push(looks);
            }
        }
        assert!(tapped.is_empty(), "{how:?} {event}: looks {tapped:?}");
        assert!(looks > 10, "{how:?} {event}: {looks}");
    }
}

/// Like [`news_at_look`].
async fn given_at_look(how: Given, event: &'static str, look: usize) -> Option<bool> {
    let (phone, control, _calls, read, _store) = given(how).await;
    let is_down = |phone: &Fake| phone.actions().iter().any(|a| a.starts_with("down"));
    let came_first = Arc::new(Mutex::new(false));
    let (device, first) = (phone.clone(), came_first.clone());
    phone.at_look(look, move || {
        *first.lock().unwrap() = !is_down(&device);
        tells(&device, event);
    });
    clear_once(&control, read).await;
    let came_first = *came_first.lock().unwrap();
    came_first.then(|| is_down(&phone))
}

/// Another number can also show up while the key is being looked for. Each of
/// these takes a while, so they run side by side.
mod a_clear_read_anew_looks_at_the_number_until_the_finger {
    use super::{Given::*, looks_at_the_number as looks};

    #[test]
    fn without_keys_and_redrawn() {
        looks(WithoutKeys, "redrawn");
    }

    #[test]
    fn without_keys_and_another() {
        looks(WithoutKeys, "number");
    }

    #[test]
    fn without_keys_and_another_never_asked() {
        looks(WithoutKeys, "number, never asked");
    }

    #[test]
    fn after_a_gap_and_redrawn() {
        looks(AfterGap, "redrawn");
    }

    #[test]
    fn after_a_gap_and_another() {
        looks(AfterGap, "number");
    }

    #[test]
    fn after_a_gap_and_another_never_asked() {
        looks(AfterGap, "number, never asked");
    }

    #[test]
    fn after_motion_and_redrawn() {
        looks(AfterMotion, "redrawn");
    }

    #[test]
    fn after_motion_and_another() {
        looks(AfterMotion, "number");
    }

    #[test]
    fn after_motion_and_another_never_asked() {
        looks(AfterMotion, "number, never asked");
    }
}

fn looks_at_the_number(how: Given, event: &'static str) {
    let cells = (0..1500).step_by(10).map(Some).chain([None]);
    let cells: Vec<Option<u64>> = cells.collect();
    let pressed: Vec<(Option<u64>, bool)> = std::thread::scope(|scope| {
        let parts = cells.chunks(20).map(|part| {
            let run = move |at: &Option<u64>| {
                paused(number_during(how, event, *at)).map(|is_down| (*at, is_down))
            };
            scope.spawn(move || part.iter().filter_map(run).collect::<Vec<_>>())
        });
        let parts: Vec<_> = parts.collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().unwrap())
            .collect()
    });
    assert!(pressed.len() > 100, "{how:?} {event}: {}", pressed.len());
    for (at, is_down) in pressed {
        // Without a way to ask, only a reading can tell.
        if event == "number, never asked" && at.is_none() {
            continue;
        }
        assert_eq!(is_down, event == "redrawn", "{how:?} {event} {at:?}");
    }
}

/// Whether it was tapped, if that came before the finger. Without a time it
/// comes while the caller is asked for permission.
async fn number_during(how: Given, event: &'static str, at: Option<u64>) -> Option<bool> {
    let (phone, control, _calls, read, _store) = given(how).await;
    tells_number(&phone, SHOWN);
    if event == "number, never asked" {
        let mut state = phone.state();
        let tree = state.tree.as_mut().unwrap();
        tree.has_ids = true;
        tree.elements.last_mut().unwrap().handle = None;
    }
    let is_down = |phone: &Fake| phone.actions().iter().any(|a| a.starts_with("down"));
    let came_first = Arc::new(Mutex::new(false));
    let (device, first) = (phone.clone(), came_first.clone());
    let happens = move || {
        *first.lock().unwrap() = !is_down(&device);
        redraws(&device, false);
        if event != "redrawn" {
            moves(&device, true);
            tells_number(&device, "StandardInputView;value:7");
        }
    };
    if let Some(at) = at {
        tokio::spawn(async move {
            sleep(Duration::from_millis(at)).await;
            happens();
        });
        clear_once(&control, read).await;
    } else {
        let control = control.asking_first(move || {
            happens();
            Ok(())
        });
        clear_once(&control, read).await;
    }
    let came_first = *came_first.lock().unwrap();
    came_first.then(|| is_down(&phone))
}

/// A newer screen that went out is what the next Clear goes by.
#[tokio::test(start_paused = true)]
async fn a_clear_goes_by_the_last_screen_that_went_out() {
    for went_out in [false, true] {
        let (phone, control, calls, read, _store) = given(Given::WithoutKeys).await;
        tells(&phone, "touch");
        let quick = Read {
            quick: true,
            ..read.clone()
        };
        let tree = control.read_tree(quick).await.unwrap();
        if went_out {
            tree.told.set();
        }
        calls.clear();
        let done = clear_once(&control, read).await;
        let is_sent = done.outcome == Outcome::Sent;
        assert_eq!(is_sent, went_out, "{done:?} {:?}", *calls.skips());
    }
}

/// The operators are called by their names, as on an iPhone, and can be chosen by
/// their symbols.
fn named_operators(phone: &Fake) {
    let mut state = phone.state();
    for element in &mut state.tree.as_mut().unwrap().elements {
        let name = match element.name.as_deref() {
            Some("+") => "더하기",
            Some("-") => "빼기",
            Some("*") => "곱하기",
            Some("/") => "나누기",
            Some("%") => "퍼센트",
            Some("=") => "등호",
            _ => continue,
        };
        element.name = Some(name.into());
    }
}

/// Where a comparison of the keys failed, it tells by how much, and whether
/// that went away. Nothing that it tells is used for anything.
#[tokio::test(start_paused = true)]
async fn a_comparison_of_the_keys_tells_how_much_they_differ() {
    use crate::control::{ClearEnd, PadDiff, PartDiff};
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    named_operators(&phone);
    phone.state().list_faults.clear();
    let timed = calls.time();
    let same = PadDiff::default();
    let faint = |max| PartDiff {
        max,
        faint: 1,
        strong: 0,
    };
    // One pixel of the pad, and it is on none of the keys.
    let by = |max| PadDiff {
        between: faint(max),
        ..same
    };
    let plain = phone.state().keypad.unwrap();
    for more in [0, 0, 16] {
        phone.state().keypad = Some(plain + more);
        calls.clear();
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11, "{more}");
        // The answer came before anything was counted.
        assert_eq!(calls.skips().pad_saved, None);
        timed.measure();
        let saved = calls.skips().pad_saved;
        assert_eq!(saved.is_some(), more > 0, "{saved:?}");
        if let Some(saved) = saved {
            assert_eq!((saved.first, saved.last), (Some(by(16)), Some(by(16))));
            assert_eq!((saved.between, saved.fades), (Some(same), Some(false)));
            assert_eq!(saved.later_match, Some(false));
        }
        // A key is still lit when the result is looked for.
        phone.state().keypad = Some(plain + more + 20);
        let device = phone.clone();
        tokio::spawn(async move {
            sleep(600 * MS).await;
            device.state().keypad = Some(plain + more);
        });
        let how = read_result(&phone, &control, &calls, true).await;
        timed.measure();
        let settle = calls.skips().pad_settle.unwrap();
        assert_eq!((settle.first, settle.last), (Some(by(20)), Some(same)));
        assert_eq!(settle.fades, Some(true));
        assert!(
            (200..800).contains(&settle.waited_ms.unwrap()),
            "{settle:?}"
        );
        calls.clear();
        phone.during_input(draws(&phone, 20));
        let done = clear_once(&control, how).await;
        assert_eq!(done.outcome, Outcome::Sent);
        timed.measure();
        let clear = calls.skips().pad_clear.unwrap();
        assert_eq!(clear.end, Some(ClearEnd::Differs), "{clear:?}");
        assert!(clear.app_ms.is_some() && clear.waited_ms.is_some());
        phone.state().display_pixel = 0;
        phone.show(Front::Home);
        sleep(Duration::from_secs(5)).await;
    }
    // On two keys, faintly on one of them, and below the last one.
    phone.state().pixels = vec![(25, 12, 40), (31, 4, 200), (62, 12, 3)];
    calls.clear();
    let report = control.taps_with_result(open_sum()).await;
    assert_eq!(report.done.len(), 11);
    timed.measure();
    let parts = PadDiff {
        keys: 2,
        strong_keys: 1,
        on_keys: PartDiff {
            max: 200,
            faint: 1,
            strong: 1,
        },
        below: faint(3),
        ..same
    };
    assert_eq!(calls.skips().pad_saved.unwrap().first, Some(parts));
    // The wait after a Clear that was read anew ends when the screen is
    // still, or with the time.
    for (ms, end) in [(300, ClearEnd::Differs), (3000, ClearEnd::Moving)] {
        let (phone, control, calls, read, _store) = given(Given::WithoutKeys).await;
        let timed = calls.time();
        // New pictures go on coming.
        phone.state().stationary = false;
        phone.during_input(draws(&phone, ms));
        let done = clear_once(&control, read).await;
        assert_eq!(done.outcome, Outcome::Sent);
        timed.measure();
        let clear = calls.skips().pad_clear.unwrap();
        assert_eq!(clear.end, Some(end), "{clear:?}");
        assert_eq!(clear.still_ms.is_some(), ms == 300, "{clear:?}");
        assert!(clear.moved_ms.is_some_and(|ms| ms > 0), "{clear:?}");
        assert!(clear.waited_ms.unwrap() <= 1500, "{clear:?}");
    }
}

/// The same on pictures as large as those of an iPhone, with something in every
/// sample. Only what changed since the keys were saved is told.
#[tokio::test(start_paused = true)]
async fn only_what_changed_since_the_keys_were_saved_is_told() {
    use crate::control::{PadDiff, PartDiff};
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    let mut picture = (*toolbar_pad(&phone, false, false)).clone();
    for plane in &mut picture.planes {
        for row in 0..plane.height {
            for (i, sample) in plane.row_mut(row).iter_mut().enumerate() {
                *sample = (1 + (row * 31 + i * 7) % 250) as u16;
            }
        }
    }
    let first_key = |phone: &Fake| {
        let state = phone.state();
        let keys = state.tree.as_ref().unwrap().elements.iter();
        let tops = keys.filter(|e| e.name.as_deref() != Some("History"));
        let tops = tops.filter_map(|e| Some(e.frame?[1])).filter(|y| *y > 400.);
        tops.fold(f64::INFINITY, f64::min)
    };
    let timed = calls.time();
    let mut told = vec![];
    for changed in [false, true, true] {
        if changed {
            // One sample of color in the last row of the picture.
            let sample = &mut picture.planes[2].row_mut(1407)[600];
            *sample = sample.abs_diff(3);
        }
        phone.state().burst = Some(Ok(toolbar_frame(Arc::new(picture.clone()))));
        calls.clear();
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11, "{:?}", report.stopped);
        timed.measure();
        let saved = calls.skips().pad_saved;
        assert_eq!(saved.is_some(), changed, "{saved:?}");
        told.extend(saved.map(|saved| saved.first.unwrap()));
        phone.show(Front::Home);
        sleep(Duration::from_secs(5)).await;
    }
    // The first key begins in the middle of a sample of color.
    let top = (first_key(&phone) / 926. * 2816.) as usize;
    assert_eq!(top % 2, 1, "{top}");
    let one = PadDiff {
        between: PartDiff {
            max: 3,
            faint: 1,
            strong: 0,
        },
        ..PadDiff::default()
    };
    assert_eq!(told, [one, one]);
}

/// A request that is cut off while it counts leaves nothing to a later one, and
/// takes nothing from it.
#[tokio::test]
async fn numbers_of_a_request_that_was_cut_off_reach_no_later_one() {
    use crate::control::{CalculatorSkip, PadKind, PadTrace};
    for is_timed in [false, true] {
        let calls = Calls::default();
        let device = Measured::new(Fake::default(), calls.clone());
        let look = |ms, wait: Option<std::sync::mpsc::Receiver<()>>| {
            let measure = Box::new(move || {
                wait.map(|wait| wait.recv());
                PadTrace {
                    waited_ms: Some(ms),
                    ..PadTrace::default()
                }
            });
            device.calculator_skip(CalculatorSkip::PadLook(PadKind::Clear, measure));
        };
        let timed = calls.time();
        let (go, wait) = std::sync::mpsc::channel();
        look(1, Some(wait));
        let counting = timed.end().unwrap();
        let count = tokio::task::spawn_blocking(move || counting.count());
        // Nobody waits for that any more when the next one begins.
        calls.clear();
        let next = is_timed.then(|| calls.time());
        assert_eq!(device.is_timed(), is_timed);
        look(2, None);
        go.send(()).unwrap();
        count.await.unwrap();
        assert_eq!(device.is_timed(), is_timed);
        assert_eq!(calls.skips().pad_clear, None);
        let mut skips = *calls.skips();
        let counting = next.and_then(|next| next.end());
        skips.count(counting.map(|c| c.count()).unwrap_or_default());
        let waited = skips.pad_clear.and_then(|clear| clear.waited_ms);
        assert_eq!(waited, is_timed.then_some(2));
    }
}

/// Without `--timing`, no picture is kept to be counted, also not for a later
/// command that has it. The taps are the same.
#[tokio::test(start_paused = true)]
async fn keys_are_only_compared_for_a_command_with_timing() {
    let store = temporary();
    let (phone, control, calls) = setup(store.dir());
    dual_trait_pad(&phone);
    phone.state().list_faults.clear();
    let mut all = vec![];
    for (keypad, is_timed) in [(0, false), (0, false), (16, false), (32, true), (48, true)] {
        phone.state().keypad = Some(keypad);
        phone.state().actions.clear();
        calls.clear();
        let timed = is_timed.then(|| calls.time());
        let report = control.taps_with_result(open_sum()).await;
        assert_eq!(report.done.len(), 11, "{keypad}");
        let how = read_result(&phone, &control, &calls, true).await;
        let done = clear_once(&control, how).await;
        assert_eq!(done.outcome, Outcome::Sent);
        let counting = timed.unwrap_or_else(|| calls.time()).end();
        assert_eq!(counting.is_some(), is_timed, "{keypad}");
        let mut skips = *calls.skips();
        skips.count(counting.map(|c| c.count()).unwrap_or_default());
        let looks = [skips.pad_settle, skips.pad_clear];
        assert!(looks.iter().all(|look| look.is_some() == is_timed));
        // The saved keys need a picture from a command with it.
        let first = skips.pad_saved.map(|saved| saved.first.is_some());
        assert_eq!(first, is_timed.then_some(keypad == 48), "{skips:?}");
        all.push(phone.actions());
        phone.show(Front::Home);
        sleep(Duration::from_secs(5)).await;
    }
    assert!(all.iter().all(|actions| *actions == all[1]), "{all:?}");
}

/// The command line gets the numbers with the answer to everything else, as a step
/// of their own after all others. Only the command that asked for them has them.
#[tokio::test(start_paused = true)]
async fn the_time_to_compare_keys_is_a_step_of_its_own() {
    use crate::cli::{
        answer::{Press, Request, Wait},
        rules::Rules,
        session::Session,
    };
    let store = temporary();
    let (phone, _control, _calls) = setup(store.dir());
    dual_trait_pad(&phone);
    phone.state().list_faults.clear();
    phone.show(Front::App(CALCULATOR.into()));
    let rules = Rules::in_folder(store.dir().to_owned());
    let mut session = Session::start(phone.clone(), Limits::default(), rules);
    let tap = Request::TapNamed {
        named: Named::only("5".into(), None),
        press: Press::Once,
        wait: Wait::Seen,
        show: false,
    };
    for is_timed in [false, true, false] {
        session.time(is_timed);
        let answer = session.handle(&tap, &|_| {}).await;
        assert_eq!(answer.outcome, crate::cli::answer::Ending::Sent);
        assert_eq!(answer.skips.pad_clear.is_some(), is_timed);
        let steps: Vec<_> = answer.timing.iter().map(|step| &*step.step).collect();
        let counted = steps.iter().position(|step| *step == "diagnostics");
        assert_eq!(counted, is_timed.then(|| steps.len() - 1), "{steps:?}");
    }
}

/// What the listener said before permission leads to a new reading, as the same
/// does after it. Then only that reading counts, and what it shows is checked
/// like for any other.
#[test]
fn a_clear_goes_by_the_new_reading_whenever_it_was_read_again() {
    let looks = looks_that_read_again();
    for (scene, expected) in [
        ("same", true),
        ("place", true),
        ("kind", false),
        ("name", false),
        // The same key, but as this makes it unusual, it is read twice.
        ("value", true),
        ("number", false),
        ("window", false),
    ] {
        for &(look, before) in &looks {
            let (down, reads) = paused(read_again_at_look(look, scene, None)).unwrap();
            let at = |x: f64| format!("down {:.3} {:.3}", x / 428., 160. / 926.);
            let place = at(if scene == "place" { 152. } else { 140. });
            let tag = format!("{scene} look {look} before {before}");
            assert_eq!(down, expected.then_some(place), "{tag}");
            if expected {
                assert_eq!(reads, 1 + usize::from(scene == "value"), "{tag}");
            }
        }
    }
}

/// The same for what comes at any time after that, up to the finger. Each of these
/// takes a while, so they run side by side.
mod a_clear_that_was_read_again_counts_all_that_comes_then {
    use super::counts_all_that_comes_then as counts;

    #[test]
    fn touch() {
        counts("touch");
    }

    #[test]
    fn app() {
        counts("app");
    }

    #[test]
    fn home() {
        counts("home");
    }

    #[test]
    fn lock() {
        counts("lock");
    }

    #[test]
    fn protected() {
        counts("protected");
    }

    #[test]
    fn picture() {
        counts("picture");
    }

    #[test]
    fn number_and_picture() {
        counts("number and picture");
    }
}

fn counts_all_that_comes_then(scene: &'static str) {
    let looks = looks_that_read_again();
    // Two of each way, and every 25 ms between all four.
    let of = |way| looks.iter().filter(move |(_, before)| *before == way);
    let looks = of(true).take(2).chain(of(false).take(2));
    let mut came = [0, 0];
    for (&(look, before), first) in looks.zip([0, 25, 50, 75]) {
        for after in (first..1500).step_by(100) {
            let run = read_again_at_look(look, scene, Some(after));
            if let Some((down, _)) = paused(run) {
                came[usize::from(before)] += 1;
                assert_eq!(down, None, "{scene} look {look} {before} after {after}");
            }
        }
    }
    assert!(came.iter().all(|came| *came > 5), "{scene}: {came:?}");
}

/// Where a gap makes it read everything once more, and whether the keys that came
/// with the result were given up before permission.
fn looks_that_read_again() -> Vec<(usize, bool)> {
    let looks = (1..=40).filter_map(|look| {
        let (_, calls) = paused(gap_at_look(look, |_| {}));
        let skips = *calls.skips();
        let before = skips.map.is_some_and(|map| map.unused.is_some());
        (skips.read_again == Some(true)).then_some((look, before))
    });
    let looks: Vec<_> = looks.collect();
    for way in [false, true] {
        assert!(looks.iter().filter(|(_, before)| *before == way).count() > 1);
    }
    looks
}

/// `then` comes with the gap.
async fn gap_at_look(look: usize, then: impl FnOnce(&Fake) + Send + 'static) -> (Fake, Calls) {
    let (phone, control, calls, read, _store) = given(Given::WithKeys).await;
    tells_number(&phone, SHOWN);
    let device = phone.clone();
    phone.at_look(look, move || {
        let log = device.state().log.clone();
        log.misses_a_beat();
        log.record(&Front::App(CALCULATOR.into()));
        log.reconciled();
        then(&device);
    });
    let _ = clear_once(&control, read).await;
    (phone, calls)
}

/// Where the finger went, and how many readings came before. `None` if something
/// came `after` so many ms, and the finger was down by then.
async fn read_again_at_look(
    look: usize,
    scene: &'static str,
    after: Option<u64>,
) -> Option<(Option<String>, usize)> {
    let is_down = |action: &String| action.starts_with("down");
    let came_first = Arc::new(Mutex::new(after.is_none()));
    let first = came_first.clone();
    let (phone, calls) = gap_at_look(look, move |phone| {
        let Some(after) = after else {
            return changes_scene(phone, scene);
        };
        let phone = phone.clone();
        tokio::spawn(async move {
            sleep(Duration::from_millis(after)).await;
            *first.lock().unwrap() = !phone.actions().iter().any(is_down);
            changes_scene(&phone, scene);
        });
    })
    .await;
    let came_first = *came_first.lock().unwrap();
    let downs: Vec<_> = phone.actions().into_iter().filter(is_down).collect();
    assert!(downs.len() < 2, "{scene} {look} {after:?}");
    came_first.then(|| (downs.into_iter().next(), calls.begun("read elements")))
}

/// Nothing tells of it, and the picture stays as it was, unless it is said so.
fn changes_scene(phone: &Fake, scene: &str) {
    if matches!(scene, "touch" | "app" | "home" | "lock" | "protected") {
        return tells(phone, scene);
    }
    let mut state = phone.state();
    let elements = &mut state.tree.as_mut().unwrap().elements;
    let clear = elements
        .iter()
        .position(|e| e.name.as_deref() == Some(CLEAR));
    let clear = clear.unwrap();
    match scene {
        "place" => {
            for element in elements.iter_mut() {
                element.frame.as_mut().unwrap()[0] += 12.;
            }
        }
        "kind" => elements[clear].traits = Some(1 << 6),
        "name" => elements[clear].name = Some("Send payment".into()),
        "value" => elements[clear].value = Some("1".into()),
        "number" => {
            elements.last_mut().unwrap().identifier = Some("StandardInputView;value:7".into());
        }
        "window" => elements.push(RawElement {
            name: Some("Allow".into()),
            traits: Some(1),
            frame: Some([40., 90., 340., 300.]),
            ..RawElement::default()
        }),
        "picture" => state.keypad = Some(222),
        "number and picture" => {
            elements.last_mut().unwrap().identifier = Some("StandardInputView;value:7".into());
            state.display_pixel = 222;
        }
        _ => {}
    }
}

/// What a finger did shows after a moment, and the screen moves for so long.
fn draws(phone: &Fake, ms: u32) -> impl FnOnce() + Send + 'static {
    let phone = phone.clone();
    move || {
        tokio::spawn(async move {
            sleep(120 * MS).await;
            phone.state().display_pixel = 255;
            moves(&phone, false);
            sleep(ms * MS).await;
            moves(&phone, true);
        });
    }
}
