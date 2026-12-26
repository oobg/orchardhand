//! `ohand run --name` as a real program, with a pretend iPhone.

#[macro_use]
mod common;

use std::time::Duration;

use common::{Fake, Folder, keep, ohand, run, text};
use orchardhand::cli::runs::{self, State};
use tokio::sync::oneshot;

const LONG: Duration = Duration::from_secs(600);

fn code(output: &std::process::Output) -> String {
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    answer["reason"]["code"].as_str().unwrap().into()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_with_a_name_runs_once() {
    let (phone, folder) = (Fake::new(), Folder::new());
    // The first run goes on until the others were tried.
    let (tried, all_tried) = oneshot::channel();
    phone.at().waits = Some(("It is held.", all_tried));
    let _keeping = keep(&folder, &phone, LONG).await;
    let steps = folder.0.join("steps.txt");
    std::fs::write(&steps, "home\n").unwrap();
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
        assert_eq!(presses(), 0);
        tried.send(()).unwrap();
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
    // Nobody waits for its end.
    std::fs::write(&steps, "home\nwait 60\n").unwrap();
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

/// Presses Ctrl-C, as in a terminal.
#[cfg(unix)]
fn interrupt(child: &tokio::process::Child) {
    let id = child.id().unwrap().to_string();
    let sent = std::process::Command::new("kill")
        .args(["-INT", &id])
        .status();
    assert!(sent.unwrap().success());
}

/// Nothing was sent, so the next one may run. Once it has begun, nobody can tell.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_is_stopped_before_its_turn_was_not_sent() {
    use tokio::io::{AsyncBufReadExt, BufReader};

    let (phone, folder) = (Fake::new(), Folder::new());
    // The first run goes on until the other one was stopped.
    let (stopped_it, was_stopped) = oneshot::channel();
    phone.at().waits = Some(("It is held.", was_stopped));
    let _keeping = keep(&folder, &phone, LONG).await;
    // Nobody waits for the end of the second one.
    let [first, daily] = ["home\n", "home\nwait 60\n"].map(|text| {
        let file = folder.0.join(format!("{}.txt", text.len()));
        std::fs::write(&file, text).unwrap();
        file.to_str().unwrap().to_owned()
    });
    let start = |args: &[&str]| {
        let mut command = tokio::process::Command::from(ohand(&folder));
        command.args(args).stdin(std::process::Stdio::null());
        command.stdout(std::process::Stdio::piped());
        command.stderr(std::process::Stdio::piped());
        command.kill_on_drop(true).spawn().unwrap()
    };
    let state = |name: &str| {
        let all = runs::list(&folder.0).unwrap();
        all.iter().find(|run| run.name == name).map(|run| run.state)
    };
    let daily = [
        "run",
        &daily,
        "--name",
        "daily",
        "--once-per",
        "1d",
        "--json",
    ];

    let presses = || phone.at().buttons.iter().filter(|(_, down)| *down).count();

    let holds = start(&["run", &first, "--name", "first"]);
    wait_while!(state("first") != Some(State::Running));
    let mut waits = start(&daily);
    // The background process has it, and tells why it has no turn yet.
    let mut said = BufReader::new(waits.stderr.take().unwrap()).lines();
    let mut told = said.next_line().await.unwrap().expect("it says something");
    while !told.contains("This command waits") {
        told = said.next_line().await.unwrap().expect("it says more");
    }
    assert_eq!(state("daily"), Some(State::Queued));
    interrupt(&waits);
    let stopped = waits.wait_with_output().await.unwrap();
    let answer: serde_json::Value = serde_json::from_slice(&stopped.stdout).unwrap();
    assert_eq!(answer["outcome"], "not_sent", "{answer}");
    assert_eq!(
        (code(&stopped), stopped.status.code()),
        ("stopped".into(), Some(3))
    );
    assert_eq!(state("daily"), Some(State::NotSent));
    assert_eq!(presses(), 0);
    stopped_it.send(()).unwrap();
    let first = holds.wait_with_output().await.unwrap();
    assert_eq!(first.status.code(), Some(0), "{}", text(&first.stderr));
    assert_eq!(presses(), 1);

    let runs = start(&daily);
    wait_while!(presses() == 1);
    interrupt(&runs);
    let stopped = runs.wait_with_output().await.unwrap();
    let answer: serde_json::Value = serde_json::from_slice(&stopped.stdout).unwrap();
    assert_eq!(answer["outcome"], "unknown", "{answer}");
    assert_eq!(state("daily"), Some(State::Unknown));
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
