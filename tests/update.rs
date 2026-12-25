//! What `ohand` says about new versions, as a real program. None of these tests asks
//! GitHub: a debug build does not do that by itself.

mod common;

use std::{fs, time::Duration};

use common::{Fake, Folder, keep, run, text};
use serde_json::Value;

const LONG: Duration = Duration::from_secs(600);
const KNOWN: &str = "newest-version.json";

#[tokio::test(flavor = "multi_thread")]
async fn status_shows_a_newer_version_and_scripts_get_no_notice() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    for (newest, shown) in [("999.0.0", true), ("0.0.1", false), ("999.0.0\n!", false)] {
        let known = serde_json::json!({ "newest": newest }).to_string();
        fs::write(folder.0.join(KNOWN), &known).unwrap();
        let out = run(&folder, &["status", "--json"]).await;
        let status: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(status["new_version"] == newest, shown, "{status}");
        let out = run(&folder, &["status"]).await;
        let said = text(&out.stdout);
        assert_eq!(said.contains("New version: 999.0.0."), shown, "{said}");
        // Nobody at a terminal saw it, so it is not told yet.
        assert_eq!(text(&out.stderr), "");
        assert_eq!(fs::read_to_string(folder.0.join(KNOWN)).unwrap(), known);
    }
    fs::write(folder.0.join(KNOWN), r#"{"newest": "999.0.0"}"#).unwrap();
    assert!(run(&folder, &["update", "off"]).await.status.success());
    let out = run(&folder, &["status", "--json"]).await;
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(status["new_version"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_turns_the_daily_question_off_and_on() {
    let folder = Folder::new();
    let off = folder.0.join("newest-version.off");
    for (action, is_off) in [("off", true), ("off", true), ("on", false), ("on", false)] {
        let out = run(&folder, &["update", action]).await;
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert_eq!(off.exists(), is_off, "{action}");
    }
}
