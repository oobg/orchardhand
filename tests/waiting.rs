//! `ohand wait --name`: until one element on the screen changes. The commands run as real
//! programs, with a pretend iPhone.

#[macro_use]
mod common;

use std::{
    process::Output,
    time::{Duration, Instant},
};

use common::{APP, BANK, Fake, Folder, keep, run, save};
use orchardhand::{
    cli::keeper,
    control::{
        Front,
        tree::{RawElement, RawTree},
    },
    serve::state::SETTINGS,
};
use serde_json::Value;
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};

const LONG: Duration = Duration::from_secs(600);
const FIELD: u64 = 1 << 18;
/// Protected from the start.
const PASSWORDS: &str = "com.apple.Passwords";

fn screen(name: &str, value: &str, traits: u64) -> RawTree {
    RawTree {
        size: Some((390.0, 844.0)),
        app_name: Some("Notes".into()),
        elements: vec![RawElement {
            name: Some(name.into()),
            value: Some(value.into()),
            frame: Some([20.0, 100.0, 350.0, 40.0]),
            traits: Some(traits),
            ..RawElement::default()
        }],
        has_ended: true,
        ..RawTree::default()
    }
}

fn switch(on: bool) -> RawTree {
    screen("Sync", if on { "1" } else { "0" }, 1 << 53)
}

/// The outcome, the code of the reason and the exit code.
fn end(output: &Output) -> (String, String, i32) {
    let told: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&output.stderr)));
    let text = |part: &Value| part.as_str().unwrap_or_default().to_owned();
    (
        text(&told["outcome"]),
        text(&told["reason"]["code"]),
        output.status.code().unwrap(),
    )
}

fn ended(outcome: &str, code: &str, exit: i32) -> (String, String, i32) {
    (outcome.into(), code.into(), exit)
}

/// Waits, and does this once it has looked for the first time.
async fn wait_and(
    folder: &Folder,
    phone: &Fake,
    args: &[&str],
    then: impl AsyncFnOnce(),
) -> Output {
    let before = phone.at().trees;
    let args = [&["wait", "--timeout", "25", "--json"], args].concat();
    let then = async {
        wait_while!(phone.at().trees == before);
        // The answer still has to get there.
        sleep(Duration::from_millis(300)).await;
        then().await;
    };
    tokio::join!(run(folder, &args), then).0
}

fn sent_nothing(phone: &Fake) -> bool {
    let phone = phone.at();
    phone.touches.is_empty() && phone.keys == 0 && phone.launched.is_empty()
}

#[tokio::test(flavor = "multi_thread")]
async fn it_ends_when_the_element_changes_and_holds_nobody_up() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().tree = Some(switch(false));
    for args in [
        &["--name", "Sync"][..],
        &["--name", "Sync", "--value", "on"],
    ] {
        phone.at().tree = Some(switch(false));
        let out = wait_and(&folder, &phone, args, async || {
            // Another command gets its turn meanwhile.
            assert!(run(&folder, &["apps"]).await.status.success());
            phone.at().tree = Some(switch(true));
        })
        .await;
        assert_eq!(end(&out), ended("changed", "", 0));
        assert!(!String::from_utf8_lossy(&out.stdout).contains("Sync"));
    }
    let already = ["wait", "--name", "Sync", "--value", "on", "--json"];
    assert_eq!(end(&run(&folder, &already).await), ended("already", "", 0));
    let late = ["wait", "--name", "Sync", "--timeout", "1", "--json"];
    assert_eq!(end(&run(&folder, &late).await), ended("timed_out", "", 6));
    assert!(sent_nothing(&phone) && phone.at().buttons.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn it_ends_with_the_reason_when_nobody_may_look_any_more() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().tree = Some(switch(false));
    let sync = ["--name", "Sync"];
    // Also when control is back before the next look.
    let out = wait_and(&folder, &phone, &sync, async || {
        assert!(run(&folder, &["take"]).await.status.success());
        assert!(run(&folder, &["give"]).await.status.success());
        phone.at().tree = Some(switch(true));
    });
    assert_eq!(end(&out.await), ended("stopped", "taken_over", 1));
    assert!(run(&folder, &["take"]).await.status.success());
    let looks = phone.at().trees;
    let out = run(&folder, &["wait", "--name", "Sync", "--json"]).await;
    assert_eq!(end(&out), ended("stopped", "taken_over", 1));
    assert_eq!(phone.at().trees, looks);
    assert!(run(&folder, &["give"]).await.status.success());

    for (front, code) in [
        (Front::App(BANK.into()), "protected"),
        (Front::Locked, "locked"),
    ] {
        phone.at().front = Front::App(APP.into());
        phone.at().tree = Some(switch(false));
        let out = wait_and(&folder, &phone, &sync, async || {
            let mut phone = phone.at();
            phone.front = front;
            phone.tree = Some(switch(true));
        });
        assert_eq!(end(&out.await), ended("stopped", code, 1));
    }
    assert!(sent_nothing(&phone));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_ends_when_the_element_or_its_app_has_left() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    for (front, tree, code) in [
        (APP, screen("Another page", "0", 1 << 53), "not_found"),
        // It has the same name and the wanted value, but it is another one.
        ("com.example.odd", switch(true), "wrong_app"),
    ] {
        phone.at().front = Front::App(APP.into());
        phone.at().tree = Some(switch(false));
        let args = ["--name", "Sync", "--value", "on"];
        let out = wait_and(&folder, &phone, &args, async || {
            let mut phone = phone.at();
            phone.front = Front::App(front.into());
            phone.tree = Some(tree);
        });
        assert_eq!(end(&out.await), ended("left", code, 4));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_hears_whether_a_withheld_value_changes() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let password = |value| screen("Password", value, 1 << 24);
    let withheld = ended("stopped", "withheld", 1);
    for value in ["hunter2", ""] {
        phone.at().tree = Some(password(value));
        let looks = phone.at().trees;
        for args in [&[][..], &["--value", "hunter2"]] {
            let all = [&["wait", "--name", "Password", "--json"], args].concat();
            assert_eq!(end(&run(&folder, &all).await), withheld);
        }
        assert_eq!(phone.at().trees, looks + 2, "it says so after one look");
    }
    // It was an ordinary field at first.
    phone.at().tree = Some(screen("Password", "a", FIELD));
    let looks = phone.at().trees;
    let out = wait_and(&folder, &phone, &["--name", "Password"], async || {
        phone.at().tree = Some(password("hunter2"));
    });
    assert_eq!(end(&out.await), withheld);
    assert!(phone.at().trees > looks);
}

/// The first screen of Settings: a known switch, a known row that opens a screen, and a
/// switch and a row that nobody is told of.
fn settings(airplane: bool, hidden: &str) -> RawTree {
    let row = |name: &str, id: &str, line: u8, value: &str, traits| RawElement {
        name: Some(name.into()),
        value: Some(value.into()),
        identifier: Some(format!("com.apple.settings.{id}")),
        frame: Some([20.0, 100.0 * f64::from(line), 350.0, 50.0]),
        traits: Some(traits),
        ..RawElement::default()
    };
    let airplane = if airplane { "1" } else { "0" };
    RawTree {
        size: Some((390.0, 844.0)),
        app_name: Some("Settings".into()),
        has_ids: true,
        elements: vec![
            row("Flugmodus", "airplaneMode", 1, airplane, 1 | 1 << 53),
            row("Allgemein", "general", 2, "", 1),
            row("Hidden switch", "somethingNew", 3, hidden, 1 | 1 << 53),
            row("Somebody", "primaryAppleAccount", 4, hidden, 1),
        ],
        has_ended: true,
        ..RawTree::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_new_change_advances_a_guided_step() {
    use orchardhand::control::tree::Orientation;
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    folder.guide(SETTINGS);
    let shown = |on| RawTree {
        orientation: Some(Orientation::Portrait),
        ..settings(on, "0")
    };
    phone.at().tree = Some(shown(false));
    phone.at().front = Front::Home;
    assert!(run(&folder, &["open", SETTINGS]).await.status.success());
    phone.at().launched.clear();
    let args = ["--guide", "--name", "Airplane Mode", "--value", "on"];
    let change = async |tree| {
        wait_and(&folder, &phone, &args, async || {
            phone.at().tree = Some(tree);
        })
        .await
    };
    let mut turned = shown(true);
    turned.orientation = Some(Orientation::LandscapeLeft);
    assert_eq!(
        end(&change(turned).await),
        ended("stopped", "screen_changed", 1)
    );
    phone.at().tree = Some(shown(false));
    let mut duplicate = shown(true);
    duplicate.elements.push(duplicate.elements[0].clone());
    assert_eq!(end(&change(duplicate).await), ended("left", "not_found", 4));
    phone.at().tree = Some(shown(false));
    let changed = change(shown(true)).await;
    assert_eq!(end(&changed), ended("changed", "", 0));
    let json: Value = serde_json::from_slice(&changed.stdout).unwrap();
    assert_eq!(json, serde_json::json!({"outcome":"changed","reason":null}));
    let wait = [&["wait", "--json"][..], &args].concat();
    assert_eq!(end(&run(&folder, &wait).await), ended("already", "", 5));
    let ordinary = [&["wait", "--json"][..], &args[1..]].concat();
    assert_eq!(end(&run(&folder, &ordinary).await), ended("already", "", 0));
    folder.protect(false, &[SETTINGS]);
    let before = phone.at().trees;
    assert_eq!(
        end(&run(&folder, &wait).await),
        ended("stopped", "protected", 1)
    );
    assert_eq!(phone.at().trees, before);
    assert!(sent_nothing(&phone));
    let state = phone.at();
    assert!(state.buttons.is_empty() && state.focused.is_empty() && state.captures == 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn in_settings_only_a_known_switch_can_be_waited_for() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    folder.guide(SETTINGS);
    phone.at().tree = Some(settings(false, "0"));
    let open = async || {
        phone.at().front = Front::Home;
        assert!(run(&folder, &["open", SETTINGS]).await.status.success());
        phone.at().launched.clear();
    };
    open().await;

    // What is there and not told gets the same answer as what is not there.
    let wait = async |name: &str, more: &[&str]| {
        let args = [&["wait", "--name", name, "--timeout", "5", "--json"], more].concat();
        let out = run(&folder, &args).await;
        assert!(out.stderr.is_empty());
        (out.stdout, out.status.code())
    };
    let more: [&[&str]; 6] = [
        &[],
        &["--value", "0"],
        &["--value", "off"],
        &["--type", "switch"],
        &["--type", "button"],
        &["--number", "2"],
    ];
    for more in more {
        let nothing = wait("Not there", more).await;
        assert_eq!(nothing.1, Some(1));
        assert!(String::from_utf8_lossy(&nothing.0).contains("not_found"));
        // Also the name on the screen of a known row, and a known row without a switch.
        for name in ["Hidden switch", "Somebody", "Flugmodus", "General"] {
            assert_eq!(wait(name, more).await, nothing, "{name} {more:?}");
        }
    }

    let args = ["--name", "Airplane Mode", "--value", "on"];
    let looks = phone.at().trees;
    let out = wait_and(&folder, &phone, &args, async || {
        // A change that nobody is told of does not end it.
        phone.at().tree = Some(settings(false, "1"));
        wait_while!(phone.at().trees < looks + 2);
        sleep(Duration::from_millis(300)).await;
        phone.at().tree = Some(settings(true, "1"));
    });
    assert_eq!(end(&out.await), ended("changed", "", 0));
    let out = wait_and(&folder, &phone, &["--name", "Airplane Mode"], async || {
        phone.at().tree = Some(settings(true, "0"));
        wait_while!(phone.at().trees < looks + 5);
        phone.at().tree = Some(settings(false, "0"));
    });
    assert_eq!(end(&out.await), ended("changed", "", 0));

    // A protected app comes to the front, even one with the same rows.
    let out = wait_and(&folder, &phone, &args, async || {
        let mut phone = phone.at();
        phone.front = Front::App(PASSWORDS.into());
        phone.tree = Some(settings(true, "0"));
    });
    assert_eq!(end(&out.await), ended("stopped", "protected", 1));
    let there = wait("Airplane Mode", &[]).await;
    assert_eq!(there, wait("Not there", &[]).await);
    assert!(String::from_utf8_lossy(&there.0).contains("protected"));

    // Once the owner closes Settings again, nothing is told of it.
    phone.at().tree = Some(settings(false, "0"));
    open().await;
    let out = wait_and(&folder, &phone, &args, async || {
        folder.protect(false, &[SETTINGS]);
        phone.at().tree = Some(settings(true, "0"));
    });
    assert_eq!(end(&out.await), ended("stopped", "protected", 1));
    assert!(sent_nothing(&phone) && phone.at().captures == 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_is_open_for_agents_after_the_owner_gave_control_back_there() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    folder.guide(SETTINGS);
    phone.at().tree = Some(settings(false, "0"));
    phone.at().front = Front::App(SETTINGS.into());
    let is_read = async || {
        let out = run(&folder, &["screen"]).await;
        let is_read = out.status.success();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).contains("Airplane"),
            is_read
        );
        is_read
    };
    assert!(!is_read().await);
    for command in ["take", "give"] {
        assert!(run(&folder, &[command]).await.status.success(), "{command}");
    }
    timeout(Duration::from_secs(20), async {
        while !is_read().await {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn it_needs_an_event_or_something_on_the_screen() {
    let folder = Folder::new();
    for args in [
        &["wait"][..],
        &["wait", "--value", "on"],
        &["wait", "--guide", "--name", "Sync"],
        &[
            "wait", "--guide", "--name", "Sync", "--value", "on", "--number", "1",
        ],
        &["wait", "control.taken", "--name", "Sync"],
        &["wait", "control.taken", "--value", "on"],
        &["wait", "control.taken", "--number", "2"],
    ] {
        assert_eq!(run(&folder, args).await.status.code(), Some(2), "{args:?}");
    }
}

/// So it need not read the screen to notice that.
#[tokio::test(flavor = "multi_thread")]
async fn whoever_waits_hears_that_the_screen_moved() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let address = save(&folder);
    // The iPhone only tells once it is ready for input.
    let picture = folder.0.join("now.png");
    let screen = ["screen", "--image", picture.to_str().unwrap()];
    assert!(run(&folder, &screen).await.status.success());
    assert!(run(&folder, &["tap", "0.5", "0.5"]).await.status.success());
    let (tell, mut news) = watch::channel(());
    let looks = phone.at().trees;
    let hearing = async {
        let began = Instant::now();
        while timeout(Duration::from_millis(500), news.changed())
            .await
            .is_err()
        {
            assert!(
                began.elapsed() < Duration::from_secs(10),
                "it hears nothing"
            );
            phone.at().stops_moving();
        }
    };
    tokio::select! {
        () = hearing => {}
        () = keeper::follow_moves(&folder.0, &address, tell) => unreachable!(),
    }
    assert_eq!(phone.at().trees, looks);
}
