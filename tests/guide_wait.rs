//! Guided switch waits with the CLI and a pretend iPhone.
mod common;
mod guide_cases;
use common::{Fake, Folder, keep, run};
use guide_cases::shown;
use orchardhand::{control::Front, serve::state::SETTINGS};
use std::time::{Duration, Instant};
use tokio::time::sleep;
const LONG: Duration = Duration::from_secs(600);
use guide_cases::{end, ended};
use tokio::time::timeout;
async fn check(case: &str) {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    folder.guide(SETTINGS);
    std::fs::write(folder.0.join("labs.json"), r#"["focus"]"#).unwrap();
    phone.at().front = Front::Home;
    phone.at().tree = Some(shown(case == "initial", true));
    assert!(run(&folder, &["open", SETTINGS]).await.status.success());
    phone.at().launched.clear();
    let focus = run(&folder, &["focus", "--name", "Wi-Fi", "--json"]).await;
    assert_eq!(end(&focus), ended("sent", "", 0));
    assert_eq!(phone.at().focused, [vec![1; 20]]);
    assert_eq!(
        phone.at().tree.as_ref().unwrap().elements[0]
            .value
            .as_deref(),
        Some(if case == "initial" { "1" } else { "0" })
    );
    let baseline = phone.at().trees;
    if case == "early" {
        phone.at().tree = Some(shown(true, true));
    }
    if case == "gap_replace" {
        phone.at().tree = Some(shown(false, false));
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    phone.at().after_tree = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let limit = if case == "late" { "4" } else { "10" };
    let args = [
        "wait",
        "--guide",
        "--name",
        "Wi-Fi",
        "--value",
        "on",
        "--json",
        "--timeout",
        limit,
    ];
    let start = Instant::now();
    let alter = async {
        timeout(Duration::from_secs(5), rx).await.unwrap().unwrap();
        // The fake holds its mutex until after it clones the tree for this reply.
        let first = Instant::now();
        if case == "late" {
            phone.at().tree_time = Duration::from_millis(2400);
        }
        if case == "revoke" {
            folder.protect(false, &[SETTINGS]);
        }
        if case == "take" {
            folder.rules(true);
        }
        if !matches!(case, "early" | "initial" | "take" | "revoke") {
            phone.at().tree = Some(shown(true, !matches!(case, "replace" | "gap_replace")));
        }
        first
    };
    let (result, first) = tokio::join!(run(&folder, &args), alter);
    let elapsed = start.elapsed().as_millis();
    let gap = first.elapsed().as_millis();
    let expected = match case {
        "initial" | "early" => ended("already", "", 5),
        "after" | "gap_replace" => ended("changed", "", 0),
        "replace" => ended("left", "not_found", 4),
        "revoke" => ended("stopped", "protected", 1),
        "take" => ended("stopped", "taken_over", 1),
        "late" => ended("timed_out", "timeout", 6),
        _ => unreachable!(),
    };
    let got = end(&result);
    assert_eq!(got, expected, "{case}");
    assert!(!String::from_utf8_lossy(&result.stdout).contains("Wi-Fi"));
    sleep(Duration::from_millis(if case == "late" {
        1800
    } else {
        250
    }))
    .await;
    let state = phone.at();
    assert!(
        state.touches.is_empty()
            && state.keys == 0
            && state.buttons.is_empty()
            && state.launched.is_empty()
            && state.captures == 0
    );
    assert_eq!(state.focused, [vec![1; 20]]);
    assert_eq!(
        state.trees - baseline,
        if matches!(case, "after" | "gap_replace" | "replace" | "late") {
            2
        } else {
            1
        }
    );
    println!(
        "JOIN {case} {:?} reads={} elapsed_ms={elapsed} after_first_ms={gap} focus=1 other=0",
        got,
        state.trees - baseline
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn timing() {
    for c in ["early", "initial", "after", "late"] {
        check(c).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn continuity() {
    for c in ["replace", "gap_replace", "revoke", "take"] {
        check(c).await;
    }
}
