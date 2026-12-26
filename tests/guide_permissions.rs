#![cfg(unix)]
//! Guided switch waits with the CLI and a pretend iPhone.
mod common;
mod guide_cases;
use common::{Fake, Folder, keep, run};
use guide_cases::shown;
use orchardhand::{control::Front, serve::state::SETTINGS};
use std::time::{Duration, Instant};
use tokio::time::sleep;
const LONG: Duration = Duration::from_secs(600);
use common::ohand;
use guide_cases::voice;
use serde_json::Value;
use std::io::Read;
use std::{fs, process::Stdio};
use tokio::time::timeout;
fn owner_return(folder: &Folder) {
    let mut state = orchardhand::serve::state::State::default();
    state.guide(SETTINGS);
    state.take();
    common::write_state(&folder.0, &state);
    assert!(state.give());
    common::write_state(&folder.0, &state);
}
async fn investigate(case: &str) {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    folder.guide(SETTINGS);
    if case == "policy_upgrade" {
        // Start with a legacy grant, without either optional field.
        let mut data = saved_policy(&folder);
        data.as_object_mut().unwrap().remove("pauses");
        data["trust_captures"] = false.into();
        assert!(data.get("guide_epoch").is_none());
        fs::write(
            folder.0.join("state.json"),
            serde_json::to_vec(&data).unwrap(),
        )
        .unwrap();
        old(&folder, &["list"]);
    }
    let mut original_grant = None;
    if case == "policy_upgrade_tagged" {
        folder.protect(false, &[SETTINGS, "org.example.Existing"]);
        old(&folder, &["list"]);
        let out = tokio::process::Command::from(ohand(&folder))
            .env("PATH", &folder.0)
            .args(["protected", "guide", SETTINGS])
            .stdin(Stdio::null())
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        original_grant = Some(grant(&folder));
    }
    if case == "policy_repeat" {
        let store = orchardhand::serve::state::Store::open(&folder.0).unwrap();
        store.update(|s| s.protect(SETTINGS.into())).unwrap();
        store.update(|s| s.guide(SETTINGS)).unwrap();
    }
    let lab = folder.0.join("labs.json");
    if !case.starts_with("lab_off") {
        fs::write(&lab, r#"["focus"]"#).unwrap();
    }
    fs::write(folder.0.join("listening.json"), r#"{"listens":true}"#).unwrap();
    let tty = case.starts_with("doc_") || case.starts_with("lab_off") || case.starts_with("help_");
    let ko = case.ends_with("_ko");
    let lang = if ko { "ko_KR.UTF-8" } else { "en_US.UTF-8" };
    let initial = case.starts_with("initial_");
    phone.at().front = Front::Home;
    phone.at().tree = Some(shown(initial, true));
    assert!(run(&folder, &["open", SETTINGS]).await.status.success());
    phone.at().launched.clear();
    let base = phone.at().trees;
    let rules = orchardhand::serve::state::Store::open(&folder.0).unwrap();
    phone.at().tree_time = Duration::from_millis(100);
    let bin = folder.0.join("bin");
    fs::create_dir(&bin).unwrap();
    let path = |name: &str| folder.0.join(name);
    let script = r#"#!/bin/sh
if [ "$2" = '?' ]; then
    echo probe >> "$MOCK/probes"
    if [ -e "$MOCK/words" ] && { [ "$TEST" = "final_probe_return" ] || [ "$TEST" = "policy_final_probe" ]; }; then
        echo probe > "$MOCK/probing"
        /bin/sleep 0.6
    fi
    if [ "$TEST" = "probing_hang" ]; then exec /bin/sleep 8; fi
    echo 'English  en_US  # test'
    echo 'Korean  ko_KR  # test'
    exit 0
fi
echo "$2" >> "$MOCK/launched"
if [ "$TEST" = "cannot_start" ]; then exit 17; fi
words=$(/bin/cat)
[ -n "$words" ] || exit 0
echo "$words" >> "$MOCK/words"
case "$words" in
    'Ready.'|'준비됐습니다.')
        case "$TEST" in
            ready_hang) exec /bin/sleep 8;;
            ready_failure) exit 9;;
            ready_return) /bin/sleep 0.7;;
        esac;;
    *)
        case "$TEST" in
            final_return|final_loss|initial_return|policy_final_sent) /bin/sleep 0.7;;
            final_failure|initial_failure) exit 6;;
            final_hang|initial_hang) exec /bin/sleep 8;;
        esac;;
esac
echo "$words" >> "$MOCK/completed"
exit 0
"#;
    if case != "initial_missing" {
        voice(&bin, script);
    }
    let mut c = tokio::process::Command::from(ohand(&folder));
    c.env("PATH", &bin)
        .env("MOCK", &folder.0)
        .env("TEST", case)
        .env("LC_ALL", lang)
        .env("LANG", lang)
        .env("TERM", "dumb")
        .kill_on_drop(true);
    if case.starts_with("help_") {
        c.args(["wait", "--help"]);
    } else if case == "policy_plain" {
        c.args([
            "wait",
            "--guide",
            "--name",
            "Wi-Fi",
            "--value",
            "on",
            "--timeout",
            "7",
            "--json",
        ]);
    } else {
        c.args([
            "wait",
            "--guide",
            "--focus",
            if ko { "--speak=ko" } else { "--speak=en" },
            "--name",
            "Wi-Fi",
            "--value",
            "on",
        ]);
        if !tty {
            c.args([
                "--json",
                "--timeout",
                match case {
                    "ready_hang" | "probing_hang" => "3",
                    "final_hang" => "5",
                    _ => "8",
                },
            ]);
        }
    }
    let mut pty = None;
    if tty {
        let (reader, writer) = common::terminal();
        c.stdin(writer.try_clone().unwrap())
            .stdout(writer.try_clone().unwrap())
            .stderr(writer);
        pty = Some(reader);
    } else {
        c.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    }
    let start = Instant::now();
    let child = c.spawn().unwrap();
    drop(c);
    let terminal = pty.map(|mut reader| {
        tokio::task::spawn_blocking(move || {
            let mut b = vec![];
            let mut buf = [0; 2048];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                b.extend_from_slice(&buf[..n]);
            }
            String::from_utf8_lossy(&b).replace("\r", "")
        })
    });
    let wait = child.wait_with_output();
    tokio::pin!(wait);
    let mut ready = None;
    let mut altered = None;
    let mut revoked = None;
    let mut restored = None;
    let mut final_at = None;
    let contents = |name: &str| fs::read_to_string(path(name)).unwrap_or_default();
    let out = loop {
        tokio::select! {
            result=&mut wait=>break result.unwrap(),
            _=sleep(Duration::from_millis(4))=>{}
        }
        let ms = start.elapsed().as_millis();
        assert!(ms < 15000, "{case}");
        let words = contents("words");
        if ready.is_none() && words.lines().any(|x| x == "Ready." || x == "준비됐습니다.") {
            ready = Some(ms);
        }
        if final_at.is_none() && words.lines().any(|x| x != "Ready." && x != "준비됐습니다.")
        {
            final_at = Some(ms);
        }
        let reads = phone.at().trees - base;
        if revoked.is_none() {
            let trigger = match case {
                "first_return" => reads == 1,
                "during_focus_return" => reads == 2,
                "before_cue_return" => reads == 4,
                "ready_return" => ready.is_some(),
                "policy_upgrade_tagged"
                | "policy_upgrade"
                | "policy_repeat"
                | "policy_managed"
                | "policy_again"
                | "unrelated"
                | "lab_switch"
                | "policy_window_a"
                | "policy_window_b"
                | "policy_window_c"
                | "policy_sustained"
                | "after_return"
                | "policy_restore"
                | "policy_restore_b"
                | "lab_restore" => ready.is_some_and(|t| ms > t + 730),
                "policy_at_cue" => reads == 4,
                "policy_focus" => reads == 2,
                "policy_plain" => reads >= 1 && ms > 750,
                "policy_final_probe" => path("probing").exists(),
                "policy_final_sent" => final_at.is_some(),
                "policy_early" => reads == 1,
                "final_probe_return" => path("probing").exists(),
                "final_return" | "initial_return" | "final_loss" => final_at.is_some(),
                _ => false,
            };
            if trigger {
                revoked = Some(ms);
                if case == "policy_repeat" {
                    let mut seen = std::collections::BTreeSet::new();
                    seen.insert(grant(&folder));
                    for _ in 0..8 {
                        rules.update(|s| s.protect(SETTINGS.into())).unwrap();
                        assert!(!rules.read().unwrap().may_open(SETTINGS));
                        assert_off(&folder);
                        phone.at().tree = Some(shown(true, true));
                        altered = Some(start.elapsed().as_millis());
                        rules.update(|s| s.guide(SETTINGS)).unwrap();
                        assert!(seen.insert(grant(&folder)));
                    }
                    restored = Some(start.elapsed().as_millis());
                } else if matches!(
                    case,
                    "policy_managed" | "policy_upgrade" | "policy_upgrade_tagged"
                ) {
                    for action in ["add", "guide"] {
                        let out = tokio::process::Command::from(ohand(&folder))
                            .env("PATH", &bin)
                            .args(["protected", action, SETTINGS])
                            .stdin(Stdio::null())
                            .output()
                            .await
                            .unwrap();
                        assert!(out.status.success());
                        assert_eq!(rules.read().unwrap().may_open(SETTINGS), action == "guide");
                        if case.starts_with("policy_upgrade") {
                            if action == "add" {
                                assert_off(&folder);
                                old(&folder, &["list"]);
                                old(&folder, &["add", "org.example.Retained"]);
                                old(&folder, &["list"]);
                                assert_off(&folder);
                            } else {
                                assert_ne!(Some(grant(&folder)), original_grant);
                                if original_grant.is_some() {
                                    assert!(
                                        rules.read().unwrap().is_protected("org.example.Existing")
                                    );
                                }
                            }
                            assert!(rules.read().unwrap().is_protected("org.example.Retained"));
                        }
                        if action == "add" {
                            phone.at().tree = Some(shown(true, true));
                            altered = Some(start.elapsed().as_millis());
                        }
                    }
                    restored = Some(start.elapsed().as_millis());
                } else if case.starts_with("policy_") || case == "final_loss" {
                    rules.update(|s| s.protect(SETTINGS.to_owned())).unwrap();
                    assert!(!rules.read().unwrap().may_open(SETTINGS));
                    if case.starts_with("policy_window")
                        || matches!(case, "policy_sustained" | "policy_plain" | "policy_again")
                    {
                        phone.at().tree = Some(shown(true, true));
                        altered = Some(start.elapsed().as_millis());
                        assert!(!rules.read().unwrap().may_open(SETTINGS));
                    }
                } else if case == "unrelated" {
                    rules
                        .update(|s| {
                            s.protect("org.example.Other".into());
                            s.guide(SETTINGS)
                        })
                        .unwrap();
                    restored = Some(ms);
                } else if case == "lab_switch" {
                    use orchardhand::cli::labs;
                    for on in [false, true] {
                        labs::switch(&folder.0, labs::ALL, "focus", on).unwrap();
                    }
                    restored = Some(ms);
                } else if case == "lab_restore" {
                    fs::write(&lab, "[]").unwrap();
                } else {
                    owner_return(&folder);
                    restored = Some(ms);
                }
            }
        }
        if revoked.is_some_and(|r| ms >= r + if case == "policy_sustained" { 420 } else { 12 })
            && restored.is_none()
        {
            if case.starts_with("policy_") {
                rules.update(|s| s.guide(SETTINGS)).unwrap();
                assert!(rules.read().unwrap().may_open(SETTINGS));
                restored = Some(ms);
            }
            if case == "lab_restore" {
                fs::write(&lab, r#"["focus"]"#).unwrap();
                restored = Some(ms);
            }
        }
        if altered.is_none() && ready.is_some_and(|t| ms >= t + 930) {
            phone.at().tree = Some(shown(true, true));
            altered = Some(ms);
        }
    };
    let ms = start.elapsed().as_millis();
    let code = out.status.code().unwrap_or(-1);
    let text = if let Some(t) = terminal {
        t.await.unwrap()
    } else {
        String::from_utf8(out.stdout).unwrap()
    };
    if case.starts_with("help_") {
        assert!(text.contains("--speak=ko"));
        assert!(text.contains(if ko { "비차단" } else { "nonblocking" }));
    }
    let response = contents("words");
    sleep(Duration::from_millis(520)).await;
    let words = contents("words");
    let completed = contents("completed");
    {
        let p = phone.at();
        let other = p.touches.len() + p.buttons.len() + p.keys + p.launched.len() + p.captures;
        println!(
            "FOLLOW {case} exit={code} elapsed={ms} focus={} reads={} other={other} ready={ready:?} change={altered:?} revoke={revoked:?} restore={restored:?} final={final_at:?} words={words:?} completed={completed:?} calls={} out={text:?}",
            p.focused.len(),
            p.trees - base,
            contents("launched").lines().count()
        );
        assert_eq!(other, 0);
        assert!(p.focused.len() <= 1);
        assert_eq!(response, words);
        assert!(
            words
                .lines()
                .filter(|w| matches!(*w, "Ready." | "준비됐습니다."))
                .count()
                <= 1
        );
        if !tty {
            let j: Value = serde_json::from_str(&text).unwrap();
            if case.starts_with("policy_") || matches!(case, "lab_restore" | "lab_switch") {
                assert!(revoked.is_some());
                assert_eq!(code, 1, "{case}");
                assert_eq!(j["outcome"], "stopped");
                assert_eq!(j["reason"]["code"], "protected");
                if case != "policy_final_sent" {
                    assert!(!words.contains("new change"));
                }
                if matches!(case, "policy_at_cue" | "policy_early" | "policy_focus") {
                    assert_eq!(ready, None);
                }
                if matches!(case, "policy_early" | "policy_focus" | "policy_plain") {
                    assert!(p.focused.is_empty());
                }
                if case == "policy_plain" {
                    assert_eq!(j.as_object().unwrap().len(), 2);
                }
            }
            if matches!(
                case,
                "final_failure"
                    | "final_hang"
                    | "initial_missing"
                    | "initial_failure"
                    | "initial_hang"
            ) {
                assert_eq!(j["announcement"], "failed");
                assert_eq!(
                    j["observation"],
                    if initial { "already" } else { "changed" }
                );
                assert_eq!(code, if initial { 5 } else { 1 });
                assert!(!text.contains("ready signal"));
            }
            if matches!(
                case,
                "policy_final_probe"
                    | "policy_final_sent"
                    | "final_probe_return"
                    | "final_return"
                    | "final_loss"
            ) {
                assert_eq!(j["announcement"], "interrupted");
                assert_eq!(j["observation"], "changed");
            }
            if case == "unrelated" {
                assert!(revoked.is_some());
                assert_eq!(code, 0);
                assert_eq!(j["announcement"], "completed");
            }
        }
        if case.starts_with("lab_off") {
            assert!(text.contains(if ko { "초점 실험" } else { "focus lab" }));
            assert!(!text.contains("--speak"));
        }
    }
    if matches!(
        case,
        "policy_again" | "policy_upgrade" | "policy_upgrade_tagged" | "policy_repeat"
    ) {
        assert!(restored.is_some());
        // A new explicit request in the same folder. No automatic retry.
        phone.at().tree = Some(shown(false, true));
        let mut fresh = tokio::process::Command::from(ohand(&folder));
        fresh
            .env("PATH", &bin)
            .env("MOCK", &folder.0)
            .env("TEST", "fresh")
            .args([
                "wait",
                "--guide",
                "--focus",
                "--speak=en",
                "--name",
                "Wi-Fi",
                "--value",
                "on",
                "--timeout",
                "8",
                "--json",
            ]);
        fs::remove_file(path("words")).unwrap();
        let change = async {
            while !contents("words").contains("Ready.") {
                sleep(Duration::from_millis(20)).await;
            }
            sleep(Duration::from_millis(850)).await;
            phone.at().tree = Some(shown(true, true));
        };
        let (result, _) = tokio::join!(fresh.output(), timeout(Duration::from_secs(7), change));
        let result = result.unwrap();
        let j: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert!(result.status.success(), "{j}");
        assert_eq!(j["outcome"], "changed");
        assert_eq!(j["announcement"], "completed");
        let p = phone.at();
        assert_eq!(p.focused.len(), 2);
        assert_eq!(
            p.touches.len() + p.buttons.len() + p.keys + p.launched.len() + p.captures,
            0
        );
    }
    if case.contains("return")
        || case.contains("hang")
        || case.contains("failure")
        || case == "final_loss"
    {
        assert_ne!(code, 0);
    }
    if case.starts_with("doc_") {
        assert_eq!(code, 0);
        assert_eq!(words.lines().count(), 2);
    }
}
macro_rules! list {
    ($($case:ident),*) => {$(
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $case() {
            investigate(stringify!($case)).await;
        }
    )*};
}
list!(
    policy_repeat,
    policy_managed,
    policy_again,
    policy_focus,
    policy_plain,
    policy_final_probe,
    policy_final_sent,
    lab_switch,
    unrelated,
    policy_window_a,
    policy_window_b,
    policy_window_c,
    policy_sustained,
    doc_ko,
    doc_en,
    help_ko,
    help_en,
    lab_off_ko,
    lab_off_en,
    probing_hang,
    cannot_start,
    first_return,
    during_focus_return,
    before_cue_return,
    ready_return,
    after_return,
    final_probe_return,
    final_return,
    final_loss,
    initial_return,
    policy_restore,
    policy_restore_b,
    policy_early,
    policy_at_cue,
    lab_restore,
    ready_failure,
    ready_hang,
    final_failure,
    final_hang,
    initial_missing,
    initial_failure,
    initial_hang
);

fn saved_policy(folder: &Folder) -> Value {
    serde_json::from_slice(&fs::read(folder.0.join("state.json")).unwrap()).unwrap()
}
fn grant(folder: &Folder) -> [u8; 16] {
    serde_json::from_value(saved_policy(folder)["guide_epoch"].clone()).unwrap()
}
fn assert_off(folder: &Folder) {
    let state = saved_policy(folder);
    assert!(state.get("guided").is_none() && state.get("guide_epoch").is_none());
}
fn old(folder: &Folder, args: &[&str]) {
    let out = std::process::Command::new(std::env::var_os("OHAND_PREVIOUS_CLI").unwrap())
        .env_clear()
        .env("OHAND_STATE_DIR", &folder.0)
        .env("PATH", &folder.0)
        .env("USBMUXD_SOCKET_ADDRESS", "127.0.0.1:1")
        .arg("protected")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs OHAND_PREVIOUS_CLI built from the unmodified base"]
async fn policy_upgrade() {
    investigate("policy_upgrade").await;
}

#[test]
fn one_identifier_per_committed_grant() {
    use orchardhand::serve::state::Store;
    let f = Folder::new();
    let store = Store::open(&f.0).unwrap();
    let file = f.0.join("state.json");
    let block = f.0.join("state.json.new");
    let attempt = |enable: bool| {
        let before = fs::read(&file).unwrap();
        fs::create_dir(&block).unwrap();
        let result = store.update(|s| {
            if enable {
                s.guide(SETTINGS)
            } else {
                s.protect(SETTINGS.into())
            }
        });
        fs::remove_dir(&block).unwrap();
        assert!(result.is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
    };
    store
        .update(|s| s.protect("org.example.Keep".into()))
        .unwrap();
    attempt(true);
    assert_off(&f);
    store.update(|s| s.guide(SETTINGS)).unwrap();
    let first = grant(&f);
    let original = store.read().unwrap();
    attempt(false);
    assert_eq!(grant(&f), first);
    store
        .update(|s| {
            s.protect(SETTINGS.into());
            s.guide(SETTINGS)
        })
        .unwrap();
    assert_eq!(grant(&f), first);
    store.update(|s| s.protect(SETTINGS.into())).unwrap();
    assert_off(&f);
    attempt(true);
    assert!(!store.read().unwrap().may_open(SETTINGS));
    // Even wholesale replacement must not revive the old grant.
    store.update(|s| *s = original).unwrap();
    assert_ne!(grant(&f), first);
    store.update(|s| s.unprotect(SETTINGS)).unwrap();
    assert_off(&f);
    assert!(store.read().unwrap().is_protected("org.example.Keep"));
    for (key, value) in [
        ("guide_epoch", serde_json::json!([1])),
        ("unexpected", true.into()),
    ] {
        let before = fs::read(&file).unwrap();
        let mut data = saved_policy(&f);
        data[key] = value;
        fs::write(&file, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(store.read().is_err());
        assert!(store.update(|s| s.guide(SETTINGS)).is_err());
        fs::write(&file, before).unwrap();
    }
}
#[test]
fn concurrent_writers_keep_the_same_continuous_grant() {
    use orchardhand::serve::state::Store;
    let folder = Folder::new();
    let store = Store::open(&folder.0).unwrap();
    store.update(|s| s.guide(SETTINGS)).unwrap();
    let first = grant(&folder);
    std::thread::scope(|scope| {
        for i in 0..6 {
            let other = Store::open(&folder.0).unwrap();
            scope.spawn(move || {
                other
                    .update(|s| {
                        s.guide(SETTINGS);
                        s.protect(format!("org.example.App{i}"));
                    })
                    .unwrap()
            });
        }
    });
    assert_eq!(grant(&folder), first);
    let state = store.read().unwrap();
    for i in 0..6 {
        assert!(state.is_protected(&format!("org.example.App{i}")));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs OHAND_PREVIOUS_CLI built from the unmodified base"]
async fn policy_upgrade_tagged() {
    investigate("policy_upgrade_tagged").await;
}

#[test]
#[ignore = "needs OHAND_PREVIOUS_CLI built from the unmodified base"]
fn rollback_preserves_policy_and_old_reader_stays_strict() {
    use orchardhand::serve::state::Store;
    let f = Folder::new();
    let store = Store::open(&f.0).unwrap();
    store
        .update(|s| {
            s.take();
            s.protect("org.example.Keep".into());
            s.guide(SETTINGS);
        })
        .unwrap();
    let first = grant(&f);
    let path = f.0.join("state.json");
    // An already disabled file may still carry a stale identifier.
    let mut stale = saved_policy(&f);
    stale.as_object_mut().unwrap().remove("guided");
    fs::write(&path, serde_json::to_vec(&stale).unwrap()).unwrap();
    store.update(|s| s.protect(SETTINGS.into())).unwrap();
    assert_off(&f);
    old(&f, &["list"]);
    let mut expected = saved_policy(&f);
    old(&f, &["add", "org.example.Added"]);
    let mut saved = saved_policy(&f);
    let mut apps: std::collections::BTreeSet<String> =
        serde_json::from_value(expected["protected"].take()).unwrap();
    apps.insert("org.example.Added".into());
    expected["protected"] = serde_json::json!(apps);
    assert_eq!(saved, expected);
    store.update(|s| s.guide(SETTINGS)).unwrap();
    assert_ne!(first, grant(&f));
    let state = store.read().unwrap();
    assert!(
        state.is_taken()
            && state.takes() == 1
            && state.is_protected("org.example.Keep")
            && state.is_protected("org.example.Added")
    );
    saved["unknown_policy"] = true.into();
    fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let rejected = std::process::Command::new(std::env::var_os("OHAND_PREVIOUS_CLI").unwrap())
        .env_clear()
        .env("OHAND_STATE_DIR", &f.0)
        .env("PATH", &f.0)
        .env("USBMUXD_SOCKET_ADDRESS", "127.0.0.1:1")
        .args(["protected", "list"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(store.read().is_err());
}
