//! `--plain`, as a real program with a pretend iPhone.

mod common;

use std::time::Duration;

use common::{APP, Fake, Folder, keep, ohand, run, text};

/// Whether something on a line stands in a column.
fn has_columns(said: &str) -> bool {
    said.lines().any(|line| line.trim().contains("  "))
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_output_has_no_columns() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, Duration::from_secs(600)).await;
    run(&folder, &["alias", "add", "diary", APP]).await;
    run(&folder, &["screen", "--image", "-"]).await;
    for args in [
        &["alias", "list"][..],
        &["preset", "list"],
        &["history"],
        &["devices"],
        &["apps"],
        &["help"],
        &["help", "agent"],
        &["help", "results"],
        &["help", "run"],
        &["run", "--help"],
        &["--help"],
    ] {
        let usual = text(&run(&folder, args).await.stdout);
        assert!(has_columns(&usual), "{args:?}: {usual}");
        let after = [args, &["--plain"]].concat();
        let said = text(&run(&folder, &after).await.stdout);
        // One app has two spaces in its own name.
        let said = said.replace("Odd ok  app", "Odd ok app");
        assert!(!said.is_empty() && !has_columns(&said), "{args:?}: {said}");
        let mut command = ohand(&folder);
        let always = command.env("OHAND_PLAIN", "1").args(args).output();
        let always = text(&always.unwrap().stdout).replace("Odd ok  app", "Odd ok app");
        assert!(!has_columns(&always), "{args:?}: {always}");
    }
    let list = text(&run(&folder, &["--plain", "alias", "list"]).await.stdout);
    assert!(list.contains(&format!("diary, app, {APP}\n")), "{list}");
    let home = text(&run(&folder, &["home", "--plain"]).await.stdout);
    assert!(home.starts_with("sent, ") && !has_columns(&home), "{home}");
    let timing = run(&folder, &["screen", "--image", "-", "--timing", "--plain"]).await;
    let timing = text(&timing.stderr);
    assert!(timing.contains(" ms, total"), "{timing}");
    assert!(!has_columns(&timing), "{timing}");
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_changes_nothing_for_programs_and_no_text_that_is_typed() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, Duration::from_secs(600)).await;
    let apps = run(&folder, &["apps", "--json"]).await.stdout;
    let plain = run(&folder, &["apps", "--json", "--plain"]).await.stdout;
    let without_times = |said: &[u8]| {
        let mut answer: serde_json::Value = serde_json::from_slice(said).unwrap();
        for times in ["timing", "calls"] {
            answer.as_object_mut().unwrap().remove(times);
        }
        answer
    };
    assert_eq!(without_times(&apps), without_times(&plain));
    // After `--`, it is a word like any other.
    let help = text(
        &run(&folder, &["alias", "list", "--", "--plain"])
            .await
            .stderr,
    );
    assert!(help.contains("unexpected argument"), "{help}");
}
