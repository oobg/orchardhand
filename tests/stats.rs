//! `ohand stats` and `ohand forget` as real programs, with a pretend iPhone.

#[macro_use]
mod common;

use std::time::Duration;

use common::{APP, BANK, Fake, Folder, keep, run, text};
use orchardhand::control::Front;
use serde_json::Value;
use tokio::time::{sleep, timeout};

const LONG: Duration = Duration::from_secs(600);
const LOOK: [&str; 3] = ["screen", "--image", "-"];
const TAP: [&str; 3] = ["tap", "0.4321", "0.5"];

async fn stats(folder: &Folder) -> Value {
    let out = run(folder, &["stats", "--json"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

/// They are written after the command has ended.
async fn until(folder: &Folder, is_there: impl Fn(&Value) -> bool) -> Value {
    let waiting = async {
        loop {
            let now = stats(folder).await;
            if is_there(&now) {
                return now;
            }
            sleep(Duration::from_millis(20)).await;
        }
    };
    let found = timeout(Duration::from_secs(10), waiting).await;
    found.expect("nothing was measured")
}

#[tokio::test(flavor = "multi_thread")]
async fn learns_from_what_worked_and_stores_nothing_private() {
    let (phone, folder) = (Fake::new(), Folder::new());
    folder.protect(false, &[BANK]);
    phone.at().front = Front::Home;
    let _keeping = keep(&folder, &phone, LONG).await;
    let empty = run(&folder, &["stats"]).await;
    assert!(text(&empty.stderr).contains("Nothing was measured yet"));

    run(&folder, &["alias", "add", "diary", APP]).await;
    assert!(run(&folder, &["open", "diary"]).await.status.success());
    run(&folder, &LOOK).await;
    assert!(run(&folder, &TAP).await.status.success());
    let known = until(&folder, |all| {
        let kinds = ["open", "change", "still"];
        kinds.iter().all(|kind| !all[0][kind].is_null())
    })
    .await;
    let app = &known[0];
    assert_eq!(
        (&app["app"], &app["open"]["count"]),
        (&APP.into(), &1.into())
    );
    for kind in ["change", "still"] {
        let ms = app[kind]["median_ms"].as_f64().unwrap();
        assert!((100.0..5000.0).contains(&ms), "{known}");
    }
    let captures = phone.at().captures;
    let touches = phone.at().touches.len();

    // It is in front already, the tap changes nothing, and the bank is protected.
    phone.at().reacts = false;
    for args in [
        &["open", APP][..],
        &LOOK[..],
        &TAP[..],
        &LOOK[..],
        &["type", "hunter2", "--keyboard", "english"],
        &["open", BANK],
    ] {
        run(&folder, args).await;
    }
    sleep(Duration::from_millis(300)).await;
    assert_eq!(stats(&folder).await, known);
    assert_eq!(phone.at().captures, captures + 2, "nothing more was asked");
    assert_eq!(phone.at().touches.len(), touches + 2);
    let file = std::fs::read_to_string(folder.0.join("times.json")).unwrap();
    for secret in [
        "hunter2", "diary", "4321", "100.64", BANK, "Notes", "pairing",
    ] {
        assert!(!file.contains(secret), "{secret}: {file}");
    }
    let shown = text(&run(&folder, &["stats"]).await.stdout);
    assert!(
        shown.contains("com.example.notes  opens after: "),
        "{shown}"
    );
    assert_eq!(shown.lines().count(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_before_the_lift_and_a_failed_open_teach_nothing() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    run(&folder, &LOOK).await;
    phone.at().reacts = false;
    let hold = ["tap", "0.5", "0.5", "--hold", "1", "--json"];
    let pressed = async {
        wait_while!(!phone.is_held());
        sleep(Duration::from_millis(300)).await;
        phone.at().stops_moving();
    };
    let (held, ()) = tokio::join!(run(&folder, &hold), pressed);
    let held: Value = serde_json::from_slice(&held.stdout).unwrap();
    assert_eq!(held["state"], "seen", "{held}");

    // The owner opens it by hand, right after the iPhone did not do it.
    phone.at().front = Front::Home;
    run(&folder, &LOOK).await;
    phone.at().refuses = true;
    assert!(!run(&folder, &["open", APP]).await.status.success());
    phone.at().front = Front::App(APP.into());
    run(&folder, &LOOK).await;
    sleep(Duration::from_millis(300)).await;
    assert_eq!(stats(&folder).await, serde_json::json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_can_be_deleted_and_turned_off() {
    let (phone, folder) = (Fake::new(), Folder::new());
    phone.at().front = Front::Home;
    let _keeping = keep(&folder, &phone, LONG).await;
    let file = folder.0.join("times.json");
    let open = async || {
        run(&folder, &["home"]).await;
        assert!(run(&folder, &["open", APP]).await.status.success());
    };
    open().await;
    until(&folder, |all| !all[0]["open"].is_null()).await;
    assert!(run(&folder, &["forget"]).await.status.success());
    assert!(!file.exists());

    open().await;
    until(&folder, |all| !all[0]["open"].is_null()).await;
    assert!(run(&folder, &["stats", "off"]).await.status.success());
    open().await;
    sleep(Duration::from_millis(300)).await;
    assert!(!file.exists());
    let off = run(&folder, &["stats"]).await;
    assert!(text(&off.stderr).contains("ohand stats on"));
    assert!(run(&folder, &["stats", "on"]).await.status.success());
    open().await;
    let known = until(&folder, |all| !all[0]["open"].is_null()).await;
    assert_eq!(known[0]["open"]["count"], 1);

    // A folder is not from ohand, so it stays and the old iPhone too.
    let saved = std::fs::read(folder.0.join("iphone.json")).unwrap();
    let measured = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let pairing = folder.0.join("pairing.plist");
    let other = ["use", "100.64.0.1", "--pairing-file"];
    let other = [&other[..], &[pairing.to_str().unwrap()]].concat();
    for args in [&other[..], &["forget"], &["stats", "off"]] {
        let failed = run(&folder, args).await;
        let why = text(&failed.stderr);
        assert!(!failed.status.success(), "{args:?}");
        assert!(why.contains("times.json: it is a folder"), "{why}");
    }
    assert!(run(&folder, &["stats", "on"]).await.status.success());
    assert_eq!(std::fs::read(folder.0.join("iphone.json")).unwrap(), saved);
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, measured).unwrap();

    // The times of one iPhone say nothing about another one.
    assert!(run(&folder, &other).await.status.success());
    assert!(!file.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_with_a_name_is_compared_with_its_first_times() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let steps = folder.0.join("steps.txt");
    std::fs::write(&steps, "home\nwait 0.3\n").unwrap();
    let steps = steps.to_str().unwrap();
    let named = ["run", steps, "--name", "Morning"];
    for count in 1..=6 {
        assert!(run(&folder, &named).await.status.success());
        let all = stats(&folder).await;
        let task = all.as_array().unwrap().last().unwrap();
        assert_eq!(
            (&task["task"], &task["kind"]),
            (&"morning".into(), &"run".into())
        );
        assert_eq!(task["count"], count);
        assert_eq!(task["first_ms"].is_null(), count < 6, "{task}");
        assert!(
            (300..5000).contains(&task["now_ms"].as_u64().unwrap()),
            "{task}"
        );
    }
    // Without a name, and when it did not work, nothing is added.
    assert!(run(&folder, &["run", steps]).await.status.success());
    phone.at().front = Front::Locked;
    assert!(!run(&folder, &named).await.status.success());
    let file = folder.0.join("task-times.json");
    let kept = std::fs::read_to_string(&file).unwrap();
    assert_eq!(stats(&folder).await[0]["count"], 6, "{kept}");
    let saved: serde_json::Value = serde_json::from_str(&kept).unwrap();
    let task = saved["tasks"][0].as_object().unwrap();
    let keys: Vec<_> = task.keys().map(String::as_str).collect();
    let known = ["count", "first_ms", "kind", "last_ms", "name", "steps"];
    assert!(
        keys.len() == 6 && known.iter().all(|key| keys.contains(key)),
        "{kept}"
    );
    assert!(task["steps"].is_null(), "{kept}");
    for secret in ["home", "steps.txt", "100.64"] {
        assert!(!kept.contains(secret), "{kept}");
    }
    assert!(run(&folder, &["history", "off"]).await.status.success());
    assert!(!file.exists());
}
