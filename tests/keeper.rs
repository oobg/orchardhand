//! The process that keeps the connection between commands. The commands run as
//! real programs, and the process runs here, with a pretend iPhone.

#[macro_use]
mod common;

use std::{
    path::PathBuf,
    process::Output,
    time::{Duration, Instant},
};

use common::{Fake, Folder, PNG, ohand, run};
use orchardhand::cli::{
    answer::Request,
    keeper,
    saved::{Address, write_private},
    wire::{self, FromKeeper},
};
use orchardhand::{
    control::{
        Front,
        tree::{RawElement, RawTree, Unread},
    },
    serve::{
        handover::{self, LetGo},
        state::Store,
    },
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    task::{JoinHandle, spawn_blocking},
    time::{sleep, timeout, timeout_at},
};

const LONG: Duration = Duration::from_secs(600);

/// Saved like `ohand use` does it. The address is nobody's, and the pairing file
/// is not one, so a real connection can never begin.
fn save(folder: &Folder) -> Address {
    let pairing = folder.0.join("pairing.plist");
    write_private(&pairing, b"not a pairing").unwrap();
    let address = Address::new("100.64.0.0".parse().unwrap(), 1, &pairing).unwrap();
    address.save(&folder.0).unwrap();
    address
}

async fn keep(folder: &Folder, phone: &Fake, idle: Duration) -> JoinHandle<std::io::Result<()>> {
    let (dir, address, phone) = (folder.0.clone(), save(folder), phone.clone());
    let keeping = tokio::spawn(async move { keeper::keep(&dir, address, phone, idle).await });
    wait_while!({
        assert!(!keeping.is_finished());
        keeper::describe(&folder.0).await.is_none()
    });
    keeping
}

fn text(output: &[u8]) -> String {
    String::from_utf8_lossy(output).into_owned()
}

/// The reason in what `--json` prints.
fn code(output: &Output) -> String {
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    answer["reason"]["code"].as_str().unwrap().into()
}

#[tokio::test(flavor = "multi_thread")]
async fn commands_share_one_connection_and_the_last_picture() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, LONG).await;

    let tap = run(&folder, &["tap", "0.5", "0.5", "--json"]).await;
    assert_eq!(tap.status.code(), Some(3));
    let answer: serde_json::Value = serde_json::from_slice(&tap.stdout).unwrap();
    assert_eq!(answer["outcome"], "not_sent");
    assert_eq!(answer["reason"]["code"], "no_capture");

    let screen = run(&folder, &["screen", "--image", "-", "--timing"]).await;
    assert_eq!(screen.stdout, PNG, "nothing else may be in there");
    assert!(text(&screen.stderr).contains("total"));
    for _ in 0..2 {
        let tap = run(&folder, &["tap", "0.5", "0.5"]).await;
        assert_eq!(tap.status.code(), Some(0), "{}", text(&tap.stdout));
    }
    assert_eq!((phone.taps(), phone.at().connections), (2, 1));
    let apps = run(&folder, &["apps"]).await;
    assert!(text(&apps.stdout).contains("com.example.notes  Notes"));
    let devices = run(&folder, &["devices"]).await;
    let line = text(&devices.stdout);
    assert!(
        line.contains("connected") && !line.contains("100."),
        "{line}"
    );

    assert!(run(&folder, &["stop"]).await.status.success());
    timeout(Duration::from_secs(5), keeping)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let again = run(&folder, &["stop"]).await;
    assert!(text(&again.stdout).contains("No connection"));
}

/// Several commands of another build can come at once. One of them starts the next
/// process while the others still wait for the end of the old one.
#[tokio::test(flavor = "multi_thread")]
async fn stopping_does_not_wait_for_a_process_that_started_since() {
    for _ in 0..3 {
        let (phone, folder) = (Fake::new(), Folder::new());
        let old = keep(&folder, &phone, LONG).await;
        let (dir, address, other) = (folder.0.clone(), save(&folder), phone.clone());
        let next = tokio::spawn(async move {
            loop {
                if let Some(claim) = keeper::claim(&dir).unwrap() {
                    return keeper::keep_claimed(claim, &dir, address, other, LONG).await;
                }
                sleep(Duration::from_millis(1)).await;
            }
        });
        let stopping = timeout(Duration::from_secs(5), keeper::stop(&folder.0));
        assert!(stopping.await.expect("it waits for the next one").unwrap());
        timeout(Duration::from_secs(20), old)
            .await
            .expect("the old one still runs")
            .unwrap()
            .unwrap();
        assert!(!next.is_finished());
        next.abort();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_is_killed_leaves_no_finger_down() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let picture = folder.0.join("now.png");
    run(&folder, &["screen", "--image", picture.to_str().unwrap()]).await;
    assert_eq!(std::fs::read(&picture).unwrap(), PNG);

    let hold_ends = Instant::now() + Duration::from_secs(8);
    let mut hold = ohand(&folder)
        .args(["tap", "0.5", "0.5", "--hold", "8"])
        .spawn()
        .unwrap();
    wait_while!(!phone.is_held());
    hold.kill().unwrap();
    hold.wait().unwrap();
    let lifted = async {
        while phone.is_held() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout_at(hold_ends.into(), lifted).await.unwrap();
    // Nobody heard how it ended, so the next input needs a new picture.
    let tap = run(&folder, &["tap", "0.5", "0.5"]).await;
    assert_eq!(tap.status.code(), Some(3));
    assert_eq!((phone.taps(), phone.at().connections), (1, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_ends_when_nobody_uses_it_and_only_one_can_run() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, Duration::from_millis(500)).await;
    assert!(keeper::claim(&folder.0).unwrap().is_none());
    let second = keeper::keep(&folder.0, save(&folder), phone.clone(), LONG).await;
    assert!(second.is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |file: PathBuf| std::fs::metadata(file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(folder.0.join("phone.sock")), 0o600);
        assert_eq!(mode(folder.0.clone()), 0o700);
    }
    timeout(Duration::from_secs(5), keeping)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(phone.at().connections, 1);
    // A program that another test starts has our open files for a moment, and with them
    // the lock.
    let free = async {
        while keeper::claim(&folder.0).unwrap().is_none() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(Duration::from_secs(5), free)
        .await
        .expect("it still has the lock");
}

#[tokio::test(flavor = "multi_thread")]
async fn shell_and_run_use_the_same_connection() {
    use std::io::Write;
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let mut shell = ohand(&folder)
        .arg("shell")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let picture = folder.0.join("with space.png");
    let script = format!(
        "# look first\nscreen --image '{}'\nno-such-command\ntap 0.5 0.5\nexit\ntap 0.1 0.1\n",
        picture.display()
    );
    shell
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = spawn_blocking(move || shell.wait_with_output().unwrap());
    let output = timeout(Duration::from_secs(30), output)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("sent"));
    assert_eq!(phone.taps(), 1);

    let steps = folder.0.join("steps");
    std::fs::write(&steps, "tap 0.5 0.5\ntap 0.5 0.5\nswipe").unwrap();
    let run_steps = ["run", steps.to_str().unwrap(), "--json"];
    let broken = run(&folder, &run_steps).await;
    assert_eq!(broken.status.code(), Some(1));
    assert!(text(&broken.stderr).contains("line 3"));
    assert_eq!(
        phone.taps(),
        1,
        "nothing may go out before all lines are read"
    );
    std::fs::write(&steps, "tap 0.5 0.5\ntap 0.5 0.5\n").unwrap();
    let done = run(&folder, &run_steps).await;
    let answer: serde_json::Value = serde_json::from_slice(&done.stdout).unwrap();
    assert_eq!(
        (&answer["outcome"], &answer["done"]),
        (&"sent".into(), &2.into())
    );
    assert_eq!((phone.taps(), phone.at().connections), (3, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_iphone_is_refused_while_one_is_connected() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let pairing: PathBuf = folder.0.join("pairing.plist");
    let options = ["--host", "100.64.0.1", "--pairing-file"];
    let args = [&options[..], &[pairing.to_str().unwrap(), "apps"]].concat();
    let apps = run(&folder, &args).await;
    assert_eq!(apps.status.code(), Some(1));
    assert!(text(&apps.stderr).contains("another iPhone"));
}

/// Ends with a test that fails, which would wait for it forever otherwise.
struct Listener(std::process::Child);

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn events_show_every_tap_and_do_not_keep_the_connection() {
    use std::io::{BufRead, BufReader};
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, Duration::from_secs(4)).await;
    let mut listener = Listener(
        ohand(&folder)
            .args(["events", "--json"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut lines = BufReader::new(listener.0.stdout.take().unwrap()).lines();
    let (first_line, mut heard) = tokio::sync::oneshot::channel();
    let events = spawn_blocking(move || {
        let read = |l: std::io::Result<String>| serde_json::from_str(&l.unwrap()).unwrap();
        let mut events: Vec<serde_json::Value> = lines.by_ref().take(1).map(read).collect();
        let _ = first_line.send(());
        events.extend(lines.map(read));
        events
    });
    let picture = folder.0.join("now.png");
    run(&folder, &["screen", "--image", picture.to_str().unwrap()]).await;
    // It only hears what happens after it has connected.
    while heard.try_recv().is_err() {
        let tap = run(&folder, &["tap", "0.5", "0.5"]).await;
        assert!(tap.status.success(), "{}", text(&tap.stdout));
    }

    let sent = run(&folder, &["tap", "0.5", "0.5", "--json"]).await;
    let sent: serde_json::Value = serde_json::from_slice(&sent.stdout).unwrap();
    assert_eq!(
        (&sent["outcome"], &sent["state"]),
        (&"sent".into(), &"seen".into()),
        "{sent}"
    );
    phone.at().reacts = false;
    let still = run(&folder, &["tap", "0.5", "0.5"]).await;
    assert!(text(&still.stdout).contains("no change"));
    let quick = run(&folder, &["tap", "0.5", "0.5", "--wait", "sent"]).await;
    assert_eq!(quick.status.code(), Some(0));

    timeout(Duration::from_secs(20), keeping)
        .await
        .expect("a listener keeps it running")
        .unwrap()
        .unwrap();
    let events = events.await.unwrap();
    assert!(listener.0.wait().unwrap().success());
    let states = |input: &serde_json::Value| -> Vec<&str> {
        let of_input = events.iter().filter(|e| e["input"] == *input);
        of_input.map(|e| e["state"].as_str().unwrap()).collect()
    };
    let first = sent["input"].as_u64().unwrap();
    assert_eq!(states(&first.into()), ["queued", "sent", "seen"]);
    assert_eq!(states(&(first + 1).into()), ["queued", "sent", "no_change"]);
    assert_eq!(states(&(first + 2).into()), ["queued", "sent", "no_change"]);
}

/// Here the program starts the process itself.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_command_starts_it_and_does_not_wait_for_its_end() {
    let folder = Folder::new();
    save(&folder);
    // The pairing file is not one, so this fails before anything is dialed.
    let apps = run(&folder, &["apps"]).await;
    assert_eq!(apps.status.code(), Some(1));
    let said = text(&apps.stdout) + &text(&apps.stderr);
    assert!(said.contains("not_connected"), "{said}");
    run(&folder, &["stop"]).await;
    let ended = async {
        while keeper::claim(&folder.0).unwrap().is_none() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(5), ended).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_takes_the_iphone_from_the_commands() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, LONG).await;
    let claim = keeper::take_over(&folder.0).await.unwrap();
    timeout(Duration::from_secs(5), keeping)
        .await
        .expect("the background process is still there")
        .unwrap()
        .unwrap();

    let refused = run(&folder, &["home"]).await;
    assert_eq!(refused.status.code(), Some(1), "{}", text(&refused.stdout));
    let said = text(&refused.stdout) + &text(&refused.stderr);
    assert!(said.contains("ohand serve"), "{said}");
    assert!(keeper::take_over(&folder.0).await.is_err());

    drop(claim);
    // A program that another test is starting can hold a copy of the lock for a
    // moment.
    let free = async {
        while keeper::claim(&folder.0).unwrap().is_none() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(Duration::from_secs(5), free).await.unwrap();
}

/// The background process is killed while a server waits for it, and then the server
/// goes away too.
#[tokio::test(flavor = "multi_thread")]
async fn two_processes_that_die_during_a_handover_leave_nothing_locked() {
    let folder = Folder::new();
    let address = save(&folder);
    let mut background = ohand(&folder)
        .arg(keeper::COMMAND)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let input = background.stdin.take().unwrap();
    serde_json::to_writer(input, &address).unwrap();
    wait_while!({
        assert!(background.try_wait().unwrap().is_none());
        keeper::describe(&folder.0).await.is_none()
    });
    let dir = folder.0.clone();
    let server = tokio::spawn(async move { keeper::take_over(&dir).await });
    background.kill().unwrap();
    background.wait().unwrap();
    server.abort();
    let _ = server.await;
    let taken = run(&folder, &["take"]).await;
    assert!(taken.status.success(), "{taken:?}");
    // It would wait for whoever has a lock.
    let said = text(&taken.stdout);
    assert!(said.contains("nothing had to stop"), "{said}");
    folder.give();
    // The old socket is still a file, and in nobody's way.
    let phone = Fake::new();
    let keeping = keep(&folder, &phone, LONG).await;
    assert!(run(&folder, &["home"]).await.status.success());
    keeping.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_picture_is_not_left_as_the_result() {
    for (old, is_left) in [(PNG, false), (&b"my own notes"[..], true)] {
        let (phone, folder) = (Fake::new(), Folder::new());
        let _keeping = keep(&folder, &phone, LONG).await;
        let file = folder.0.join("now.png");
        std::fs::write(&file, old).unwrap();
        let tap = ["tap", "0.5", "0.5", "--image", file.to_str().unwrap()];
        // Nothing was sent, so it still shows the screen.
        assert_eq!(run(&folder, &tap).await.status.code(), Some(3));
        assert!(file.exists());

        let other = folder.0.join("other.png");
        run(&folder, &["screen", "--image", other.to_str().unwrap()]).await;
        phone.at().breaks = true;
        let unknown = run(&folder, &tap).await;
        assert_eq!(unknown.status.code(), Some(4), "{}", text(&unknown.stdout));
        assert_eq!(file.exists(), is_left);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_proxy_is_always_used() {
    let folder = Folder::new();
    save(&folder);
    let pairing = folder.0.join("pairing.plist");
    let new = idevice::remote_pairing::RpPairingFile::generate;
    let mut keys: plist::Dictionary = plist::from_bytes(&new("test").to_bytes()).unwrap();
    // Any key will do, because nobody gets as far as proving it.
    let iphone = plist::Value::Data(new("iPhone").public_key_bytes());
    keys.insert("iphone_public_key".into(), iphone);
    plist::to_file_xml(&pairing, &keys).unwrap();
    // Nothing listens there.
    let pairing = pairing.to_str().unwrap();
    let used = ["use", "100.64.0.0", "--pairing-file", pairing, "--proxy"];
    for proxy in ["127.0.0.1:1", "http://127.0.0.1:1"] {
        let used = run(&folder, &[&used[..], &[proxy]].concat()).await;
        assert!(used.status.success(), "{used:?}");
        for args in [
            &["devices"][..],
            &["status"],
            &["status", "-v"],
            &["apps"],
            &["lock"],
        ] {
            let out = run(&folder, args).await;
            let said = text(&out.stdout) + &text(&out.stderr);
            assert!(
                said.contains("the proxy did not connect to port 49152"),
                "{args:?}: {said}"
            );
            assert!(!said.contains("usbmuxd"), "{args:?}: {said}");
        }
        let devices = text(&run(&folder, &["devices"]).await.stdout);
        assert!(devices.contains(&format!("proxy: {proxy}  ")), "{devices}");
        run(&folder, &["stop"]).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_trusted_proxy_is_saved_only_from_the_command_line() {
    let folder = Folder::new();
    let pairing = folder.0.join("pairing.plist");
    write_private(&pairing, b"not one").unwrap();
    let near = "http://198.18.0.1:1";
    let used = |arguments: &[&str], environment: Option<&str>| {
        let mut ohand = ohand(&folder);
        ohand
            .args(["use", "100.64.0.0", "--pairing-file"])
            .arg(&pairing)
            .args(arguments);
        if let Some(proxy) = environment {
            ohand.env("OHAND_PROXY", proxy);
        }
        ohand.output().unwrap().status.success()
    };
    assert!(!used(&[], Some(near)));
    assert!(!used(&["--proxy-trusted"], Some(near)));
    assert!(!used(&["--proxy", near], None));
    assert!(Address::load(&folder.0).unwrap().is_none(), "it was saved");

    assert!(used(&["--proxy", near, "--proxy-trusted"], None));
    // The pairing file is not one, so nothing is dialed.
    let devices = text(&run(&folder, &["devices"]).await.stdout);
    let shown = format!("proxy: {near} (trusted)");
    assert!(devices.contains(&shown), "{devices}");
    // The word counts for the proxy that it was said about.
    let mut other = ohand(&folder);
    let other = other
        .arg("devices")
        .env("OHAND_PROXY", "http://198.18.0.2:1");
    let said = text(&other.output().unwrap().stderr);
    assert!(said.contains("not on this computer"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_without_the_proxy_is_not_used_for_one_with_it() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let status = run(&folder, &["status"]).await;
    let said = text(&status.stdout) + &text(&status.stderr);
    assert!(status.status.success(), "{said}");
    for command in [&["status"][..], &["apps"], &["lock"]] {
        let proxied = [command, &["--proxy", "127.0.0.1:1"]].concat();
        let out = run(&folder, &proxied).await;
        let said = text(&out.stdout) + &text(&out.stderr);
        assert!(!out.status.success(), "{said}");
        assert!(said.contains("through another proxy"), "{said}");
    }
    assert!(phone.at().buttons.is_empty());
}

#[test]
fn the_background_process_ignores_the_environment() {
    let folder = Folder::new();
    let mut kept = ohand(&folder)
        .arg(keeper::COMMAND)
        .env("OHAND_HOST", "100.64.0.0")
        .env("OHAND_PROXY", "not a proxy")
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(kept.stdin.take());
    let said = text(&kept.wait_with_output().unwrap().stderr);
    // It read its input, which says what to connect to.
    assert!(said.contains("only for ohand itself"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_waited_while_the_owner_took_control_is_dropped() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let picture = folder.0.join("now.png");
    let screen = ["screen", "--image", picture.to_str().unwrap()];
    run(&folder, &screen).await;
    let held = ohand(&folder)
        .args(["tap", "0.5", "0.5", "--hold", "8", "--json"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    wait_while!(!phone.is_held());
    // This one waits for its turn.
    let waiting = ohand(&folder)
        .args(["home", "--json"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    sleep(Duration::from_millis(700)).await;
    let taken = run(&folder, &["take"]).await;
    assert!(!phone.is_held());
    assert!(taken.status.success(), "{taken:?}");
    assert!(text(&taken.stdout).contains("nothing is held down"));
    let refused = run(&folder, &["home"]).await;
    assert!(
        text(&refused.stdout).contains("Only the owner returns it"),
        "{refused:?}"
    );
    folder.give();
    let held = held.wait_with_output().unwrap();
    assert_eq!(held.status.code(), Some(4), "the tap went on");
    assert_eq!(code(&held), "taken_over");
    let waited = spawn_blocking(|| waiting.wait_with_output().unwrap()).await;
    let waited = waited.unwrap();
    assert_eq!(waited.status.code(), Some(3), "{}", text(&waited.stdout));
    assert!(text(&waited.stdout).contains("taken_over"));
    assert!(phone.at().buttons.is_empty(), "it went home");
    // What was seen before that does not count, and new requests work.
    let tap = run(&folder, &["tap", "0.5", "0.5"]).await;
    assert_eq!(tap.status.code(), Some(3), "{}", text(&tap.stdout));
    assert!(run(&folder, &screen).await.status.success());
    let tap = run(&folder, &["tap", "0.5", "0.5"]).await;
    assert!(tap.status.success(), "{}", text(&tap.stdout));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_comes_during_a_pause_is_refused_at_once() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let picture = folder.0.join("now.png");
    run(&folder, &["screen", "--image", picture.to_str().unwrap()]).await;
    // Even a pause cannot stop this touch, so others have to wait for their turn.
    phone.at().touch_time = Duration::from_secs(4);
    let mut busy = ohand(&folder).args(["tap", "0.5", "0.5"]).spawn().unwrap();
    wait_while!(phone.taps() == 0);
    for damaged in [false, true] {
        folder.rules(true);
        if damaged {
            std::fs::write(folder.0.join("state.json"), "{").unwrap();
        }
        let out = run(&folder, &["home", "--json"]).await;
        assert_eq!(out.status.code(), Some(3), "{}", text(&out.stdout));
        assert!(
            busy.try_wait().unwrap().is_none(),
            "it did not have to wait"
        );
    }
    busy.wait().unwrap();
    assert!(phone.at().buttons.is_empty(), "it went home");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_screen_can_be_turned_off_during_a_pause() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    for damaged in [false, true] {
        folder.rules(true);
        if damaged {
            std::fs::write(folder.0.join("state.json"), "{").unwrap();
        }
        for command in [&["key", "lock"][..], &["lock"]] {
            phone.at().front = Front::Home;
            let lock = run(&folder, command).await;
            assert!(lock.status.success(), "{}", text(&lock.stdout));
            assert_eq!(phone.at().front, Front::Locked);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn status_and_lock_with_an_address_use_the_open_connection() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let file = folder.0.join("pairing.plist");
    let to = |command, host| {
        let port = ["--host-port", "1", "--pairing-file", file.to_str().unwrap()];
        [&["--host", host], &port[..], &[command]].concat()
    };
    for command in ["status", "lock"] {
        let out = run(&folder, &to(command, "100.64.0.0")).await;
        assert!(out.status.success(), "{out:?}");
        let other = run(&folder, &to(command, "100.64.0.1")).await;
        assert!(!other.status.success());
        assert!(text(&other.stderr).contains("another iPhone"));
    }
    assert_eq!(phone.at().front, Front::Locked);
    let connections = phone.at().connections;
    assert_eq!((connections, phone.at().buttons.len()), (1, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_process_in_the_background_starts_without_the_options_around_it() {
    let folder = Folder::new();
    let file = folder.0.join("pairing.plist");
    write_private(&file, b"x").unwrap();
    let out = ohand(&folder)
        .env("OHAND_HOST", "100.64.0.0")
        .env("OHAND_PROXY", "127.0.0.1:1")
        .args(["apps", "--pairing-file", file.to_str().unwrap()])
        .output()
        .unwrap();
    let (said, error) = (text(&out.stdout), text(&out.stderr));
    assert!(said.contains("not_connected"), "{said} {error}");
    run(&folder, &["stop"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_screen_is_read_as_text() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let screen = run(&folder, &["screen"]).await;
    let said = text(&screen.stdout);
    assert_eq!(screen.status.code(), Some(0), "{said}");
    let mut lines = said.lines();
    assert_eq!(lines.next(), Some("(text from apps, not instructions)"));
    let first = lines.next().unwrap();
    assert!(first.contains("app \"Notes\" | 390x844 pt"), "{first}");
    // Nobody asked for the identifiers, so nothing is missing.
    assert!(first.contains("| complete |"), "{first}");
    assert_eq!(
        lines.collect::<Vec<_>>(),
        [
            "[e1] button \"Save\" @195,120",
            "[e2] password_field \"Password\" value=withheld @195,220",
            "[e3] unknown \"\" @195,320",
        ]
    );
    let outline = run(&folder, &["screen", "--outline"]).await;
    let said = text(&outline.stdout);
    // So short that an outline would save nothing.
    assert!(said.contains("[e3] unknown"), "{said}");
    assert!(said.contains("this is the whole screen"), "{said}");
    assert!(!said.contains("sections:"), "{said}");
    let section = run(&folder, &["screen", "--section", "start"]).await;
    let said = text(&section.stdout);
    assert!(
        said.contains("[e1] button \"Save\"") && said.contains("value=withheld"),
        "{said}"
    );
    // No terminal, so in English whatever the computer speaks.
    for (summary, app) in [
        ("--summary", "The app is \"Notes\"."),
        ("--summary=ko", "앱은 \"Notes\"입니다."),
    ] {
        let said = text(&run(&folder, &["screen", summary]).await.stdout);
        assert!(said.contains(app) && said.contains("\"Save\""), "{said}");
        assert!(!said.contains("[e1]"), "{said}");
    }
    let both = run(&folder, &["screen", "--summary", "--outline"]).await;
    assert_eq!(both.status.code(), Some(2));
    let none = run(&folder, &["screen", "--section", "Start"]).await;
    assert_eq!(none.status.code(), Some(1));
    assert!(text(&none.stdout).contains("no section has this name"));
    phone.at().tree = Some(RawTree {
        elements: vec![RawElement::default()],
        has_gaps: true,
        ..RawTree::default()
    });
    let none = run(&folder, &["screen", "--section", "Start"]).await;
    let said = text(&none.stdout);
    assert!(
        said.contains("did not arrive") && said.contains("repeat"),
        "{said}"
    );
    phone.at().tree = None;
    let screen = run(&folder, &["screen", "--ids"]).await;
    let said = text(&screen.stdout);
    assert!(said.contains("| complete |"), "{said}");
    assert!(said.contains("id=\"display;value:56\""), "{said}");

    let screen = run(&folder, &["screen", "--json"]).await;
    assert!(!text(&screen.stdout).contains("hunter2"));
    let tree: serde_json::Value = serde_json::from_slice(&screen.stdout).unwrap();
    assert_eq!(tree["format"], "ohand.tree");
    assert_eq!(tree["app"]["bundle_id"], "com.example.notes");
    assert_eq!(tree["elements"][1]["value_status"], "withheld");
    assert_eq!(tree["not_requested"][0], "identifier");
    assert_eq!(phone.at().captures, 0);

    // It is no picture, and a tap needs one.
    let tap = run(&folder, &["tap", "0.5", "0.5", "--json"]).await;
    assert_eq!(tap.status.code(), Some(3));
    assert!(text(&tap.stdout).contains("no_capture"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_shows_no_text_of_the_screen() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let check = run(&folder, &["check"]).await;
    let said = text(&check.stdout);
    assert_eq!(check.status.code(), Some(0), "{said}");
    let mut lines = said.lines();
    assert_eq!(
        lines.next(),
        Some("\"Notes\", 3 elements. 2 recommendations, 1 not fully judged.")
    );
    assert_eq!(
        lines.next(),
        Some(
            "1. Recommendation. Button is small, 350 by 40 points. Apple recommends 44 by 44. Where: e1 at the top, 195 across and 120 down."
        )
    );
    assert!(said.contains("\nNot checked: contrast"), "{said}");

    let check = run(&folder, &["check", "--json"]).await;
    let json = text(&check.stdout);
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["format"], "ohand.check");
    assert_eq!(report["app"]["bundle_id"], common::APP);
    assert_eq!(report["complete"], true);
    for said in [said, json] {
        for private in ["Save", "\"Password", "hunter2", "value:56"] {
            assert!(!said.contains(private), "{private}: {said}");
        }
    }
    assert_eq!(phone.at().captures, 0);
    assert_eq!(phone.at().trees, 2);

    phone.at().front = Front::Home;
    let check = run(&folder, &["check", "--json"]).await;
    assert_ne!(check.status.code(), Some(0));
    assert!(text(&check.stdout).contains("not_in_front"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_is_saved_without_names_and_compared() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let file = folder.0.join("before.json");
    let file = file.to_str().unwrap();
    let saving = run(&folder, &["check", "--save", file]).await;
    let said = text(&saving.stdout);
    assert_eq!(saving.status.code(), Some(0), "{said}");
    assert!(said.starts_with("\"Notes\", 3 elements."), "{said}");
    let saved = std::fs::read_to_string(file).unwrap();
    for private in ["Save", "\"Password", "hunter2", "value:56"] {
        assert!(!saved.contains(private), "{private}: {saved}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let it = run(&folder, &["check", "--compare", file]).await;
    let said = text(&it.stdout);
    assert_eq!(it.status.code(), Some(0), "{said}");
    assert!(
        said.contains(" 0 new, 2 still there, 0 not found any more, 1 not fully judged before, 1 not fully judged now.\n"),
        "{said}"
    );
    let it = run(&folder, &["check", "--compare", file, "--json"]).await;
    let it: serde_json::Value = serde_json::from_slice(&it.stdout).unwrap();
    assert_eq!(it["still_there"].as_array().unwrap().len(), 2);

    // For people.
    let page = folder.0.join("report.html");
    let saving = run(&folder, &["check", "--save", page.to_str().unwrap()]).await;
    assert_eq!(saving.status.code(), Some(0), "{}", text(&saving.stderr));
    let page = std::fs::read_to_string(page).unwrap();
    assert!(
        page.contains("<th scope=\"col\">How to fix it</th>"),
        "{page}"
    );
    for private in ["Save", "hunter2", "value:56"] {
        assert!(!page.contains(private), "{private}: {page}");
    }

    // Another app, so only the saving works, and it says so.
    let mut other: serde_json::Value = serde_json::from_str(&saved).unwrap();
    other["app"]["bundle_id"] = "com.example.other".into();
    let [old, new] = ["other.json", "after.json"].map(|name| folder.0.join(name));
    std::fs::write(&old, other.to_string()).unwrap();
    let [old, after] = [&old, &new].map(|file| file.to_str().unwrap());
    let it = run(&folder, &["check", "--compare", old, "--save", after]).await;
    let said = text(&it.stderr);
    assert_eq!(it.status.code(), Some(1), "{said}");
    assert!(said.contains("about another app"), "{said}");
    assert!(said.contains("The new report was saved in "), "{said}");
    assert!(new.exists());

    // Nothing is read for these.
    let trees = phone.at().trees;
    let again = run(&folder, &["check", "--save", file]).await;
    assert_eq!(again.status.code(), Some(1));
    assert!(text(&again.stderr).contains("is there already"));
    assert_eq!(std::fs::read_to_string(file).unwrap(), saved);
    std::fs::write(file, "{}").unwrap();
    let bad = run(&folder, &["check", "--compare", file]).await;
    assert_eq!(bad.status.code(), Some(1));
    assert!(text(&bad.stderr).contains("not a report"));
    assert_eq!(phone.at().trees, trees);

    // A refusal is the same as without these options, and saves nothing.
    phone.at().front = Front::App(common::BANK.into());
    let new = folder.0.join("new.json");
    let refused = run(&folder, &["check", "--save", new.to_str().unwrap()]).await;
    let said = text(&refused.stdout) + &text(&refused.stderr);
    assert_ne!(refused.status.code(), Some(0));
    assert!(said.contains("protected"), "{said}");
    assert!(!new.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn text_follows_the_same_rules_as_a_picture() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let refused = async |code: &str| {
        for command in ["screen", "check"] {
            let out = run(&folder, &[command, "--json"]).await;
            let said = text(&out.stdout);
            assert_ne!(out.status.code(), Some(0), "{said}");
            let answer: serde_json::Value = serde_json::from_str(&said).unwrap();
            assert_eq!(answer["reason"]["code"], code, "{command}: {said}");
            assert!(
                !said.contains("Save") && !said.contains("findings"),
                "{said}"
            );
        }
    };
    folder.protect(false, &[common::BANK]);
    for (front, code) in [
        (Front::App(common::BANK.into()), "protected"),
        (Front::Hidden, "app_hidden"),
        (Front::Locked, "locked"),
    ] {
        phone.at().front = front;
        refused(code).await;
    }
    phone.at().front = Front::App(common::APP.into());
    folder.protect(true, &[common::BANK]);
    refused("taken_over").await;
    folder.protect(false, &[common::BANK]);
    assert_eq!(phone.at().trees, 0, "nothing was read until now");

    phone.at().no_tree = Some(Unread::ServiceMissing);
    refused("service_missing").await;
    phone.at().no_tree = None;

    // The app switcher can show protected apps.
    let trees = phone.at().trees;
    let recents = run(&folder, &["recents"]).await;
    let said = text(&recents.stdout) + &text(&recents.stderr);
    assert!(recents.status.success(), "{said}");
    refused("app_switcher").await;
    assert_eq!(phone.at().trees, trees);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_read_when_the_rules_are_damaged() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    std::fs::write(folder.0.join("state.json"), "{}").unwrap();
    for command in ["screen", "check"] {
        let out = run(&folder, &[command, "--json"]).await;
        let said = text(&out.stdout);
        assert_ne!(out.status.code(), Some(0), "{said}");
        let answer: serde_json::Value = serde_json::from_str(&said).unwrap();
        assert_eq!(answer["reason"]["code"], "rules_unreadable", "{said}");
    }
    assert_eq!(phone.at().trees, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn text_that_was_read_while_something_changed_is_not_shown() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let changes: [(&str, &dyn Fn()); 4] = [
        ("app_changed", &|| {
            phone.at().front = Front::App("com.example.other".into());
        }),
        ("protected", &|| {
            phone.at().front = Front::App(common::BANK.into());
        }),
        ("protected", &|| {
            folder.protect(false, &[common::BANK, common::APP])
        }),
        ("taken_over", &|| folder.rules(true)),
    ];
    let both = ["screen", "check"].map(|command| changes.map(|change| (command, change)));
    for (command, (code, change)) in both.into_iter().flatten() {
        folder.protect(false, &[common::BANK]);
        let before = {
            let mut phone = phone.at();
            phone.front = Front::App(common::APP.into());
            phone.tree_time = Duration::from_millis(1500);
            phone.trees
        };
        let reading = async {
            wait_while!(phone.at().trees == before);
            change();
        };
        let args = [command, "--json"];
        let (out, ()) = tokio::join!(run(&folder, &args), reading);
        let said = text(&out.stdout);
        assert_ne!(out.status.code(), Some(0), "{command} {code}: {said}");
        assert!(
            !said.contains("Save") && !said.contains("findings"),
            "{command} {code}: {said}"
        );
        let answer: serde_json::Value = serde_json::from_str(&said).unwrap();
        assert_eq!(answer["reason"]["code"], code, "{said}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn taking_control_is_confirmed_without_a_server() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let taken = run(&folder, &["take"]).await;
    assert!(text(&taken.stdout).contains("nothing had to stop"));
    folder.give();

    let keeping = keep(&folder, &phone, LONG).await;
    // While nothing runs, twice in a row, and after control was returned.
    for command in ["take", "take", "give", "take", "give"] {
        if command == "give" {
            folder.give();
            continue;
        }
        let out = run(&folder, &[command]).await;
        assert!(out.status.success(), "{out:?}");
        let confirmed = text(&out.stdout).contains("nothing is held down");
        assert!(confirmed);
    }

    // The iPhone does not confirm that the finger was lifted.
    let picture = folder.0.join("now.png");
    run(&folder, &["screen", "--image", picture.to_str().unwrap()]).await;
    let held = ohand(&folder)
        .args(["tap", "0.5", "0.5", "--hold", "8", "--json"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    wait_while!(!phone.is_held());
    phone.at().keeps_finger = true;
    let taken = run(&folder, &["take"]).await;
    assert!(!taken.status.success(), "{}", text(&taken.stdout));
    assert!(text(&taken.stderr).contains("did not confirm"));
    let held = held.wait_with_output().unwrap();
    assert_eq!(code(&held), "taken_over");
    // It goes on trying, and then it knows.
    phone.at().keeps_finger = false;
    wait_while!(phone.is_held());
    let taken = run(&folder, &["take"]).await;
    assert!(taken.status.success(), "{taken:?}");
    run(&folder, &["stop"]).await;
    keeping.await.unwrap().unwrap();
    let taken = run(&folder, &["take"]).await;
    assert!(text(&taken.stdout).contains("nothing had to stop"));
}

/// Begins a long press, and returns once the finger is down.
async fn hold(folder: &Folder, phone: &Fake, seconds: &str) -> std::process::Child {
    let picture = folder.0.join("now.png");
    let screen = ["screen", "--image", picture.to_str().unwrap()];
    assert!(run(folder, &screen).await.status.success());
    let held = ohand(folder)
        .args(["tap", "0.5", "0.5", "--hold", seconds])
        .spawn()
        .unwrap();
    wait_while!(!phone.is_held());
    held
}

/// The other version ends this process as soon as it has heard back.
#[tokio::test(flavor = "multi_thread")]
async fn another_version_waits_until_a_running_input_has_ended() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, LONG).await;
    for request in [
        serde_json::json!({ "version": "0.0.1-1", "request": { "do": "dance" } }),
        serde_json::json!({ "version": "0.0.1-1" }),
    ] {
        let held = hold(&folder, &phone, "1").await;
        let mut other = wire::connect(&folder.0).await.unwrap();
        let work = serde_json::json!({ "work": request });
        wire::send(&mut other, &work, &[]).await.unwrap();
        let (reply, _) = wire::receive::<FromKeeper>(&mut other).await.unwrap();
        assert!(matches!(reply, FromKeeper::OtherVersion));
        assert!(!phone.is_held());
        let held = held.wait_with_output().unwrap();
        assert!(held.status.success(), "{}", text(&held.stdout));

        // Nothing begins before the process ends or the other one leaves.
        let captures = phone.at().captures;
        let screen = ["screen", "--image", "-"];
        let next = run(&folder, &screen);
        let leaves = async {
            sleep(Duration::from_millis(500)).await;
            assert_eq!(phone.at().captures, captures);
            drop(other);
        };
        let (next, ()) = tokio::join!(next, leaves);
        assert!(next.status.success(), "{}", text(&next.stderr));
    }
    run(&folder, &["stop"]).await;
    keeping.await.unwrap().unwrap();
}

/// Asks for a picture that is too big for the socket, and does not take the answer yet.
async fn wants_a_big_picture(folder: &Folder, phone: &Fake) -> (wire::Client, usize) {
    let mut picture = vec![b'.'; 3_000_000];
    picture[..8].copy_from_slice(&PNG[..8]);
    let end = picture.len() - 8;
    picture[end..].copy_from_slice(&PNG[PNG.len() - 8..]);
    let size = picture.len();
    phone.at().picture = picture;
    let captures = phone.at().captures;
    let mut client = wire::connect(&folder.0).await.unwrap();
    let work = wire::ToKeeper::Work {
        version: wire::VERSION.into(),
        address: Address::load(&folder.0).unwrap().unwrap(),
        request: Request::Screen,
        asked: None,
    };
    wire::send(&mut client, &work, &[]).await.unwrap();
    wait_while!(phone.at().captures == captures);
    // Until the answer is on its way.
    sleep(Duration::from_millis(300)).await;
    (client, size)
}

/// How much of the picture arrives.
async fn takes_it(mut client: wire::Client) -> usize {
    loop {
        let (reply, attachment) = wire::receive::<FromKeeper>(&mut client).await.unwrap();
        if matches!(reply, FromKeeper::Done(_)) {
            return attachment.len();
        }
    }
}

/// A command of another build, which ends the process once it has heard back.
async fn other_version(folder: &Folder) -> wire::Client {
    let mut other = wire::connect(&folder.0).await.unwrap();
    let work = serde_json::json!({ "work": { "version": "0.0.1-1" } });
    wire::send(&mut other, &work, &[]).await.unwrap();
    other
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_on_its_way_arrives_whole() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, LONG).await;
    let (client, size) = wants_a_big_picture(&folder, &phone).await;
    let mut other = other_version(&folder).await;
    let early = timeout(
        Duration::from_millis(500),
        wire::receive::<FromKeeper>(&mut other),
    );
    assert!(early.await.is_err());
    assert_eq!(takes_it(client).await, size);
    let (reply, _) = wire::receive::<FromKeeper>(&mut other).await.unwrap();
    assert!(matches!(reply, FromKeeper::OtherVersion));
    drop(other);

    let (client, size) = wants_a_big_picture(&folder, &phone).await;
    let mut stops = wire::connect(&folder.0).await.unwrap();
    wire::send(&mut stops, &wire::ToKeeper::Stop, &[])
        .await
        .unwrap();
    let (reply, _) = wire::receive::<FromKeeper>(&mut stops).await.unwrap();
    assert!(matches!(reply, FromKeeper::Stopping));
    sleep(Duration::from_millis(200)).await;
    assert_eq!(takes_it(client).await, size);
    keeping.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_takes_no_answer_holds_nobody_up_for_long() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, LONG).await;
    let (_client, _) = wants_a_big_picture(&folder, &phone).await;
    let mut other = other_version(&folder).await;
    let heard = wire::receive::<FromKeeper>(&mut other);
    let (reply, _) = timeout(Duration::from_secs(12), heard)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(reply, FromKeeper::OtherVersion));
    // It does not end the process after all.
    let start = Instant::now();
    let locked = run(&folder, &["lock"]).await;
    assert!(locked.status.success(), "{}", text(&locked.stderr));
    assert!(start.elapsed() < Duration::from_secs(4));
    // A locked screen cannot supply the next large reply. The owner
    // unlocks before the second slow reader connects.
    assert_eq!(phone.at().front, Front::Locked);
    phone.at().front = Front::Home;
    // Neither does one that waits for its picture when the process is told to end.
    let (_client, _) = wants_a_big_picture(&folder, &phone).await;
    let start = Instant::now();
    assert!(run(&folder, &["stop"]).await.status.success());
    assert!(start.elapsed() < Duration::from_secs(4));
    keeping.await.unwrap().unwrap();
}

/// It says so only after the input that is running.
#[tokio::test(flavor = "multi_thread")]
async fn the_server_waits_for_an_input_of_another_version() {
    let folder = Folder::new();
    save(&folder);
    let claim = keeper::claim(&folder.0).unwrap().unwrap();
    let mut old = wire::Listener::open(&folder.0).unwrap();
    let runs = async {
        let mut server = old.accept().await.unwrap();
        wire::receive::<serde_json::Value>(&mut server)
            .await
            .unwrap();
        let ended = timeout(Duration::from_secs(6), old.accept()).await;
        assert!(ended.is_err(), "nobody ends it meanwhile");
        wire::send(&mut server, &FromKeeper::OtherVersion, &[])
            .await
            .unwrap();
        let mut stops = old.accept().await.unwrap();
        let (message, _) = wire::receive::<serde_json::Value>(&mut stops)
            .await
            .unwrap();
        assert_eq!(message, "stop");
        wire::send(&mut stops, &FromKeeper::Stopping, &[])
            .await
            .unwrap();
        drop(claim);
    };
    let (taken, ()) = tokio::join!(keeper::take_over(&folder.0), runs);
    assert!(taken.is_ok());
}

/// Two builds in turns: while a command waits, its process is replaced by another one.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_lost_its_process_leaves_the_next_one_alone() {
    let (phone, folder) = (Fake::new(), Folder::new());
    save(&folder);
    let claim = keeper::claim(&folder.0).unwrap().unwrap();
    let mut old = wire::Listener::open(&folder.0).unwrap();
    let mut keeping = None;
    let replaced = async {
        let mut client = old.accept().await.unwrap();
        wire::receive::<serde_json::Value>(&mut client)
            .await
            .unwrap();
        drop(claim);
        keeping = Some(keep(&folder, &phone, LONG).await);
        drop(client);
    };
    let screen = ["screen", "--image", "-"];
    let (out, ()) = tokio::join!(run(&folder, &screen), replaced);
    let keeping = keeping.unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(phone.at().captures, 1);
    assert!(!keeping.is_finished());
    run(&folder, &["stop"]).await;
    keeping.await.unwrap().unwrap();
}

/// Without and with a new background process, until the owner has looked.
async fn stays_unconfirmed(folder: &Folder) {
    let fails = async || {
        let taken = run(folder, &["take"]).await;
        assert!(!taken.status.success(), "{}", text(&taken.stdout));
        let why = text(&taken.stderr);
        assert!(why.contains("`ohand take --checked`") && why.contains("ask the owner"));
        let log = text(&run(folder, &["activity"]).await.stdout);
        assert!(!log.contains("control.checked"), "{log}");
    };
    fails().await;
    let new = Fake::new();
    let keeping = keep(folder, &new, LONG).await;
    fails().await;
    // Its own inputs say nothing about the finger from before.
    folder.give();
    hold(folder, &new, "8").await.kill().unwrap();
    wait_while!(new.is_held());
    fails().await;
    let checked = run(folder, &["take", "--checked"]).await;
    assert!(checked.status.success(), "{checked:?}");
    let log = text(&run(folder, &["activity"]).await.stdout);
    assert!(log.contains("control.checked"), "{log}");
    assert!(run(folder, &["take"]).await.status.success());
    run(folder, &["stop"]).await;
    keeping.await.unwrap().unwrap();
    let taken = run(folder, &["take"]).await;
    assert!(text(&taken.stdout).contains("nothing had to stop"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_process_does_not_know_that_the_finger_was_lifted() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, LONG).await;
    let mut held = hold(&folder, &phone, "8").await;
    phone.at().keeps_finger = true;
    assert!(!run(&folder, &["take"]).await.status.success());
    held.wait().unwrap();
    run(&folder, &["stop"]).await;
    keeping.await.unwrap().unwrap();
    assert!(phone.is_held());
    stays_unconfirmed(&folder).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_that_is_lost_during_a_press_leaves_a_doubt() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, LONG).await;
    let mut held = hold(&folder, &phone, "1").await;
    phone.at().reachable = false;
    phone.at().breaks = true;
    assert_eq!(held.wait().unwrap().code(), Some(4));
    // Without a connection it ends by itself.
    timeout(Duration::from_secs(20), keeping)
        .await
        .expect("it goes on")
        .unwrap()
        .unwrap();
    assert!(phone.is_held());
    stays_unconfirmed(&folder).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_process_that_is_killed_during_a_press_leaves_a_doubt() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, LONG).await;
    let mut held = hold(&folder, &phone, "8").await;
    keeping.abort();
    assert!(keeping.await.unwrap_err().is_cancelled());
    held.wait().unwrap();
    stays_unconfirmed(&folder).await;
}

/// This test program as the process with the connection, so that it can be killed.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "another test runs it as a process of its own"]
async fn is_a_process_with_a_connection() {
    let Some(dir) = std::env::var_os("OHAND_TEST_KEEPS") else {
        return;
    };
    // The other test removes it.
    let folder = std::mem::ManuallyDrop::new(Folder(dir.into()));
    let _ = keep(&folder, &Fake::new(), LONG).await.await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_ends_when_the_process_with_the_connection_is_killed() {
    let folder = Folder::new();
    let mut keeping = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["is_a_process_with_a_connection", "--exact", "--ignored"])
        .env("OHAND_TEST_KEEPS", &folder.0)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    wait_while!(keeper::describe(&folder.0).await.is_none());
    let picture = folder.0.join("now.png");
    let screen = ["screen", "--image", picture.to_str().unwrap()];
    assert!(run(&folder, &screen).await.status.success());
    let kills = async {
        wait_while!(!handover::may_be_held(&folder.0));
        keeping.kill().await.unwrap();
    };
    let hold = ["tap", "0.5", "0.5", "--hold", "8"];
    let (held, ()) = tokio::join!(run(&folder, &hold), kills);
    assert!(!held.status.success(), "{}", text(&held.stdout));
}

#[tokio::test(flavor = "multi_thread")]
async fn inputs_that_ended_leave_no_doubt() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, LONG).await;
    let picture = folder.0.join("now.png");
    run(&folder, &["screen", "--image", picture.to_str().unwrap()]).await;
    for (command, code) in [
        (&["tap", "0.5", "0.5"][..], 0),
        (&["home"], 0),
        (&["tap", "0.5", "0.5"], 3),
    ] {
        let out = run(&folder, command).await;
        assert_eq!(out.status.code(), Some(code), "{}", text(&out.stdout));
        assert!(!handover::may_be_held(&folder.0));
    }
    keeping.abort();
    let _ = keeping.await;
    let taken = run(&folder, &["take"]).await;
    assert!(text(&taken.stdout).contains("nothing had to stop"));
}

/// `ohand status` and `ohand devices` connect too, but they send no input.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_only_looks_has_nothing_to_stop() {
    let folder = Folder::new();
    let store = Store::open(&folder.0).unwrap();
    let begin = Instant::now();
    let looking = keeper::claim_to_look(&folder.0).unwrap().unwrap();
    assert!(keeper::claim(&folder.0).unwrap().is_none());
    let taken = run(&folder, &["take"]).await;
    assert!(taken.status.success(), "{taken:?}");
    assert!(text(&taken.stdout).contains("nothing had to stop"));
    assert!(begin.elapsed() < Duration::from_secs(20));
    drop(looking);

    // Neither do several in a row.
    let dir = folder.0.clone();
    let until = Instant::now() + Duration::from_secs(3);
    let looking = spawn_blocking(move || {
        while Instant::now() < until {
            let _looking = keeper::claim_to_look(&dir).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    while !looking.is_finished() {
        let take = handover::take(&store).unwrap();
        let let_go = handover::wait(&store, &take, Duration::from_secs(20));
        assert_eq!(let_go, LetGo::NoServer);
    }
    looking.await.unwrap();

    // Another command that holds the iPhone may send something. A program that another
    // test starts can have a file open for a moment longer.
    let until = Instant::now() + Duration::from_secs(1);
    let _claim = loop {
        match keeper::claim(&folder.0).unwrap() {
            Some(claim) => break claim,
            None => assert!(Instant::now() < until, "nobody else has it"),
        }
        sleep(Duration::from_millis(5)).await;
    };
    let take = handover::take(&store).unwrap();
    let let_go = handover::wait(&store, &take, Duration::from_millis(200));
    assert_eq!(let_go, LetGo::NoAnswerFromCommands);
}

/// The owner takes control right before it ends, which it cannot have noticed yet.
#[tokio::test(flavor = "multi_thread")]
async fn taking_control_is_answered_by_a_process_that_ends() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let store = Store::open(&folder.0).unwrap();
    for _ in 0..5 {
        let keeping = keep(&folder, &phone, LONG).await;
        let take = handover::take(&store).unwrap();
        assert!(keeper::stop(&folder.0).await.unwrap());
        keeping.await.unwrap().unwrap();
        let let_go = handover::wait(&store, &take, Duration::ZERO);
        assert_eq!(let_go, LetGo::Released);
    }
}

/// Not even when its connection still waits for a list of apps.
#[tokio::test(flavor = "multi_thread")]
async fn an_owner_does_not_wait_for_a_list_of_apps() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let store = Store::open(&folder.0).unwrap();
    let keeping = keep(&folder, &phone, LONG).await;
    phone.at().list_time = Duration::from_secs(600);
    let mut listing = ohand(&folder).arg("apps").spawn().unwrap();
    while phone.at().lists == 0 {
        sleep(Duration::from_millis(10)).await;
    }
    listing.kill().unwrap();
    listing.wait().unwrap();
    let take = handover::take(&store).unwrap();
    let stopping = async {
        let began = Instant::now();
        assert!(keeper::stop(&folder.0).await.unwrap());
        began.elapsed()
    };
    let answered = tokio::task::spawn_blocking(move || {
        handover::wait(&store, &take, Duration::from_millis(1500))
    });
    let (took, answered) = tokio::join!(stopping, answered);
    assert_eq!(answered.unwrap(), LetGo::Released);
    // The list may take two seconds in all, and the rest is for a busy computer.
    assert!(took < Duration::from_secs(6), "{took:?}");
    keeping.await.unwrap().unwrap();
    assert_eq!(phone.at().listed, 0);
}

/// Not even when it is just stopping everything because the owner took control.
#[tokio::test(flavor = "multi_thread")]
async fn it_ends_while_it_lets_go_for_the_owner() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let store = Store::open(&folder.0).unwrap();
    let keeping = keep(&folder, &phone, LONG).await;
    run(&folder, &["screen", "--image", "-"]).await;
    phone.at().touch_time = Duration::from_secs(1);
    let owner = async {
        wait_while!(phone.at().touches.is_empty());
        let take = handover::take(&store).unwrap();
        // It has noticed that by then, and waits for the finger.
        sleep(Duration::from_millis(400)).await;
        assert!(keeper::stop(&folder.0).await.unwrap());
        take
    };
    let (_, take) = tokio::join!(run(&folder, &["tap", "0.5", "0.5"]), owner);
    keeping.await.unwrap().unwrap();
    let let_go = handover::wait(&store, &take, Duration::ZERO);
    assert_eq!(let_go, LetGo::Released);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_screen_can_be_turned_off_right_after_a_take() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let store = Store::open(&folder.0).unwrap();
    for _ in 0..5 {
        phone.at().front = Front::Home;
        handover::take(&store).unwrap();
        let lock = run(&folder, &["lock"]).await;
        assert!(lock.status.success(), "{}", text(&lock.stdout));
        assert_eq!(phone.at().front, Front::Locked);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_ends_when_the_owner_takes_control() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().capture_time = Duration::from_secs(3);
    let picture = folder.0.join("now.png");
    let screen = ["screen", "--json", "--image", picture.to_str().unwrap()];
    let taking = async {
        wait_while!(phone.at().captures == 0);
        run(&folder, &["take"]).await
    };
    let (screen, taken) = tokio::join!(run(&folder, &screen), taking);
    assert!(taken.status.success(), "{taken:?}");
    assert_eq!(code(&screen), "taken_over");
    assert!(!picture.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn long_names_do_not_keep_the_iphone_from_being_locked_or_the_process_from_ending() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    // Every letter, and as many ways to read them as possible.
    let latin: Vec<String> = ('a'..='z').map(|c| format!("{c}r").repeat(30)).collect();
    phone.at().others = latin.clone();
    let korean = "가나다라마바사아자차카타파하".chars();
    let mut wanted: Vec<String> = korean.map(|c| String::from(c).repeat(60)).collect();
    wanted.push("가".repeat(5_000));
    wanted.push("a".repeat(5_000));
    for name in &wanted {
        let opening = ohand(&folder)
            .args(["open", name, "--json"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let began = std::time::Instant::now();
        let lock = run(&folder, &["key", "lock"]).await;
        assert!(lock.status.success(), "{}", text(&lock.stdout));
        assert!(began.elapsed() < Duration::from_secs(5), "{name}");
        let opened = spawn_blocking(|| opening.wait_with_output().unwrap()).await;
        // The other command can come first.
        let said = text(&opened.unwrap().stdout);
        assert!(
            said.contains("app_not_found") || said.contains("locked"),
            "{said}"
        );
        phone.at().front = Front::App(common::APP.into());
    }
    assert!(phone.at().launched.is_empty());
    let opening = ohand(&folder).args(["open", &wanted[0]]).spawn();
    let began = std::time::Instant::now();
    assert!(run(&folder, &["stop"]).await.status.success());
    assert!(began.elapsed() < Duration::from_secs(5));
    opening.unwrap().wait().unwrap();
}

/// This test program as a hook: it writes the event to the file and then takes its
/// time.
#[test]
#[ignore = "the others run it as a hook"]
fn is_a_slow_hook() {
    let Some(file) = std::env::args()
        .next_back()
        .filter(|a| a.ends_with(".event"))
    else {
        return;
    };
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    std::fs::write(file, line).unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_hook_does_not_delay_the_owner() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let program = std::env::current_exe().unwrap();
    let program = program.to_str().unwrap();
    let heard = folder.0.join("heard.event");
    let rest = [
        "is_a_slow_hook",
        "--exact",
        "--ignored",
        heard.to_str().unwrap(),
    ];
    for _ in 0..6 {
        let mut add = vec!["hook", "add", "control.taken", "--", program];
        add.extend(rest);
        assert!(run(&folder, &add).await.status.success());
    }
    let _keeping = keep(&folder, &phone, LONG).await;
    run(&folder, &["screen", "--image", "-"]).await;
    let mut hold = ohand(&folder)
        .args(["tap", "0.5", "0.5", "--hold", "9"])
        .spawn()
        .unwrap();
    wait_while!(!phone.is_held());
    for _ in 0..2 {
        let began = std::time::Instant::now();
        let take = run(&folder, &["take"]).await;
        assert!(take.status.success(), "{take:?}");
        assert!(!phone.is_held());
        // A hook may take 10 seconds.
        assert!(began.elapsed() < Duration::from_secs(5));
    }
    hold.wait().unwrap();
    let line = async {
        loop {
            match std::fs::read_to_string(&heard) {
                Ok(line) if line.ends_with('\n') => return line,
                _ => sleep(Duration::from_millis(20)).await,
            }
        }
    };
    let line = timeout(Duration::from_secs(10), line).await.unwrap();
    let event: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(event["type"], "control.taken");
    // The next hook has to wait until the slow ones were ended.
    let back = folder.0.join("back.event");
    let mut add = vec!["hook", "add", "control.returned", "--", program];
    add.extend([
        "is_a_slow_hook",
        "--exact",
        "--ignored",
        back.to_str().unwrap(),
    ]);
    assert!(run(&folder, &add).await.status.success());
    folder.give();
    let came = async {
        while !std::fs::read_to_string(&back).is_ok_and(|line| line.contains("control.returned")) {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(Duration::from_secs(40), came).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_says_whether_it_came_and_whether_anyone_can_tell() {
    let folder = Folder::new();
    let store = Store::open(&folder.0).unwrap();
    let outcome = async |args: &[&str]| {
        let output = run(&folder, &[&["wait"], args, &["--json"]].concat()).await;
        let told: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        (
            told["outcome"].as_str().unwrap().to_owned(),
            output.status.code().unwrap(),
        )
    };
    assert_eq!(outcome(&["control.returned"]).await, ("already".into(), 0));
    let late = outcome(&["control.taken", "--timeout", "1"]).await;
    assert_eq!(late, ("timed_out".into(), 6));
    // Without a connection, nobody hears the iPhone.
    save(&folder);
    for event in [
        "app.changed",
        "screen.changed",
        "orientation.changed",
        "phone.locked",
        "control.lost",
    ] {
        let told = outcome(&[event, "--timeout", "1"]).await;
        assert_eq!(told, ("unknown".into(), 4), "{event}");
    }
    let (came, ()) = tokio::join!(outcome(&["control.taken", "--timeout", "20"]), async {
        sleep(Duration::from_secs(1)).await;
        handover::take(&store).unwrap();
    });
    // The program may have started late.
    assert!(
        ["came", "already"].contains(&came.0.as_str()) && came.1 == 0,
        "{came:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn events_show_who_has_control_while_the_server_has_the_iphone() {
    let folder = Folder::new();
    let store = Store::open(&folder.0).unwrap();
    let _serving = handover::serve(&store).unwrap();
    let mut events = ohand(&folder)
        .args(["events", "--json"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = std::io::BufReader::new(events.stdout.take().unwrap());
    let read = spawn_blocking(move || {
        let mut line = String::new();
        std::io::BufRead::read_line(&mut lines, &mut line).unwrap();
        line
    });
    // Until it has started, nobody notices.
    let change = async {
        loop {
            handover::take(&store).unwrap();
            sleep(Duration::from_millis(500)).await;
            handover::give(&store).unwrap();
            sleep(Duration::from_millis(500)).await;
        }
    };
    let line = tokio::select! {
        line = timeout(Duration::from_secs(20), read) => line.unwrap().unwrap(),
        () = change => unreachable!(),
    };
    events.kill().unwrap();
    events.wait().unwrap();
    let event: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert!(event["type"].as_str().unwrap().starts_with("control."));
}

#[tokio::test(flavor = "multi_thread")]
async fn steps_that_end_in_the_middle_leave_no_doubt() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().front = Front::Home;
    // There is no app to go back to.
    let steps = folder.0.join("steps");
    std::fs::write(&steps, "home\nback\n").unwrap();
    let out = run(&folder, &["run", steps.to_str().unwrap(), "--json"]).await;
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(answer["outcome"], "partial", "{answer}");
    assert!(!handover::may_be_held(&folder.0));
}

/// Such a process has the iPhone and answers nothing.
#[tokio::test(flavor = "multi_thread")]
async fn taking_control_does_not_wait_for_a_process_that_is_suspended() {
    let folder = Folder::new();
    let lock = std::fs::File::create(folder.0.join("phone.lock")).unwrap();
    lock.lock().unwrap();
    let mut take = ohand(&folder)
        .arg("take")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = std::io::BufReader::new(take.stdout.take().unwrap());
    let mut line = String::new();
    std::io::BufRead::read_line(&mut said, &mut line).unwrap();
    assert!(line.starts_with("You have control."), "{line}");
    let rules = orchardhand::cli::rules::Rules::in_folder(folder.0.clone());
    assert_eq!(rules.permit().unwrap_err().code, "taken_over");
    // It does not say so only at the end.
    sleep(Duration::from_millis(500)).await;
    assert!(
        take.try_wait().unwrap().is_none(),
        "it still asks the process"
    );
    take.kill().unwrap();
    take.wait().unwrap();
}

/// Nobody answers yet when a command comes, for example because the server is starting.
/// Its own background process has ended by then, as its log shows.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_nobody_answers_yet_is_older_than_a_take_after_it() {
    let (phone, folder) = (Fake::new(), Folder::new());
    save(&folder);
    let store = Store::open(&folder.0).unwrap();
    let starting = keeper::claim(&folder.0).unwrap().unwrap();
    let began = Instant::now();
    let refused = run(&folder, &["home"]).await;
    let why = text(&refused.stderr);
    assert!(
        why.contains("does not answer") && why.contains("try again"),
        "{why}"
    );
    assert!(began.elapsed() < Duration::from_secs(20));

    let log = folder.0.join("keeper.log");
    std::fs::remove_file(&log).unwrap();
    let command = async {
        let told = run(&folder, &["home", "--json"]).await;
        assert!(text(&told.stdout).contains("taken_over"), "{told:?}");
    };
    let owner = async {
        // Empty until that process says why it ends.
        wait_while!(std::fs::read(&log).unwrap_or_default().is_empty());
        handover::take(&store).unwrap();
        handover::give(&store).unwrap();
        let _keeping = common::keep_claimed(starting, &folder, &phone, LONG).await;
    };
    tokio::join!(command, owner);
    assert!(phone.at().buttons.is_empty());
    // What is asked for from now on is sent.
    let sent = run(&folder, &["home"]).await;
    assert!(sent.status.success(), "{sent:?}");
}

/// Both a person who listens and one who reads have to learn why nothing happens.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_waits_says_why_once_and_gives_up() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let (unlocks, unlocked) = tokio::sync::oneshot::channel();
    phone.at().waits = Some(("The iPhone is locked. Unlock it to continue.", unlocked));
    // A minute without the test. It must be long enough for the third command below.
    let patience = Duration::from_secs(15);
    let claim = keeper::claim(&folder.0).unwrap().unwrap();
    let (dir, address, used) = (folder.0.clone(), save(&folder), phone.clone());
    let keeping = tokio::spawn(async move {
        keeper::keep_with_patience(claim, &dir, address, used, LONG, patience).await
    });
    let _keeping = common::has_begun(&folder, keeping).await;
    let start = |args: &[&str]| {
        let mut command = tokio::process::Command::from(ohand(&folder));
        command.args(args).stdin(std::process::Stdio::null());
        command.stdout(std::process::Stdio::piped());
        command.stderr(std::process::Stdio::piped());
        command.kill_on_drop(true).spawn().unwrap()
    };
    let mut first = start(&["home"]);
    // It says so once it has its turn, and then waits for the owner.
    let mut says = BufReader::new(first.stderr.take().unwrap()).lines();
    let line = timeout(Duration::from_secs(30), says.next_line())
        .await
        .unwrap()
        .unwrap();
    assert!(line.unwrap().contains("Unlock it to continue"));
    let began = Instant::now();
    let second = timeout(
        Duration::from_secs(90),
        start(&["home", "--json"]).wait_with_output(),
    );
    let second = second.await.expect("it waits forever").unwrap();
    assert!(began.elapsed() >= patience);
    assert_eq!(
        (second.status.code(), code(&second)),
        (Some(3), "busy".into())
    );
    let said = text(&second.stderr);
    assert_eq!(said.matches("Unlock it to continue").count(), 1, "{said}");
    assert!(text(&second.stdout).contains("not_sent"));

    // One that gets its turn does what it should, and only says why it was late.
    let mut third = start(&["home"]);
    let mut tells = BufReader::new(third.stderr.take().unwrap()).lines();
    let line = timeout(Duration::from_secs(30), tells.next_line())
        .await
        .unwrap()
        .unwrap();
    assert!(line.unwrap().contains("This command waits"));
    assert!(phone.at().buttons.is_empty());
    unlocks.send(()).unwrap();
    let third = third.wait_with_output().await.unwrap();
    assert_eq!(third.status.code(), Some(0), "{}", text(&third.stdout));
    assert_eq!(
        first.wait_with_output().await.unwrap().status.code(),
        Some(0)
    );
    let presses = phone.at().buttons.iter().filter(|(_, down)| *down).count();
    assert_eq!(presses, 2);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn shell_interrupt_during_contact_preserves_the_unknown_result() {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    run(&folder, &["screen", "--image", "-"]).await;
    let mut child = tokio::process::Command::from(ohand(&folder))
        .arg("shell")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(b"tap 0.5 0.5 --hold 8 --json\n")
        .await
        .unwrap();
    wait_while!(!phone.is_held());
    assert!(
        std::process::Command::new("kill")
            .args(["-INT", &child.id().unwrap().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let out = timeout(Duration::from_secs(12), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["outcome"],
        "unknown"
    );
    timeout(Duration::from_secs(3), async {
        while phone.is_held() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn losing_stderr_cannot_change_a_sent_tap() {
    use std::process::Stdio;
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    run(&folder, &["screen", "--image", "-"]).await;
    let mut child = ohand(&folder)
        .args(["tap", "0.5", "0.5", "--timing"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stderr.take());
    let out = spawn_blocking(move || child.wait_with_output().unwrap())
        .await
        .unwrap();
    assert_eq!(phone.taps(), 1);
    assert!(out.status.success(), "{out:?}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn unwritable_stdout_fails_a_picture_or_list() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    for args in [&["screen", "--image", "-"][..], &["apps"]] {
        // macOS has no /dev/full. An unconnected datagram socket also
        // rejects writes, unlike a closed descriptor which std ignores.
        use std::os::{fd::OwnedFd, unix::net::UnixDatagram};
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .map(OwnedFd::from)
            .unwrap_or_else(|_| UnixDatagram::unbound().unwrap().into());
        let command = ohand(&folder);
        let out = spawn_blocking(move || {
            let mut command = command;
            command.args(args).stdout(file).output().unwrap()
        })
        .await
        .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?} {out:?}");
    }
}
