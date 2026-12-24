//! `ohand run --name` as a real program, with a pretend iPhone.

mod common;

use std::time::Duration;

use common::{Fake, Folder, keep, ohand, run, text};
use orchardhand::cli::runs::{self, State};
use tokio::time::sleep;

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
        while !is_running() {
            sleep(Duration::from_millis(10)).await;
        }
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
    while phone.at().buttons.is_empty() {
        sleep(Duration::from_millis(10)).await;
    }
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
