//! `--plain`, as a real program with a pretend iPhone.

mod common;

use std::time::Duration;

use orchardhand::cli::saved::write_private;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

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
    // A command can finish before its history entry reaches the disk.
    let at = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let entry = serde_json::json!({
        "v": 1, "at": at.format(&Rfc3339).unwrap(), "command": "screen",
        "outcome": "ok", "reason": null, "ms": 1,
    });
    write_private(
        &folder.0.join("history.jsonl"),
        format!("{entry}\n").as_bytes(),
    )
    .unwrap();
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

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn who_listens_gets_no_columns_and_only_in_a_terminal() {
    use common::in_terminal;
    let folder = Folder::new();
    let home = || {
        let mut command = ohand(&folder);
        command.env("LC_ALL", "en_US.UTF-8");
        command
    };
    let shown = |args: &[&str], plain: Option<&str>| {
        let mut command = home();
        command.args(args);
        if let Some(plain) = plain {
            command.env("OHAND_PLAIN", plain);
        }
        in_terminal(command)
    };
    let list = ["alias", "list"];
    let usual = shown(&list, None);
    let piped = text(&run(&folder, &list).await.stdout);
    let json = shown(&["devices", "--json"], None);
    assert!(has_columns(&usual), "{usual}");
    assert!(shown(&["listening"], None).contains("prints as usual"));

    let on = shown(&["listening", "on"], None);
    assert!(on.contains("You listen to the screen."), "{on}");
    assert_eq!(shown(&["listening"], None), on);
    let said = shown(&list, None);
    assert!(!said.is_empty() && !has_columns(&said), "{said}");
    // What was given this time counts more.
    assert_eq!(shown(&list, Some("0")), usual);
    assert_eq!(shown(&list, Some("")), said);
    // Nothing changes for programs, and they are not told.
    assert_eq!(text(&run(&folder, &list).await.stdout), piped);
    assert_eq!(shown(&["devices", "--json"], None), json);
    for args in [&["listening"][..], &["listening", "off"]] {
        let out = run(&folder, args).await;
        assert_eq!((out.status.code(), &out.stdout[..]), (Some(1), &b""[..]));
        let said = text(&out.stderr);
        assert!(said.contains("only the owner"), "{said}");
    }
    let history = run(&folder, &["history", "--json"]).await;
    assert_eq!(text(&history.stdout), "");

    let off = shown(&["listening", "off"], None);
    assert!(off.contains("prints as usual"), "{off}");
    assert_eq!(shown(&list, None), usual);
}
