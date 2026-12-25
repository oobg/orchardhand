//! `ohand run --name` as a real program, with a pretend iPhone.

#[macro_use]
mod common;

use std::time::Duration;

use common::{Fake, Folder, keep, ohand, run, text};
use orchardhand::cli::runs::{self, State};

const LONG: Duration = Duration::from_secs(600);

fn code(output: &std::process::Output) -> String {
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    answer["reason"]["code"].as_str().unwrap().into()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_with_a_name_runs_once() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let steps = folder.0.join("steps.txt");
    std::fs::write(&steps, "home\nwait 2\n").unwrap();
    let steps = steps.to_str().unwrap();
    let morning = ["run", steps, "--name", "morning", "--json"];
    let daily = [&morning[..], &["--once-per", "12h"]].concat();
    let presses = || phone.at().buttons.iter().filter(|(_, down)| *down).count();
    assert!(text(&run(&folder, &["runs"]).await.stdout).contains("No runs yet"));

    let first = async {
        let done = run(&folder, &daily).await;
        assert_eq!(done.status.code(), Some(0), "{}", text(&done.stdout));
    };
    let second = async {
        let is_running = || {
            let all = runs::list(&folder.0).unwrap();
            all.first().is_some_and(|run| run.state == State::Running)
        };
        wait_while!(!is_running());
        let refused = run(&folder, &morning).await;
        assert_eq!(refused.status.code(), Some(3));
        assert_eq!(code(&refused), "already_running");
        let list = text(&run(&folder, &["runs"]).await.stdout);
        assert!(list.starts_with("morning  running  began"), "{list}");
    };
    tokio::join!(first, second);
    assert_eq!(presses(), 1);

    let again = run(&folder, &daily).await;
    assert_eq!((again.status.code(), presses()), (Some(3), 1));
    assert_eq!(code(&again), "already_done");
    let list = run(&folder, &["runs", "--json"]).await;
    let list: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    assert_eq!(
        (&list[0]["name"], &list[0]["state"]),
        (&"morning".into(), &"sent".into())
    );

    let alone = run(&folder, &["run", steps, "--once-per", "12h"]).await;
    assert_eq!(alone.status.code(), Some(2), "it needs a name");
}

/// Whoever starts it again by the clock must not repeat what may have been done.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_was_killed_is_not_repeated_by_itself() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let steps = folder.0.join("steps.txt");
    std::fs::write(&steps, "home\nwait 9\n").unwrap();
    let steps = steps.to_str().unwrap();
    let daily = [
        "run",
        steps,
        "--name",
        "daily",
        "--once-per",
        "1d",
        "--json",
    ];
    let mut child = ohand(&folder)
        .args(daily)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_while!(phone.at().buttons.is_empty());
    child.kill().unwrap();
    child.wait().unwrap();
    let again = run(&folder, &daily).await;
    assert_eq!(
        (again.status.code(), code(&again)),
        (Some(3), "run_unclear".into())
    );
    let presses = phone.at().buttons.iter().filter(|(_, down)| *down).count();
    assert_eq!(presses, 1);
}

/// No iPhone is saved here, and nobody starts the background process.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_only_waits_needs_no_iphone() {
    let folder = Folder::new();
    let steps = folder.0.join("steps.txt");
    let file = steps.to_str().unwrap();
    std::fs::write(&steps, "wait 0.3\n# more\nwait 0.2\n").unwrap();
    let began = std::time::Instant::now();
    let plain = run(&folder, &["run", file]).await;
    let said = text(&plain.stdout) + &text(&plain.stderr);
    assert_eq!(plain.status.code(), Some(0), "{said}");
    assert!(said.starts_with("ok  steps done: 2"), "{said}");
    assert!(began.elapsed() >= Duration::from_millis(500));

    let named = ["run", file, "--name", "rest", "--once-per", "1h", "--json"];
    assert_eq!(run(&folder, &named).await.status.code(), Some(0));
    assert_eq!(runs::list(&folder.0).unwrap()[0].state, State::Sent);
    assert_eq!(code(&run(&folder, &named).await), "already_done");

    for too_much in ["wait 60\nwait 61\n".to_owned(), "wait 0\n".repeat(21)] {
        std::fs::write(&steps, too_much).unwrap();
        let refused = run(&folder, &["run", file, "--json"]).await;
        assert_eq!(refused.status.code(), Some(3));
        assert_eq!(code(&refused), "invalid");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_only_waits_can_show_the_screen_after_it() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let (steps, picture) = (folder.0.join("steps.txt"), folder.0.join("now.png"));
    std::fs::write(&steps, "wait 0.1\n").unwrap();
    let (steps, image) = (steps.to_str().unwrap(), picture.to_str().unwrap());
    let done = run(&folder, &["run", steps, "--image", image]).await;
    assert_eq!(done.status.code(), Some(0), "{}", text(&done.stdout));
    assert!(picture.exists());
}
