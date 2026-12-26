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
use common::program::write_program;
use guide_cases::end;
use guide_cases::voice;
use orchardhand::control::tree::Orientation;
use std::{fs, process::Stdio};
use std::{
    io::{Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
};
async fn probe(case: &str) {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeper = keep(&folder, &phone, LONG).await;
    folder.guide(SETTINGS);
    fs::write(folder.0.join("labs.json"), r#"["focus"]"#).unwrap();
    let mut tree = shown(case == "initial", true);
    if case == "alias" {
        tree.elements[1].handle = tree.elements[0].handle.clone();
    }
    phone.at().front = Front::Home;
    phone.at().tree = Some(tree);
    assert!(run(&folder, &["open", SETTINGS]).await.status.success());
    phone.at().launched.clear();
    let base = phone.at().trees;
    let scenario = case.to_owned();
    phone.at().no_changes = case.starts_with("raw_");
    phone.at().edit_tree = Some(Box::new(move |count, tree| {
        let index = count - base;
        let scenario = scenario.as_str();
        if index >= 4 && scenario == "unconfirmed" {
            tree.has_ended = false;
        }
        if index >= 4 && scenario == "overlay" {
            tree.app_name = Some(" ".into());
        }
        if scenario == "disabled" {
            tree.elements[0].traits = Some(1 | 1 << 53 | 1 << 8);
        }
        if scenario.starts_with("raw_") {
            if index == 5 && scenario == "raw_swap" || index == 9 && scenario == "raw_post" {
                tree.elements[0].handle = Some(vec![9; 20]);
            }
            if index == 5 && scenario == "raw_rotate" {
                tree.orientation = Some(orchardhand::control::tree::Orientation::LandscapeLeft);
            }
            if index == 1 && scenario == "raw_initial" {
                tree.elements[0].value = Some("1".into());
            }
            if index == 5 && scenario == "raw_alias" {
                let mut extra = tree.elements[1].clone();
                extra.handle = tree.elements[0].handle.clone();
                extra.identifier = Some("hidden".into());
                tree.elements.push(extra);
            }
            if index == 7 && scenario == "raw_confirm" {
                tree.elements[0].handle = Some(vec![10; 20]);
            }
            if index == 9 && scenario == "raw_turn_late" {
                tree.orientation = Some(orchardhand::control::tree::Orientation::LandscapeLeft);
            }
            if index == 5 && scenario == "raw_end" {
                tree.has_ended = false;
            }
            if index == 5 && scenario == "raw_position" {
                tree.elements[0].frame.as_mut().unwrap()[1] += 10.0;
            }
            if index == 5 && scenario == "raw_missing" {
                tree.elements.remove(0);
            }
            if index == 5 && scenario == "raw_unknown" {
                tree.orientation = None;
            }
            if index == 5 && scenario == "raw_value" {
                tree.elements[0].value = Some("1".into());
            }
        }
    }));
    let raw = case.starts_with("raw_");
    phone.at().tree_time = Duration::from_millis(if case == "focus_deadline" { 430 } else { 105 });
    let line = case.starts_with("line");
    let stalled = case.starts_with("line_block");
    let socket = case.starts_with("line_socket");
    let bin = folder.0.join("stand-in");
    fs::create_dir(&bin).unwrap();
    let marker = folder.0.join("marker");
    let finish = folder.0.join("finish");
    let gate = folder.0.join("gate");
    let err = folder.0.join("err");
    let prepared = folder.0.join("prepared");
    let script = format!(
        r#"#!/bin/sh
if [ "$2" = '?' ]; then echo 'Mock  en_US  # test'; exit 0; fi
echo prepared > '{}'
[ "$(/bin/cat)" = 'Ready.' ] || exit 0
echo start >> '{}'
i=0
while [ ! -e '{}' ]; do i=$((i+1)); [ $i -lt 220 ] || exit 11; /bin/sleep 0.02; done
echo end >> '{}'
exit {}
"#,
        prepared.display(),
        marker.display(),
        gate.display(),
        finish.display(),
        if case == "failed" { 7 } else { 0 }
    );
    voice(
        &bin,
        if case == "refuse" {
            "#!/bin/sh\nexit 4\n"
        } else {
            &script
        },
    );
    write_program(&bin.join("spd-say"), "#!/bin/sh\nexit 77\n");
    let mut child = tokio::process::Command::from(ohand(&folder));
    let limit = match case {
        "focus_deadline" => "1",
        "prepared_timeout" => "2",
        "hang" => "3",
        _ if stalled => "3",
        _ => "9",
    };
    child
        .args([
            "wait",
            "--guide",
            "--focus",
            "--name",
            "Wi-Fi",
            "--value",
            "on",
            "--timeout",
            limit,
            "--json",
        ])
        .env("PATH", &bin)
        .stdout(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if !line {
        child.arg("--speak");
    }
    let (mut tx, mut rx) = UnixStream::pair().unwrap();
    let mut count = 0;
    if stalled {
        tx.set_nonblocking(true).unwrap();
        for size in [4096, 1] {
            while let Ok(n) = tx.write(&vec![b'x'; size]) {
                count += n;
            }
        }
        tx.set_nonblocking(case == "line_block_nonblocking")
            .unwrap();
        child.stderr(Stdio::from(OwnedFd::from(tx)));
    } else if socket {
        tx.set_nonblocking(true).unwrap();
        rx.set_nonblocking(true).unwrap();
        child.stderr(Stdio::from(OwnedFd::from(tx)));
    } else {
        child.stderr(fs::File::create(&err).unwrap());
    }
    let t = Instant::now();
    let child_run = child.spawn().unwrap();
    drop(child);
    let run = child_run.wait_with_output();
    tokio::pin!(run);
    let mut cue = None;
    let mut done = None;
    let mut changed = None;
    let mut freed = false;
    let mut checks = vec![];
    let mut received = String::new();
    let mut blocked_buf = vec![0; count];
    let mut first_focus = None;
    let sample = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let out = loop {
        tokio::select! {
            o=&mut run=>break o.unwrap(),
            _=sleep(Duration::from_millis(3))=>{}
        }
        let ms = t.elapsed().as_millis();
        assert!(ms < 13000, "{case}");
        let mut p = phone.at();
        let reads = p.trees - base;
        if case.starts_with("prepared_") && reads == 3 {
            p.tree_time = Duration::from_millis(2200);
        }
        if case == "prepared_revoke" && prepared.exists() && changed.is_none() {
            folder.protect(false, &[SETTINGS]);
            changed = Some(ms);
        }
        if reads > checks.len() {
            checks.push(ms);
            if reads == 4 && case == "gap" {
                let flag = sample.clone();
                p.after_tree = Some(Box::new(move || {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst)
                }));
            }
        }
        if !p.focused.is_empty() && first_focus.is_none() {
            first_focus = Some(ms);
        }
        if stalled {
            if ms >= 2000 && !freed && case == "line_block_revoke" {
                folder.protect(false, &[SETTINGS]);
                freed = true;
            }
            if ms >= 3800 && !blocked_buf.is_empty() {
                rx.read_exact(&mut blocked_buf).unwrap();
                blocked_buf.clear();
            }
            continue;
        }
        if socket {
            let _ = rx.read_to_string(&mut received);
        }
        if cue.is_none()
            && (if socket {
                received.contains("ready\n")
            } else if line {
                fs::read_to_string(&err).unwrap().contains("ready\n")
            } else {
                marker.exists()
            })
        {
            cue = Some(ms);
            if !line && !raw {
                assert_eq!(reads, 4);
            }
            assert_eq!(p.focused.len(), 1);
        }
        if let Some(start) = cue {
            if ms > start + 120 && !line && changed.is_none() {
                match case {
                    "mid" => {
                        p.tree = Some(shown(true, true));
                        changed = Some(ms);
                    }
                    "revoke_mid" => {
                        folder.protect(false, &[SETTINGS]);
                        changed = Some(ms);
                    }
                    "rotate_mid" => {
                        p.tree.as_mut().unwrap().orientation = Some(Orientation::LandscapeLeft);
                        changed = Some(ms);
                    }
                    _ => {}
                }
            }
            if ms > start + 550 && !gate.exists() && case != "hang" {
                fs::write(&gate, "").unwrap();
            }
        }
        if done.is_none() && (if line { cue.is_some() } else { finish.exists() }) {
            done = Some(ms);
        }
        if changed.is_none() {
            let flip = match case {
                "pre" => first_focus.is_some(),
                "gap" => sample.load(std::sync::atomic::Ordering::SeqCst),
                _ if raw => reads >= 9,
                "line_socket_fast" | "line_fast" | "fast" => done.is_some(),
                "line_socket_after" | "disabled" | "overlay" | "unconfirmed" | "after"
                | "line_after" | "reused" | "alias" | "same_name" | "new_handle" => reads >= 6,
                _ => false,
            };
            if flip {
                changed = Some(ms);
                if matches!(case, "reused" | "same_name") {
                    p.tree = Some(shown(true, case == "reused"));
                }
                let row = &mut p.tree.as_mut().unwrap().elements[0];
                row.value = Some("1".into());
                if case == "new_handle" {
                    row.handle = Some(vec![8; 20]);
                }
                if case == "same_name" {
                    row.handle = Some(vec![1; 20]);
                }
            }
        }
    };
    let elapsed = t.elapsed().as_millis();
    let got = end(&out);
    let mut stderr = String::new();
    if socket {
        let _ = rx.read_to_string(&mut received);
        stderr = received;
    } else if stalled {
        rx.read_to_string(&mut stderr).unwrap();
    } else {
        stderr = fs::read_to_string(&err).unwrap();
    }
    sleep(Duration::from_millis(if case == "focus_deadline" {
        1700
    } else {
        380
    }))
    .await;
    let p = phone.at();
    let marks = |f| fs::read_to_string(f).unwrap_or_default().lines().count();
    let other = p.touches.len() + p.keys + p.buttons.len() + p.launched.len() + p.captures;
    println!(
        "REVIEW {case} {got:?} reads_ms={checks:?} focus_ms={first_focus:?} focus_final={} line={} voice={}/{} start={cue:?} end={done:?} alter={changed:?} exit_ms={elapsed} other={other}",
        p.focused.len(),
        stderr.matches("ready\n").count(),
        marks(&marker),
        marks(&finish)
    );
    assert_eq!(other, 0);
    assert!(p.focused.len() <= 1);
    let signals = stderr.matches("ready\n").count() + marks(&marker);
    let expected = match case {
        "line_socket_after" | "raw_control" | "after" | "reused" => (0, 1),
        "fast" | "line_socket_fast" | "mid" | "gap" => (5, 1),
        "pre" | "initial" => (5, 0),
        "new_handle" | "same_name" => (4, 1),
        "focus_deadline" | "prepared_timeout" => (6, 0),
        "hang" => (6, 1),
        "failed" | "revoke_mid" | "rotate_mid" | "raw_post" | "raw_confirm" | "raw_turn_late" => {
            (1, 1)
        }
        _ => (1, 0),
    };
    assert_eq!((got.2, signals), expected, "{case}");
    if case.starts_with("prepared_") {
        assert!(prepared.exists());
        assert_eq!(
            got.1,
            if case == "prepared_revoke" {
                "protected"
            } else {
                "timeout"
            }
        );
    }
    if got.2 == 5 {
        assert_eq!(
            got.1,
            if case == "initial" {
                ""
            } else {
                "screen_changed"
            }
        );
    }
    if matches!(
        case,
        "alias" | "raw_initial" | "initial" | "disabled" | "refuse"
    ) {
        assert_eq!(p.focused.len(), 0);
    }
    if stalled || matches!(case, "line_fast" | "line_after") {
        assert_eq!(p.focused.len(), 0);
    }
    if stalled {
        assert!(elapsed < 3000);
    }
}
macro_rules! cases {
    ($($case:ident),*) => {$(
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $case() {
            probe(stringify!($case)).await;
        }
    )*};
}
cases!(
    prepared_revoke,
    prepared_timeout,
    line_block_nonblocking,
    line_socket_after,
    line_socket_fast,
    raw_initial,
    raw_alias,
    raw_confirm,
    raw_turn_late,
    raw_end,
    raw_position,
    raw_missing,
    raw_unknown,
    disabled,
    overlay,
    unconfirmed,
    refuse,
    raw_control,
    raw_swap,
    raw_rotate,
    raw_post,
    raw_value,
    gap,
    line_fast,
    line_after,
    mid,
    fast,
    pre,
    after,
    initial,
    rotate_mid,
    revoke_mid,
    failed,
    hang,
    same_name,
    new_handle,
    reused,
    alias,
    line_block,
    line_block_revoke,
    focus_deadline
);
