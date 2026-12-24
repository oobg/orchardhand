//! `ohand events --speak` with a pretend iPhone and a stand-in for the voice. The
//! real one cannot be found from here, so these tests make no sound.
#![cfg(unix)]

mod common;

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use common::{BANK, Fake, Folder, keep, ohand, run, text};
use orchardhand::control::Front;

const LONG: Duration = Duration::from_secs(600);

struct Listener(Child);

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// With only this folder in the way to programs.
fn listening(folder: &Folder) -> Command {
    let bin = folder.0.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let mut command = ohand(folder);
    command
        .env("PATH", &bin)
        .args(["events", "--speak"])
        .stdout(Stdio::null());
    command
}

/// Writes down the last thing it is told to say, and then does `rest`.
fn listen(folder: &Folder, rest: &str) -> Listener {
    listen_to(folder, rest, &folder.0.join("warnings"))
}

fn listen_to(folder: &Folder, rest: &str, warnings: &Path) -> Listener {
    let mut command = listening(folder);
    command.stderr(fs::File::create(warnings).unwrap());
    let said = folder.0.join("said");
    let script = format!(
        "#!/bin/sh\nfor words; do :; done\necho \"$words\" >> '{}'\n{rest}\n",
        said.display()
    );
    for name in ["say", "spd-say"] {
        let file = folder.0.join("bin").join(name);
        fs::write(&file, &script).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
    }
    Listener(command.spawn().unwrap())
}

fn said(folder: &Folder) -> String {
    fs::read_to_string(folder.0.join("said")).unwrap_or_default()
}

/// Does this again until it is heard, because the first ones can come too early.
async fn until_heard(folder: &Folder, words: &str, args: &[&str]) {
    let until = Instant::now() + Duration::from_secs(20);
    while !said(folder).contains(words) {
        assert!(Instant::now() < until, "{:?} in {}", words, said(folder));
        run(folder, args).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn says_the_end_of_commands_refusals_and_control() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let _listener = listen(&folder, "");
    until_heard(&folder, "one.", &["home"]).await;
    phone.at().front = Front::App(BANK.into());
    let picture = folder.0.join("now.png");
    let look = ["screen", "--image", picture.to_str().unwrap()];
    until_heard(&folder, "Refused. You protect this app.", &look).await;
    let out = run(&folder, &["take"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    until_heard(&folder, "You have control.", &["--version"]).await;
    run(&folder, &["give"]).await;
    until_heard(&folder, "You gave control back.", &["--version"]).await;
    let said = said(&folder);
    for secret in [BANK, "com.", "100."] {
        assert!(!said.contains(secret), "{said}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_command_waits_for_the_voice() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    // It speaks until this file is there.
    let end = folder.0.join("end");
    let speaks = format!(
        "while [ ! -e '{}' ]; do /bin/sleep 0.05; done",
        end.display()
    );
    let _listener = listen(&folder, &speaks);
    // "Done.", or "Working." on a slow computer. It says nothing else before the end.
    until_heard(&folder, ".", &["home"]).await;
    for args in [["home"], ["take"]] {
        let out = run(&folder, &args).await;
        assert!(out.status.success(), "{}", text(&out.stdout));
    }
    // A command that waits for the voice would only end once `ohand events` has given
    // the voice up, and that is told.
    let warned = fs::read_to_string(folder.0.join("warnings")).unwrap();
    assert_eq!(warned, "", "the commands ended first");
    // Control is told next, at once or after the sentence that cannot be cut.
    fs::write(&end, "").unwrap();
    until_heard(&folder, "You have control.", &["--version"]).await;
    assert_eq!(said(&folder).lines().count(), 2, "{}", said(&folder));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_voice_is_told_once() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let warnings = folder.0.join("warnings");
    let _listener = listen_to(&folder, "exit 1", &warnings);
    until_heard(&folder, "one.", &["home"]).await;
    run(&folder, &["take"]).await;
    until_heard(&folder, "You have control.", &["--version"]).await;
    let warned = fs::read_to_string(warnings).unwrap();
    assert_eq!(warned.matches("does not work").count(), 1, "{warned}");
}

#[tokio::test(flavor = "multi_thread")]
async fn says_which_voice_is_missing() {
    let folder = Folder::new();
    let mut command = listening(&folder);
    let out = tokio::task::spawn_blocking(move || command.output().unwrap());
    let out = out.await.unwrap();
    assert_eq!(out.status.code(), Some(1));
    let said = text(&out.stderr);
    assert!(said.contains("no voice for --speak"), "{said}");
}
