//! Fixed Settings rows and stand-in voices for guided waits.
#![allow(dead_code)]
use orchardhand::control::tree::{Orientation, RawElement, RawTree};
use serde_json::Value;
use std::process::Output;
/// The outcome, the code of the reason and the exit code.
pub fn end(output: &Output) -> (String, String, i32) {
    let told: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&output.stderr)));
    let text = |part: &Value| part.as_str().unwrap_or_default().to_owned();
    (
        text(&told["outcome"]),
        text(&told["reason"]["code"]),
        output.status.code().unwrap(),
    )
}

pub fn ended(outcome: &str, code: &str, exit: i32) -> (String, String, i32) {
    (outcome.into(), code.into(), exit)
}

fn settings(airplane: bool, hidden: &str) -> RawTree {
    let row = |name: &str, id: &str, line: u8, value: &str, traits| RawElement {
        name: Some(name.into()),
        value: Some(value.into()),
        identifier: Some(format!("com.apple.settings.{id}")),
        frame: Some([20.0, 100.0 * f64::from(line), 350.0, 50.0]),
        traits: Some(traits),
        ..RawElement::default()
    };
    let airplane = if airplane { "1" } else { "0" };
    RawTree {
        size: Some((390.0, 844.0)),
        app_name: Some("Settings".into()),
        has_ids: true,
        elements: vec![
            row("Flugmodus", "airplaneMode", 1, airplane, 1 | 1 << 53),
            row("Allgemein", "general", 2, "", 1),
            row("Hidden switch", "somethingNew", 3, hidden, 1 | 1 << 53),
            row("Somebody", "primaryAppleAccount", 4, hidden, 1),
        ],
        has_ended: true,
        ..RawTree::default()
    }
}

pub fn shown(on: bool, detail: bool) -> RawTree {
    let mut t = settings(on, "0");
    t.orientation = Some(Orientation::Portrait);
    t.elements.truncate(2);
    t.elements[0].identifier = Some(
        if detail {
            "wifiSettings.powerToggle"
        } else {
            "com.apple.settings.wifi"
        }
        .into(),
    );
    if detail {
        t.elements[1].identifier = Some("BackButton".into());
    }
    for (i, e) in t.elements.iter_mut().enumerate() {
        e.handle = Some(vec![i as u8 + if detail { 1 } else { 5 }; 20]);
    }
    t
}

#[cfg(unix)]
pub fn voice(bin: &std::path::Path, script: &str) {
    use super::common::program::write_program;
    write_program(&bin.join("say"), script);
    // eSpeak lists the language in column two and accepts speech on stdin.
    let script = script
        .replace("[ \"$2\" = '?' ]", "[ \"${1%%=*}\" = '--voices' ]")
        .replace("en_US", "en")
        .replace("ko_KR", "ko");
    write_program(&bin.join("espeak-ng"), script);
}
