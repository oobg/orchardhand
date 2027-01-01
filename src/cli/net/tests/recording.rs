//! Recording across a change of control.
use super::*;

// Only the shell should receive the signal, not the keeper or the test runner.
#[cfg(unix)]
#[test]
#[ignore = "run as a child with its own standard input and signal handler"]
fn shell_command() -> ExitCode {
    crate::cli::run(crate::cli::Command::Shell, None)
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn interrupting_a_shell_recording_keeps_the_requests_so_far() {
    use std::process::{Command, Stdio};
    use tokio::io::AsyncWriteExt;

    let setup = Setup::new().await;
    setup.address.save(&setup.dir).unwrap();
    let mut shell = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "cli::net::tests::recording::shell_command",
            "--ignored",
        ])
        .env("OHAND_STATE_DIR", &setup.dir)
        .stdin(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    shell
        .stdin
        .take()
        .unwrap()
        .write_all(b"net listen 3 --seconds 60 --body /home --cookies\n")
        .await
        .unwrap();
    setup.until("page-7 Network.getResponseBody").await;
    let pid = shell.id().unwrap().to_string();
    assert!(
        Command::new("kill")
            .args(["-INT", &pid])
            .status()
            .unwrap()
            .success()
    );
    let status = tokio::time::timeout(Duration::from_secs(10), shell.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(status.success(), "{status}");
    let report = kept(&setup.dir).unwrap();
    assert_eq!(report.ended, network::Ended::Stopped);
    assert_eq!(report.requests.len(), 4);
    assert_eq!(report.cookies.unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn keeper_returns_the_report_when_the_body_is_late() {
    let (services, heard, go_on) = network::tests::recording::late_services();
    let setup = Setup::with(Fake::default(), services, heard).await;
    let listening = setup.listening(1);
    setup.until("page-7 Network.enable").await;
    sleep(Duration::from_millis(4500)).await;
    go_on.notify_one();
    let answer = listening.await.unwrap().unwrap();
    let report: Report = serde_json::from_slice(&answer).unwrap();
    assert_eq!(report.requests.len(), 1);
    assert!(setup.has_heard("_rpc_forwardDidClose:"));
}

#[tokio::test(flavor = "multi_thread")]
async fn protecting_safari_also_forgets_the_report_while_paused() {
    let setup = Setup::new().await;
    for is_taken in [false, true] {
        write(&setup.dir, b"{}", Duration::from_secs(60)).unwrap();
        setup.owner(|state| {
            state.protected.insert("com.apple.MobileSafari".into());
            if is_taken {
                state.take();
            }
        });
        let show = NetAction::Report;
        let done = run(&setup.dir, show, || panic!("must work offline")).await;
        assert_eq!(done.unwrap(), ExitCode::FAILURE);
        assert!(!setup.dir.join(FILE).exists(), "taken: {is_taken}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_connection_failure_retries_the_greeting() {
    for taken in [true, false] {
        let (services, heard, end) = network::tests::recording::disconnect_on_greeting();
        let setup = Setup::with(Fake::default(), services, heard).await;
        let listening = setup.listening(1);
        setup.until("greeting").await;
        if taken {
            setup.owner(|s| {
                s.take();
                s.give();
            });
        }
        end.notify_one();
        let code = listening.await.unwrap().unwrap_err().code;
        let calls = setup.heard.lock().unwrap();
        if taken {
            assert_eq!(code, "taken_over");
            assert_eq!(*calls, ["opening", "greeting"]);
        } else {
            assert_eq!(code, "net_failed");
            assert_eq!(*calls, ["opening", "greeting", "opening", "greeting"]);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_retry_after_a_refused_exchange() {
    use crate::cli::wire::{self, Listener, ToKeeper};
    let setup = Setup::new().await;
    let dir = setup.dir.join("first");
    saved::secure(&dir).unwrap();
    let mut socket = Listener::open(&dir).unwrap();
    let drop_reply = async {
        let mut client = socket.accept().await.unwrap();
        let _ = wire::receive::<ToKeeper>(&mut client).await.unwrap();
        let mut state = State::default();
        state.protected.insert(network::SAFARI.into());
        fs::write(dir.join("state.json"), serde_json::to_vec(&state).unwrap()).unwrap();
        drop(client);
        assert!(
            tokio::time::timeout(Duration::from_millis(300), socket.accept())
                .await
                .is_err()
        );
    };
    let (out, ()) = tokio::join!(keeper::net(&dir, &setup.address, &Ask::Tabs), drop_reply);
    assert_eq!(out.unwrap().unwrap_err().code, "protected");
}

#[tokio::test(flavor = "multi_thread")]
async fn protection_seen_while_listening_survives_release() {
    let setup = Setup::new().await;
    let listening = setup.listening(60);
    setup.until("page-7 Network.enable").await;
    setup.owner(|s| {
        s.protected.insert(network::SAFARI.into());
    });
    setup.until("page-7 Network.disable").await;
    setup.owner(|_| {});
    assert_eq!(listening.await.unwrap().unwrap_err().code, "protected");
    assert!(setup.has_heard("_rpc_forwardDidClose:"));
}

// The relay forwards the original message, including the count captured by the CLI.
async fn relay(setup: &Setup, dir: &Path, case: &str) -> ExitCode {
    use crate::cli::wire::{self, FromKeeper, Listener, ToKeeper};
    let mut socket = Listener::open(dir).unwrap();
    let action = if case == "old-tabs" {
        NetAction::Tabs { json: true }
    } else {
        NetAction::Listen {
            tab: 3,
            seconds: 1,
            body: vec!["/home".into()],
            cookies: true,
            keep: 1,
            json: true,
        }
    };
    let change = || {
        setup.owner(|s| {
            if case != "protect" {
                s.take();
                if case != "take" && case != "take-protect" {
                    s.give();
                }
            }
            if matches!(case, "protect" | "take-protect") {
                s.protected.insert(network::SAFARI.into());
            }
        });
        fs::copy(setup.dir.join("state.json"), dir.join("state.json")).unwrap();
    };
    if case == "fresh" {
        change();
    }
    let forward = async {
        let mut client = socket.accept().await.unwrap();
        let (msg, _) = wire::receive::<ToKeeper>(&mut client).await.unwrap();
        let ToKeeper::Net { asked, .. } = &msg else {
            panic!()
        };
        let seen = if case == "fresh" {
            crate::serve::state::Store::open(&dir)
                .unwrap()
                .read()
                .unwrap()
                .takes()
        } else {
            0
        };
        assert_eq!(*asked, seen);
        assert_eq!(seen != 0, case == "fresh");
        let old = matches!(case, "old" | "old-tabs");
        if old {
            change();
        }
        let mut keeper = wire::connect(&setup.dir).await.unwrap();
        wire::send(&mut keeper, &msg, &[]).await.unwrap();
        loop {
            let (reply, data) = wire::receive::<FromKeeper>(&mut keeper).await.unwrap();
            if let FromKeeper::Net(reason) = &reply {
                let code = reason.as_ref().map(|why| why.code.as_str());
                match case {
                    "old" | "old-tabs" => assert_eq!(code, Some("taken_over")),
                    "disconnect" => assert_eq!(code, Some("net_failed")),
                    _ => assert_eq!(code, None),
                }
                assert_eq!(data.is_empty(), reason.is_some());
                if matches!(case, "late" | "take" | "protect" | "take-protect") {
                    change();
                }
                wire::send(&mut client, &reply, &data).await.unwrap();
                break;
            }
            assert!(!old && matches!(reply, FromKeeper::Say(_)));
            wire::send(&mut client, &reply, &data).await.unwrap();
        }
    };
    let exchange = async {
        tokio::join!(run(dir, action, || Ok(setup.address.clone())), forward)
            .0
            .unwrap()
    };
    tokio::time::timeout(Duration::from_secs(15), exchange)
        .await
        .expect("one exchange")
}

/// The parent reads both output streams of this test.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "run as a child to check CLI output"]
async fn listen_command() {
    use std::sync::Arc;
    let case = std::env::var("OHAND_TEST_RECORDING_CASE").unwrap();
    let (service, heard) = services();
    let calls = heard.clone();
    let disconnect = case == "disconnect";
    let counted: Services = Arc::new(move |name| {
        calls.lock().unwrap().push("opening".into());
        if disconnect {
            return Box::pin(async { Err(Error::Connect("connection lost".into())) });
        }
        service(name)
    });
    let setup = Setup::with(Fake::default(), counted, heard).await;
    let dir = setup.dir.join("c");
    saved::secure(&dir).unwrap();
    let previous = matches!(case.as_str(), "late" | "take" | "protect" | "take-protect");
    if previous {
        write(&dir, b"{}", Duration::from_secs(60)).unwrap();
    }
    let old = fs::read(dir.join(FILE)).ok();
    let result = relay(&setup, &dir, &case).await;
    let file = dir.join(FILE);
    let calls = setup.heard.lock().unwrap().clone();
    if matches!(case.as_str(), "old" | "old-tabs") {
        assert!(calls.is_empty());
        assert!(!file.exists());
    } else if disconnect {
        assert_eq!(calls, ["opening"]);
        assert!(!file.exists());
    } else {
        for expected in [
            "opening",
            "_rpc_forwardSocketSetup:",
            "page-7 Network.enable",
            "page-7 Network.getResponseBody",
            "page-7 Page.getCookies",
            "page-7 Network.disable",
            "_rpc_forwardDidClose:",
        ] {
            assert_eq!(
                calls.iter().filter(|s| s.as_str() == expected).count(),
                1,
                "{expected}"
            );
        }
    }
    if case == "fresh" {
        assert_eq!(result, ExitCode::SUCCESS);
        let report = kept(&dir).unwrap();
        assert_eq!(report.requests.len(), 4);
        assert_eq!(report.cookies.as_ref().unwrap().len(), 2);
        assert_eq!(
            report
                .requests
                .iter()
                .filter(|r| r
                    .response_body
                    .as_ref()
                    .is_some_and(|b| b.missing.is_none()))
                .count(),
            1
        );
        let path = dir.join("copy.json");
        assert_eq!(
            run(&dir, NetAction::Save { file: path.clone() }, || panic!())
                .await
                .unwrap(),
            ExitCode::SUCCESS
        );
        assert!(path.exists());
    } else {
        assert_eq!(result, ExitCode::FAILURE);
        if case.contains("protect") {
            assert!(!file.exists());
        } else {
            assert_eq!(fs::read(file).ok(), old);
        }
    }
}

#[test]
fn only_a_current_command_prints_and_keeps_the_recording() {
    for (case, expected) in [
        ("old", "taken_over"),
        ("old-tabs", "taken_over"),
        ("fresh", ""),
        ("disconnect", "net_failed"),
        ("late", "taken_over"),
        ("take", "taken_over"),
        ("protect", "protected"),
        ("take-protect", "taken_over"),
    ] {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli::net::tests::recording::listen_command",
                "--ignored",
                "--nocapture",
            ])
            .env("OHAND_TEST_RECORDING_CASE", case)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{case}: {text}");
        assert_eq!(text.contains("shop.example"), expected.is_empty(), "{case}");
        assert!(!text.contains("SECRET"));
        if !expected.is_empty() {
            assert!(
                text.contains(&format!(r#""code":"{expected}""#)),
                "{case}: {text}"
            );
            assert!(!text.contains(r#""requests":"#));
        }
    }
}
