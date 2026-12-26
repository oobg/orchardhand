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
use std::{fs::File, io::Write, os::fd::FromRawFd};
fn pair(nonblocking: bool) -> (File, File) {
    let mut pair = [0; 2];
    unsafe {
        assert_eq!(libc::pipe(pair.as_mut_ptr()), 0);
        for fd in pair {
            assert_eq!(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC), 0);
        }
        for fd in [pair[0], pair[1]] {
            if nonblocking || fd == pair[0] {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                assert_eq!(libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK), 0);
            }
        }
        (File::from_raw_fd(pair[0]), File::from_raw_fd(pair[1]))
    }
}
fn read(f: &mut Option<File>, b: &mut Vec<u8>) {
    if let Some(f) = f.as_mut() {
        let mut part = [0; 2048];
        while let Ok(n @ 1..) = f.read(&mut part) {
            b.extend_from_slice(&part[..n]);
        }
    }
}
async fn access(case: &str) {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeper = keep(&folder, &phone, LONG).await;
    folder.guide(SETTINGS);
    fs::write(folder.0.join("labs.json"), r#"["focus"]"#).unwrap();
    fs::write(folder.0.join("listening.json"), r#"{"listens":true}"#).unwrap();
    let en = case.ends_with("_en") || case.contains("locale");
    let language = if en { "en_US.UTF-8" } else { "ko_KR.UTF-8" };
    let initial = case.contains("initial");
    let old = case.contains("old");
    let tty = case.starts_with("tty");
    let speech = case.contains("voice");
    let help = case.contains("help");
    phone.at().front = Front::Home;
    phone.at().tree = Some(shown(initial, true));
    assert!(run(&folder, &["open", SETTINGS]).await.status.success());
    phone.at().launched.clear();
    let base = phone.at().trees;
    phone.at().tree_time = Duration::from_millis(110);
    let bin = folder.0.join("stand-in");
    fs::create_dir(&bin).unwrap();
    let marker = folder.0.join("voice");
    let prepared = folder.0.join("prepare");
    let script = format!(
        r#"#!/bin/sh
if [ "$2" = '?' ]; then
    echo 'MockEnglish  en_US  # test'
    [ '{}' = tty_voice_missing ] || echo 'Mock  ko_KR  # test'
    exit 0
fi
echo prepared >> '{}'
words=$(/bin/cat)
[ -n "$words" ] || exit 0
case "$words" in
  'Ready.'|'준비됐습니다.') ;;
  *) case '{}' in tty_voice_end_fail) exit 7;; tty_voice_end_stall) exec /bin/sleep 10;; esac;;
esac
echo "$words" >> '{}'
"#,
        case,
        prepared.display(),
        case,
        marker.display()
    );
    if case != "tty_voice_absent" {
        voice(&bin, &script);
    }
    let mut cmd = tokio::process::Command::from(ohand(&folder));
    cmd.env("PATH", &bin)
        .env("LC_ALL", language)
        .env("LANG", language)
        .env("TERM", "dumb")
        .kill_on_drop(true);
    if help {
        cmd.args(["help", "wait"]);
    } else if case == "tty_listens" {
        cmd.arg("listening");
    } else {
        cmd.args([
            "wait",
            "--guide",
            "--name",
            "Wi-Fi",
            "--value",
            "on",
            "--timeout",
            if case.contains("short") { "1" } else { "6" },
        ]);
        if !old {
            cmd.arg("--focus");
        }
        if speech {
            cmd.arg(if case.contains("locale") {
                "--speak=ko"
            } else if case == "tty_voice_english" {
                "--speak=en"
            } else {
                "--speak"
            });
        }
        if !tty || case.contains("json") {
            cmd.arg("--json");
        }
    }
    let mut pipe = None;
    let mut pty = None;
    let file = folder.0.join("err");
    if tty {
        let (reader, writer) = common::terminal();
        cmd.stdin(writer.try_clone().unwrap())
            .stdout(writer.try_clone().unwrap())
            .stderr(writer);
        pty = Some(reader);
    } else {
        cmd.stdin(Stdio::null()).stdout(Stdio::piped());
        if case.starts_with("file") {
            cmd.stderr(File::create(&file).unwrap());
        } else {
            let (r, mut w) = pair(!case.contains("blocking"));
            if case.contains("full") {
                for size in [4096, 1] {
                    while let Ok(n) = w.write(&vec![b'x'; size]) {
                        assert!(n > 0);
                    }
                }
            }
            if !case.contains("closed") {
                pipe = Some(r);
            } else {
                drop(r);
            }
            cmd.stderr(w);
        }
    }
    let start = Instant::now();
    let c = cmd.spawn().unwrap();
    drop(cmd);
    let terminal = pty.map(|mut r| {
        tokio::task::spawn_blocking(move || {
            let mut bytes = vec![];
            let mut buf = [0; 2048];
            while let Ok(n @ 1..) = r.read(&mut buf) {
                bytes.extend_from_slice(&buf[..n]);
            }
            String::from_utf8_lossy(&bytes).replace("\r", "")
        })
    });
    let mut signal = None;
    let mut changed = None;
    let mut observed = Vec::new();
    let mut bytes = vec![];
    let out = c.wait_with_output();
    tokio::pin!(out);
    let result = loop {
        tokio::select! {
            o=&mut out=>break o.unwrap(),
            _=sleep(Duration::from_millis(3))=>{}
        }
        let ms = start.elapsed().as_millis();
        assert!(ms < 9500, "{case}");
        if !case.contains("full") {
            read(&mut pipe, &mut bytes);
        }
        if signal.is_none()
            && (bytes.ends_with(b"ready\n")
                || fs::read_to_string(&marker)
                    .unwrap_or_default()
                    .lines()
                    .any(|line| matches!(line, "Ready." | "준비됐습니다.")))
        {
            signal = Some(ms);
        }
        let mut p = phone.at();
        let reads = p.trees - base;
        if reads > observed.len() {
            observed.push(ms);
        }
        if changed.is_none() {
            if reads == 4 && case.contains("uncertain") {
                p.tree.as_mut().unwrap().orientation = None;
                changed = Some(ms);
            } else if reads == 4 && case.contains("pre_revoke") {
                folder.protect(false, &[SETTINGS]);
                changed = Some(ms);
            } else if reads == 4 && case.contains("pre_lab") {
                fs::write(folder.0.join("labs.json"), "[]").unwrap();
                changed = Some(ms);
            } else if signal.is_some() && case.contains("post_revoke") {
                folder.protect(false, &[SETTINGS]);
                changed = Some(ms);
            } else if (old && reads >= 2)
                || signal.is_some_and(|at| {
                    ms >= at
                        + if case.contains("fast") {
                            5
                        } else if case.contains("medium") {
                            230
                        } else {
                            600
                        }
                })
            {
                p.tree = Some(shown(true, true));
                changed = Some(ms);
            }
        }
    };
    let ms = start.elapsed().as_millis();
    let code = result.status.code().unwrap_or(-1);
    let text = if let Some(t) = terminal {
        t.await.unwrap()
    } else {
        String::from_utf8_lossy(&result.stdout).into_owned()
    };
    read(&mut pipe, &mut bytes);
    if file.exists() {
        bytes = fs::read(&file).unwrap();
    }
    let line = String::from_utf8_lossy(&bytes).matches("ready\n").count();
    sleep(Duration::from_millis(420)).await;
    let words = fs::read_to_string(&marker).unwrap_or_default();
    let count = words
        .lines()
        .filter(|s| matches!(*s, "준비됐습니다." | "Ready."))
        .count();
    let p = phone.at();
    let other = p.touches.len() + p.buttons.len() + p.keys + p.launched.len() + p.captures;
    println!(
        "ACCESS {case} exit={code} ms={ms} focus={} line={line} voice={words:?} ready_ms={signal:?} change_ms={changed:?} tree={observed:?} other={other} out={text:?}",
        p.focused.len()
    );
    assert_eq!(other, 0);
    assert!(p.focused.len() <= 1);
    assert!(line + count <= 1);
    if help || case == "tty_listens" {
        assert_eq!(code, 0);
        if help {
            assert!(text.contains("--speak=ko"));
            assert!(text.contains(if en { "nonblocking" } else { "비차단" }));
        }
        return;
    }
    if !tty || case.contains("json") {
        let json: Value = serde_json::from_str(&text).unwrap();
        assert!(json.get("outcome").is_some());
    }
    assert!(!words.contains("Wi-Fi") && !text.contains("Wi-Fi"));
    if speech && !case.contains("missing") && !case.contains("absent") && !case.contains("end_") {
        let ko = tty && (!en || case.contains("locale")) && case != "tty_voice_english";
        let last = words.lines().last().unwrap();
        let expected = if initial {
            if ko { "처음" } else { "Already" }
        } else if case.contains("fast") {
            if ko { "확인 중" } else { "during" }
        } else if case.contains("revoke") {
            if ko { "권한" } else { "access" }
        } else if case.contains("short") {
            if ko { "시간" } else { "Time" }
        } else if case.contains("uncertain") {
            if ko { "확인하지" } else { "Could not" }
        } else if ko {
            "새 변경"
        } else {
            "new change"
        };
        assert!(last.contains(expected), "{case}");
        assert_eq!(words.lines().count(), count + 1);
        if count > 0 {
            assert_eq!(
                words.lines().next(),
                Some(if ko { "준비됐습니다." } else { "Ready." })
            );
        }
    }
    let (expect, marks) = match case {
        _ if case.contains("uncertain") || case.contains("missing") || case.contains("absent") => {
            (1, 0)
        }
        _ if case.contains("end_") => (1, 1),
        _ if initial => (5, 0),
        _ if old => (0, 0),
        _ if case.contains("pre_") => (1, 0),
        _ if case.contains("post_revoke") => (1, 1),
        _ if case.contains("short") => (6, 0),
        _ if case.contains("fast") => (5, 1),
        _ if speech || case.starts_with("nb_") => (0, 1),
        _ => (1, 0),
    };
    assert_eq!((code, line + count), (expect, marks), "{case}");
    if old
        || initial
        || matches!(
            case,
            "tty_en"
                | "tty_ko"
                | "tty_json"
                | "file_en"
                | "file_ko"
                | "blocking_pipe"
                | "closed_pipe"
                | "full_pipe"
                | "tty_voice_missing"
                | "tty_voice_absent"
        )
    {
        assert!(p.focused.is_empty());
    }
    if case == "tty_ko" {
        assert!(text.contains("그대로") && text.contains("--speak=ko"));
    }
}
macro_rules! access_cases {
    ($($case:ident),*) => {$(
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $case() {
            access(stringify!($case)).await;
        }
    )*};
}
access_cases!(
    tty_voice_missing,
    tty_voice_absent,
    tty_voice_english,
    tty_voice_end_fail,
    tty_voice_end_stall,
    tty_voice_post_revoke,
    tty_voice_uncertain,
    tty_voice_short,
    tty_en,
    tty_ko,
    tty_json,
    tty_listens,
    tty_voice_en,
    tty_voice_ko,
    tty_voice_fast,
    tty_voice_initial,
    tty_voice_locale,
    tty_old_ko,
    tty_help_ko,
    tty_help_en,
    file_ko,
    file_en,
    blocking_pipe,
    closed_pipe,
    full_pipe,
    nb_after,
    nb_medium,
    nb_fast,
    nb_pre_revoke,
    nb_post_revoke,
    nb_pre_lab,
    nb_short,
    nb_voice_short,
    nb_voice_pre_revoke,
    nb_voice_medium
);
