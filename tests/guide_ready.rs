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
use guide_cases::voice;
use guide_cases::{end, ended};
use orchardhand::control::tree::Orientation;
use std::{fs, process::Stdio};
async fn check(case: &str) {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    folder.guide(SETTINGS);
    if case != "lab_off" {
        fs::write(folder.0.join("labs.json"), r#"["focus"]"#).unwrap();
    }
    phone.at().front = Front::Home;
    phone.at().tree = Some(shown(matches!(case, "initial" | "off"), true));
    assert!(run(&folder, &["open", SETTINGS]).await.status.success());
    phone.at().launched.clear();
    phone.at().tree_time = Duration::from_millis(140);
    if case == "no_handle" {
        phone.at().tree.as_mut().unwrap().elements[0].handle = None;
    }
    let baseline = phone.at().trees;
    let bin = folder.0.join("stand-in");
    fs::create_dir(&bin).unwrap();
    let said = folder.0.join("signal");
    let fake = format!(
        "#!/bin/sh\nif [ \"$2\" = '?' ]; then echo 'Mock  en_US  # test'; exit 0; fi\nwords=$(/bin/cat)\n[ \"$words\" = 'Ready.' ] || exit 0\necho ready >> '{}'\n",
        said.display()
    );
    if case != "no_voice" {
        voice(&bin, &fake);
        write_program(
            &bin.join("spd-say"),
            format!(
                "#!/bin/sh\nfor words; do :; done\n[ \"$words\" = 'Ready.' ] || exit 0\necho ready >> '{}'\n",
                said.display()
            ),
        );
    }
    let limit = match case {
        "timeout_early" => "1",
        "late" => "6",
        _ => "12",
    };
    let mut command = tokio::process::Command::from(ohand(&folder));
    command
        .env("PATH", &bin)
        .args([
            "wait",
            "--guide",
            "--focus",
            "--name",
            "Wi-Fi",
            "--value",
            if case == "off" { "off" } else { "on" },
            "--json",
            "--timeout",
            limit,
        ])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if case != "line" {
        command.arg("--speak");
    }
    let start = Instant::now();
    let mut ready_ms = None;
    let mut sent_ms = None;
    let mut after_ready = false;
    let mut altered = false;
    let mut during = false;
    let mut after_focus = false;
    let run = command.output();
    tokio::pin!(run);
    let result = loop {
        tokio::select! {
            done=&mut run=>break done.unwrap(),
            _=sleep(Duration::from_millis(5))=>{
                assert!(start.elapsed()<Duration::from_secs(20));
                let mut p=phone.at();
                if !during && p.trees>=baseline+2 {
                    during=true;
                    if case=="during" {p.tree=Some(shown(false,false));}
                    if case=="during_value" {p.tree=Some(shown(true,true));}
                }
                if !after_focus && !p.focused.is_empty(){
                    sent_ms=Some(start.elapsed().as_millis());
                    after_focus=true;
                    match case{
                        "early"=>p.tree=Some(shown(true,true)),
                        "gap_replace"=>p.tree=Some(shown(false,false)),
                        "missing"=>p.tree=Some(shown(false,true)).map(|mut t|{t.elements.remove(0);t}),
                        "rotate"=>p.tree.as_mut().unwrap().orientation=Some(Orientation::LandscapeRight),
                        "revoke_before"=>folder.protect(false,&[SETTINGS]),
                        "take_before"=>folder.rules(true),
                        _=>{}
                    }
                }
                if !after_ready && said.exists() && fs::read_to_string(&said).unwrap()=="ready\n"{
                    ready_ms=Some(start.elapsed().as_millis());
                    after_ready=true;
                    assert!(p.trees>=baseline+4);
                    assert_eq!(p.focused,[vec![1;20]]);
                    assert_eq!(p.tree.as_ref().unwrap().elements[0].value.as_deref(),Some(if case=="off"{"1"}else{"0"}));
                    match case{
                        "off"|"after"|"late"|"handle_change"|"indistinguishable"=>{},
                        "quick"=>p.tree=Some(shown(true,true)),
                        "replace"=>p.tree=Some(shown(true,false)),

                        "take"=>folder.rules(true),
                        "revoke"=>folder.protect(false,&[SETTINGS]),
                        "rotate_after"=>p.tree.as_mut().unwrap().orientation=Some(Orientation::LandscapeRight),

                        _=>panic!("unexpected ready in {case}"),
                    }
                }
                if after_ready && !altered && p.trees>=baseline+5 && ready_ms.is_some_and(|t|start.elapsed().as_millis()>=t+950) {
                    altered=true;
                    match case{
                        "after"=>p.tree.as_mut().unwrap().elements[0].value=Some("1".into()),
                        "off"=>p.tree.as_mut().unwrap().elements[0].value=Some("0".into()),
                        "indistinguishable"=>p.tree=Some(shown(true,true)),
                        "late"=>{p.tree_time=Duration::from_secs(4);p.tree=Some(shown(true,true));},
                        "handle_change"=>{let mut t=shown(true,true); t.elements[0].handle=Some(vec![8;20]); p.tree=Some(t);},
                        _=>{}
                    }
                }
                if case=="line" && p.trees>=baseline+6 {p.tree=Some(shown(true,true));}
            }
        }
    };
    let elapsed = start.elapsed().as_millis();
    let got = end(&result);
    let speech = fs::read_to_string(&said).unwrap_or_default();
    let line = String::from_utf8_lossy(&result.stderr)
        .lines()
        .filter(|s| *s == "ready")
        .count();
    let signal = speech.lines().count() + line;
    sleep(Duration::from_millis(if case == "late" {
        2500
    } else {
        250
    }))
    .await;
    let state = phone.at();
    println!(
        "CASE {case} {:?} focus={} sent_ms={sent_ms:?} ready={signal} ready_ms={ready_ms:?} reads={} elapsed_ms={elapsed}",
        got,
        state.focused.len(),
        state.trees - baseline
    );
    assert!(
        state.touches.is_empty()
            && state.keys == 0
            && state.buttons.is_empty()
            && state.launched.is_empty()
            && state.captures == 0
    );
    assert!(state.focused.len() <= 1);
    if !state.focused.is_empty() {
        assert_eq!(state.focused, [vec![1; 20]]);
    }
    assert_eq!(fs::read_to_string(&said).unwrap_or_default(), speech);
    assert!(!String::from_utf8_lossy(&result.stdout).contains("Wi-Fi"));
    assert!(!String::from_utf8_lossy(&result.stderr).contains("Wi-Fi"));
    let should_signal = matches!(
        case,
        "quick"
            | "off"
            | "handle_change"
            | "after"
            | "late"
            | "replace"
            | "revoke"
            | "take"
            | "rotate_after"
            | "indistinguishable"
    );
    assert_eq!(signal, usize::from(should_signal), "{case}");
    assert_eq!(line, 0);
    if !matches!(case, "timeout_early") {
        assert_eq!(
            state.focused.len(),
            usize::from(!matches!(
                case,
                "initial"
                    | "no_handle"
                    | "line"
                    | "no_voice"
                    | "lab_off"
                    | "during"
                    | "during_value"
            )),
            "{case}"
        );
    }
    let expected = match case {
        "initial" => ended("already", "", 5),
        "early" | "quick" => ended("already", "screen_changed", 5),
        "off" | "after" | "indistinguishable" => ended("changed", "", 0),
        "no_handle" => ended("stopped", "not_found", 1),
        "handle_change" | "gap_replace" | "replace" | "missing" => ended("left", "not_found", 4),
        "revoke_before" | "revoke" => ended("stopped", "protected", 1),
        "take_before" | "take" => ended("stopped", "taken_over", 1),
        "rotate" | "rotate_after" => ended("stopped", "screen_changed", 1),
        "late" | "timeout_early" => ended("timed_out", "timeout", 6),
        "line" | "lab_off" | "no_voice" => ended("stopped", "invalid", 1),
        "during" | "during_value" => {
            assert_ne!(got.2, 0);
            return;
        }
        _ => unreachable!(),
    };
    assert_eq!(got, expected, "{case}");
}
macro_rules! scenario { ($($case:ident),*) => {$(
    #[tokio::test(flavor="multi_thread",worker_threads=2)]
    async fn $case(){check(stringify!($case)).await;}
)*};}
scenario!(
    off,
    no_handle,
    handle_change,
    quick,
    initial,
    early,
    after,
    gap_replace,
    replace,
    missing,
    rotate,
    rotate_after,
    revoke_before,
    revoke,
    take_before,
    take,
    late,
    timeout_early,
    lab_off,
    no_voice,
    during,
    during_value,
    line,
    indistinguishable
);

#[tokio::test]
async fn switches_require_an_explicit_guide_and_speech_requires_focus() {
    let folder = Folder::new();
    for args in [
        &["wait", "--name", "Wi-Fi", "--value", "on", "--focus"][..],
        &[
            "wait", "--guide", "--name", "Wi-Fi", "--value", "on", "--speak",
        ],
        &[
            "wait", "--guide", "--name", "Wi-Fi", "--value", "on", "--focus", "--number", "1",
        ],
    ] {
        let mut request = tokio::process::Command::from(ohand(&folder));
        let result = request
            .env("PATH", &folder.0)
            .args(args)
            .output()
            .await
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
    }
}
