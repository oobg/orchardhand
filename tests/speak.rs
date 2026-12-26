//! What `ohand` says aloud, with a pretend iPhone and a stand-in for the voice. The
//! real one cannot be found from here, so these tests make no sound.
#![cfg(unix)]

mod common;

use std::{
    fs,
    future::pending,
    path::Path,
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

use common::{BANK, Fake, Folder, keep, ohand, program::write_program, run, terminal, text};
use orchardhand::{
    cli::{listening, question},
    control::{
        Fault, Front,
        tree::{RawElement, RawTree},
    },
    serve::{
        handover,
        journal::{self, Kind},
        state::Store,
    },
};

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
    listening_with(folder, "--speak")
}

fn listening_with(folder: &Folder, speak: &str) -> Command {
    let bin = folder.0.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let mut command = ohand(folder);
    command
        .env("PATH", &bin)
        .args(["events", speak])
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
        write_program(&file, &script);
    }
    Listener(command.spawn().unwrap())
}

/// Speaks until there is a file called `end`. When a test ends in any other way, nobody
/// stops the voice, so it also ends with the folder, and after about half a minute.
fn speaks_long(folder: &Folder) -> String {
    format!(
        "cd '{}' || exit\necho $$ > voice\nleft=600\n\
         while [ -e voice ] && [ ! -e end ] && [ $left -gt 0 ]\n\
         do left=$((left - 1)); /bin/sleep 0.05; done",
        folder.0.display()
    )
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
async fn says_what_agents_do_through_the_server() {
    let folder = Folder::new();
    let store = Store::open(&folder.0).unwrap();
    let _serving = handover::serve(&store).unwrap();
    let _listener = listen(&folder, "");
    let until = Instant::now() + Duration::from_secs(20);
    // The first ones can come before it listens.
    while !said(&folder).contains("tapped") {
        assert!(Instant::now() < until, "{}", said(&folder));
        journal::write(
            &store,
            Kind::Action,
            "CONNECTION",
            "NAME",
            "iphone_tap",
            "sent",
        );
        journal::write(
            &store,
            Kind::Other,
            "id",
            "NAME",
            "iphone_read_screen",
            "ok",
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    journal::write(
        &store,
        Kind::Other,
        "CONNECTION",
        "NAME",
        "iphone_tap",
        "not_sent",
    );
    until_heard(&folder, "was not sent.", &["--version"]).await;
    let said = said(&folder);
    for hidden in ["NAME", "iphone", "CONNECTION"] {
        assert!(!said.contains(hidden), "{said}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_locked_or_silent_iphone_gets_a_first_step() {
    for (language, locked, silent) in [
        (
            "--speak=en",
            "Refused. The iPhone is locked. Unlock it to continue.",
            "No reply from the iPhone. Run ohand status.",
        ),
        (
            "--speak=ko",
            "거절했습니다. 아이폰이 잠겨 있습니다. 계속하려면 직접 잠금을 푸세요.",
            "아이폰에서 답이 없습니다. ohand status 명령을 실행하세요.",
        ),
    ] {
        let (phone, folder) = (Fake::new(), Folder::new());
        let _keeping = keep(&folder, &phone, LONG).await;
        let mut command = listening_with(&folder, language);
        let script = format!(
            "#!/bin/sh\nif [ \"$2\" = '?' ]; then echo 'Yuna  ko_KR  # x'; exit; fi\n\
             for words; do :; done\necho \"$words\" >> '{}'\n",
            folder.0.join("said").display()
        );
        for name in ["say", "spd-say"] {
            write_program(&folder.0.join("bin").join(name), &script);
        }
        let _listener = Listener(command.spawn().unwrap());
        phone.at().front = Front::Locked;
        until_heard(&folder, locked, &["screen"]).await;
        phone.at().front = Front::Home;
        phone.at().no_front = Some(Fault::Slow);
        assert!(!run(&folder, &["screen"]).await.status.success());
        until_heard(&folder, silent, &["--version"]).await;
        phone.at().no_front = None;
        assert!(run(&folder, &["screen"]).await.status.success());
        assert_eq!(said(&folder).lines().next(), Some(locked));
    }
}

/// With the background process and while `ohand serve` runs.
#[tokio::test(flavor = "multi_thread")]
async fn says_that_there_is_a_question_and_not_which() {
    use std::io::Write;
    for is_served in [false, true] {
        let (phone, folder) = (Fake::new(), Folder::new());
        let store = Store::open(&folder.0).unwrap();
        let _serving = is_served.then(|| handover::serve(&store).unwrap());
        let _keeping = match is_served {
            true => None,
            false => Some(keep(&folder, &phone, LONG).await),
        };
        let preset = folder.0.join("presets/SECRET.json");
        fs::create_dir_all(preset.parent().unwrap()).unwrap();
        fs::write(&preset, include_str!("../src/cli/presets/calc.json")).unwrap();

        let printed = folder.0.join("printed");
        drop(listen(&folder, ""));
        fs::remove_file(folder.0.join("said")).ok();
        let mut command = listening(&folder);
        command
            .arg("--json")
            .stdout(fs::File::create(&printed).unwrap())
            .stderr(Stdio::null());
        let _listener = Listener(command.spawn().unwrap());

        let (mut ours, theirs) = terminal();
        let mut asks = ohand(&folder);
        asks.args(["preset", "remove", "SECRET"])
            .stdin(theirs.try_clone().unwrap())
            .stdout(Stdio::null())
            .stderr(theirs);
        let mut asks = Listener(asks.spawn().unwrap());
        // It is told while nobody has answered yet.
        until_heard(&folder, "There is a question. Answer it", &["--version"]).await;
        assert!(asks.0.try_wait().unwrap().is_none(), "it still asks");
        assert!(preset.exists(), "the news is no answer");
        ours.write_all(b"n\n").unwrap();
        let ended = tokio::task::spawn_blocking(move || asks.0.wait().unwrap());
        ended.await.unwrap();
        assert!(preset.exists());

        let printed = fs::read_to_string(printed).unwrap();
        assert_eq!(printed.matches("question.asked").count(), 1, "{printed}");
        for told in [printed, said(&folder)] {
            for secret in ["SECRET", "remove", "calc", "com."] {
                assert!(!told.contains(secret), "{told}");
            }
        }
    }
}

/// They said it once, so they need no `--speak`. Nothing else begins to speak.
#[tokio::test(flavor = "multi_thread")]
async fn speaks_by_itself_only_for_who_listens_and_only_in_a_terminal() {
    let folder = Folder::new();
    let store = Store::open(&folder.0).unwrap();
    let _serving = handover::serve(&store).unwrap();
    drop(listen(&folder, ""));
    fs::remove_file(folder.0.join("said")).ok();
    let events = |args: &[&str]| {
        let mut command = ohand(&folder);
        command
            .env("PATH", folder.0.join("bin"))
            .arg("events")
            .args(args);
        command
    };
    let at_terminal = |args: &[&str]| {
        let (ours, theirs) = terminal();
        let mut command = events(args);
        command
            .stdin(theirs.try_clone().unwrap())
            .stdout(theirs.try_clone().unwrap())
            .stderr(theirs);
        (Listener(command.spawn().unwrap()), ours)
    };
    // The first one said nothing about it yet.
    let mut before = at_terminal(&[]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    listening::save(&folder.0, true).unwrap();
    let mut quiet = [at_terminal(&["--no-speak"]), at_terminal(&["--json"])];
    let printed = folder.0.join("printed");
    let mut piped = events(&[]);
    piped
        .stdin(Stdio::null())
        .stdout(fs::File::create(&printed).unwrap())
        .stderr(Stdio::null());
    let mut piped = Listener(piped.spawn().unwrap());
    // Something to tell for all of them.
    let dir = folder.0.clone();
    let asking = tokio::spawn(async move { question::waiting(&dir, pending::<()>()).await });
    let until = Instant::now() + Duration::from_secs(20);
    while !fs::read_to_string(&printed)
        .unwrap()
        .contains("question.asked")
    {
        assert!(Instant::now() < until);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(said(&folder), "");
    for (listener, _) in std::iter::once(&mut before).chain(&mut quiet) {
        assert!(listener.0.try_wait().unwrap().is_none());
    }
    assert!(piped.0.try_wait().unwrap().is_none());
    drop((before, quiet, piped));

    let _listener = at_terminal(&[]);
    let until = Instant::now() + Duration::from_secs(20);
    while said(&folder).is_empty() {
        assert!(Instant::now() < until, "it is silent");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    asking.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn no_command_waits_for_the_voice() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let _listener = listen(&folder, &speaks_long(&folder));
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
    fs::write(folder.0.join("end"), "").unwrap();
    until_heard(&folder, "You have control.", &["--version"]).await;
    assert_eq!(said(&folder).lines().count(), 2, "{}", said(&folder));
}

#[tokio::test(flavor = "multi_thread")]
async fn no_voice_stays_after_a_test() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let listener = listen(&folder, &speaks_long(&folder));
    until_heard(&folder, ".", &["home"]).await;
    // Written right after the words.
    let mut voice = String::new();
    let until = Instant::now() + Duration::from_secs(10);
    while !voice.ends_with('\n') {
        assert!(Instant::now() < until, "there is no voice");
        tokio::time::sleep(Duration::from_millis(20)).await;
        voice = fs::read_to_string(folder.0.join("voice")).unwrap_or_default();
    }
    let is_there = || {
        let ps = Command::new("/bin/ps").args(["-p", voice.trim()]).output();
        ps.unwrap().status.success()
    };
    // Killed, so it cannot stop the voice.
    drop(listener);
    assert!(is_there());
    drop(folder);
    let until = Instant::now() + Duration::from_secs(10);
    while is_there() {
        assert!(Instant::now() < until, "the voice still runs");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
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

/// The printed lines stay as they are for programs.
#[tokio::test(flavor = "multi_thread")]
async fn speaks_korean_when_asked_and_english_without_such_a_voice() {
    let speaks = async |voices: &str, wanted: &str| {
        let (phone, folder) = (Fake::new(), Folder::new());
        let _keeping = keep(&folder, &phone, LONG).await;
        let mut command = listening_with(&folder, "--speak=ko");
        let bin = folder.0.join("bin");
        let script = format!(
            "#!/bin/sh\nif [ \"$2\" = '?' ]; then echo '{voices}'; exit; fi\n\
             echo \"$*\" >> '{}'\n",
            folder.0.join("said").display()
        );
        for name in ["say", "spd-say"] {
            let file = bin.join(name);
            write_program(&file, &script);
        }
        let (warnings, printed) = (folder.0.join("warnings"), folder.0.join("printed"));
        command
            .stderr(fs::File::create(&warnings).unwrap())
            .stdout(fs::File::create(&printed).unwrap());
        let _listener = Listener(command.spawn().unwrap());
        until_heard(&folder, wanted, &["home"]).await;
        let printed = fs::read_to_string(printed).unwrap();
        assert!(printed.is_ascii() && !printed.is_empty(), "{printed}");
        (said(&folder), fs::read_to_string(warnings).unwrap())
    };
    let (said, warned) = speaks("Yuna  ko_KR  # x", "했습니다.").await;
    assert!(
        said.contains("-v Yuna") || said.contains("--language ko"),
        "{said}"
    );
    assert!(
        !said.contains("one.") && warned.is_empty(),
        "{said} {warned}"
    );
    if cfg!(target_os = "macos") {
        let (said, warned) = speaks("Samantha  en_US  # x", "one.").await;
        assert!(!said.contains("했습니다"), "{said}");
        assert_eq!(warned.matches("no Korean").count(), 1, "{warned}");
    }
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

/// Reads the screen aloud, and gives what it printed and what the voice was given: the
/// arguments in `<>`, and its input.
async fn reads_aloud(folder: &Folder, summary: &str, voice: &str) -> (Output, String) {
    let bin = folder.0.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = format!(
        "#!/bin/sh\nif [ \"$2\" = '?' ]; then echo 'Yuna  ko_KR  # x'; exit; fi\n\
         {{ for words; do echo \"<$words>\"; done\n\
         while IFS= read -r line; do echo \"$line\"; done; echo \"$line\"; }} >> '{}'\n{voice}\n",
        folder.0.join("said").display()
    );
    for name in ["say", "spd-say"] {
        let file = bin.join(name);
        write_program(&file, &script);
    }
    let mut command = ohand(folder);
    command
        .env("PATH", &bin)
        .env("LC_ALL", "en_US.UTF-8")
        .args(["screen", summary, "--speak"]);
    let out = tokio::task::spawn_blocking(move || command.output().unwrap());
    (out.await.unwrap(), said(folder))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_summary_is_read_aloud() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let (out, said) = reads_aloud(&folder, "--summary", "").await;
    let printed = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(printed.contains("Its number is"), "{printed}");
    assert!(said.contains("The app is \"Notes\"."), "{said}");
    assert!(said.contains("button \"Save\""), "{said}");
    assert!(!said.contains("Its number is"), "{said}");
    assert!(!said.contains("ko") && !said.contains("Yuna"), "{said}");
    // Only for the ear.
    assert!(said.contains("Text ends, "), "{said}");
    let begins = said.matches("App text, ").count();
    assert_eq!(said.matches("Text ends, ").count(), begins, "{said}");
    assert!(!printed.contains("pp text, "), "{printed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_korean_summary_gets_a_korean_voice() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let (out, said) = reads_aloud(&folder, "--summary=ko", "").await;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(said.contains("앱은 \"Notes\"입니다."), "{said}");
    assert!(said.contains("글 끝, "), "{said}");
    assert!(said.contains("<Yuna>") || said.contains("<ko>"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn names_reach_the_voice_only_as_words() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().tree = Some(RawTree {
        app_name: Some("--output [[volm 0]] $HOME".into()),
        elements: vec![RawElement::default()],
        ..RawTree::default()
    });
    let (_, said) = reads_aloud(&folder, "--summary", "").await;
    assert!(
        said.contains("The app is \"--output   volm 0   $HOME\"."),
        "{said}"
    );
    assert!(!said.contains("<--output"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_said_when_the_screen_was_not_read() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().front = Front::App(BANK.into());
    let (out, said) = reads_aloud(&folder, "--summary", "").await;
    assert_ne!(out.status.code(), Some(0));
    assert!(
        said.contains("The screen was not read. You protect this app."),
        "{said}"
    );
    assert!(!said.contains(BANK) && !said.contains("Save"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_summary_that_was_not_said_is_a_failure() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let (out, _) = reads_aloud(&folder, "--summary", "exit 1").await;
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("The app is"));
    assert!(text(&out.stderr).contains("does not work"));
}
