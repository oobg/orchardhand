//! `ohand history` as a real program, with a pretend iPhone.

mod common;

use std::time::{Duration, Instant};

use common::{APP, BANK, Fake, Folder, PNG, keep, run, text};
use serde_json::Value;

const LONG: Duration = Duration::from_secs(600);
const LOOK: [&str; 3] = ["screen", "--image", "-"];

async fn entries(folder: &Folder) -> Vec<Value> {
    let out = run(folder, &["history", "--json"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let lines = text(&out.stdout);
    lines
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn notes_how_commands_ended_and_nothing_private() {
    let (phone, folder) = (Fake::new(), Folder::new());
    folder.protect(false, &[BANK]);
    let _keeping = keep(&folder, &phone, LONG).await;
    let steps = folder.0.join("steps.txt");
    std::fs::write(&steps, "tap 0.4321 0.5\n").unwrap();
    let steps = steps.to_str().unwrap();
    assert!(
        run(&folder, &["alias", "add", "diary", APP])
            .await
            .status
            .success()
    );
    for args in [
        &["tap", "0.4321", "0.5"][..],
        &["open", "diary"],
        &LOOK[..],
        &["type", "hunter2", "--keyboard", "english"],
        &LOOK[..],
        &["run", steps],
        &["open", BANK],
        &["open", "no such secret"],
        &["apps"],
    ] {
        run(&folder, args).await;
    }
    let noted = entries(&folder).await;
    let short: Vec<_> = noted
        .iter()
        .map(|e| {
            let word = |key: &str| e[key].as_str().unwrap_or("-").to_owned();
            [word("command"), word("outcome"), word("reason")].join(" ")
        })
        .collect();
    assert_eq!(
        short,
        [
            "tap not_sent no_capture",
            "open sent -",
            "screen ok -",
            "type sent not_confirmed",
            "screen ok -",
            "run sent -",
            "open not_sent protected",
            "open not_sent app_not_found",
            "apps ok -",
        ]
    );
    for entry in &noted {
        let mut fields: Vec<_> = entry.as_object().unwrap().keys().collect();
        fields.sort_unstable();
        assert_eq!(fields, ["at", "command", "ms", "outcome", "reason", "v"]);
    }
    let file = std::fs::read_to_string(folder.0.join("history.jsonl")).unwrap();
    let shown = text(&run(&folder, &["history"]).await.stdout);
    assert!(shown.contains("not_sent") && shown.contains(" ms  no_capture"));
    for private in [
        "hunter2",
        "4321",
        "com.",
        "diary",
        "secret",
        "100.64",
        "pairing",
        folder.0.to_str().unwrap(),
    ] {
        assert!(
            !file.contains(private) && !shown.contains(private),
            "{file}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_deletes_it_and_turns_it_off() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let file = folder.0.join("history.jsonl");
    run(&folder, &LOOK).await;
    assert!(run(&folder, &["history", "clear"]).await.status.success());
    assert!(!file.exists());
    run(&folder, &LOOK).await;
    assert!(run(&folder, &["history", "off"]).await.status.success());
    run(&folder, &LOOK).await;
    assert!(!file.exists());
    let off = run(&folder, &["history"]).await;
    assert!(off.stdout.is_empty() && text(&off.stderr).contains("history on"));
    assert!(run(&folder, &["history", "on"]).await.status.success());
    run(&folder, &LOOK).await;
    assert_eq!(entries(&folder).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_history_that_cannot_be_written_changes_nothing_else() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    std::fs::create_dir(folder.0.join("history.jsonl")).unwrap();
    let screen = run(&folder, &["screen", "--image", "-"]).await;
    assert_eq!((screen.status.code(), &screen.stdout[..]), (Some(0), PNG));
    assert!(text(&screen.stderr).contains("may be missing"));
    let tap = run(&folder, &["tap", "0.5", "0.5"]).await;
    assert_eq!((tap.status.code(), phone.taps()), (Some(0), 1));
}

/// Another program holds the lock and never lets go, as when it is suspended.
#[tokio::test(flavor = "multi_thread")]
async fn a_history_that_hangs_does_not_hold_up_a_command() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let timed = async || {
        // The fastest of some, because the computer may be busy.
        let mut best = LONG;
        for _ in 0..5 {
            let began = Instant::now();
            assert!(run(&folder, &LOOK).await.status.success());
            best = best.min(began.elapsed());
        }
        best
    };
    let usual = timed().await;
    let lock = std::fs::File::create(folder.0.join("history.jsonl.lock")).unwrap();
    lock.lock().unwrap();
    let hanging = timed().await;
    eprintln!("usual {usual:?}, hanging {hanging:?}");
    assert!(hanging < usual + Duration::from_millis(500), "{hanging:?}");
}
