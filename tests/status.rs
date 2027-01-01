//! `ohand status` as a real program, with a pretend iPhone and a stand-in for the
//! `tailscale` command.

#[macro_use]
mod common;
mod guide_cases;

use std::process::Stdio;
use std::time::{Duration, Instant};

use common::{Fake, Folder, keep, ohand, text};
use orchardhand::cli::cause::{Cause, LastFailure, by_line};
use orchardhand::control::Fault;
#[cfg(unix)]
use orchardhand::control::{Front, Power};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::oneshot,
    time::timeout,
};

const LONG: Duration = Duration::from_secs(600);

/// What `tailscale status --json` says about the iPhone, or a script in its place.
#[cfg(unix)]
fn tailscale(folder: &Folder, script: &str) {
    let file = folder.0.join("bin").join("tailscale");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    common::program::write_program(&file, format!("#!/bin/sh\n{script}\n"));
}

/// A local Tailscale client which records each lookup without showing the reply.
fn reports(folder: &Folder, status: Value) {
    std::fs::write(folder.0.join("status.json"), status.to_string()).unwrap();
    #[cfg(unix)]
    tailscale(
        folder,
        r#"echo > "$OHAND_STATE_DIR/asked"
cat "$OHAND_STATE_DIR/status.json""#,
    );
    // Windows needs a real executable. Compile it just once for the whole test binary.
    #[cfg(windows)]
    {
        static PROGRAM: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let bin = folder.0.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let file = bin.join("tailscale.exe");
        if file.exists() {
            return;
        }
        let program = PROGRAM.get_or_init(|| {
            let source = bin.join("tailscale.rs");
            std::fs::write(
                &source,
                r#"
                use std::{env, fs, path::PathBuf};
                fn main() {
                    let dir = PathBuf::from(env::var_os("OHAND_STATE_DIR").unwrap());
                    fs::write(dir.join("asked"), "").unwrap();
                    println!("{}", fs::read_to_string(dir.join("status.json")).unwrap());
                }
            "#,
            )
            .unwrap();
            let exe = bin.join("mock.exe");
            assert!(
                std::process::Command::new("rustc")
                    .arg(source)
                    .arg("-o")
                    .arg(&exe)
                    .status()
                    .unwrap()
                    .success()
            );
            std::fs::read(exe).unwrap()
        });
        std::fs::write(file, program).unwrap();
    }
}

#[cfg(unix)]
fn says(peer: Value) -> String {
    let all = json!({"BackendState": "Running", "Peer": {"nodekey:SECRET": peer}});
    format!("echo '{all}'")
}

fn iphone(online: bool, direct: &str) -> Value {
    json!({"HostName": "SECRET", "TailscaleIPs": ["100.64.0.0"], "Online": online,
        "Active": true, "CurAddr": direct, "Relay": "SECRET"})
}

fn through_relay(folder: &Folder) {
    let mut peer = iphone(true, "");
    peer["OS"] = "iOS".into();
    peer["UserID"] = 1.into();
    reports(
        folder,
        json!({"BackendState": "Running", "Self": {"UserID": 1}, "Peer": {"a": peer}}),
    );
}

async fn status(folder: &Folder, args: &[&str]) -> std::process::Output {
    with_tailscale(folder, &[&["status"], args].concat()).await
}

fn for_tailscale(folder: &Folder, args: &[&str]) -> std::process::Command {
    let mut command = ohand(folder);
    let path = [folder.0.join("bin"), "/bin".into()];
    command
        .env("PATH", std::env::join_paths(path).unwrap())
        .args(args);
    command
}

async fn with_tailscale(folder: &Folder, args: &[&str]) -> std::process::Output {
    let mut command = for_tailscale(folder, args);
    tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap()
}

async fn as_json(folder: &Folder) -> Value {
    let out = status(folder, &["--json"]).await;
    let said = text(&out.stdout);
    for secret in ["SECRET", "100.64", "192.0.2", "127.0.0.1"] {
        assert!(!said.contains(secret), "{said}");
    }
    let value: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(value["connected"] == true, out.status.success(), "{said}");
    value
}

/// On a busy computer `tailscale` can come too late, and the way stays unknown.
#[cfg(unix)]
async fn with_way(folder: &Folder) -> Value {
    for _ in 0..20 {
        let now = as_json(folder).await;
        if !now["way"].is_null() {
            return now;
        }
    }
    panic!("the way stays unknown");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn says_the_way_the_lock_and_the_battery() {
    let (phone, folder) = (Fake::new(), Folder::new());
    phone.at().power = Power {
        percent: Some(83),
        charging: Some(true),
    };
    let _keeping = keep(&folder, &phone, LONG).await;
    tailscale(&folder, &says(iphone(true, "192.0.2.1:41641")));
    let now = with_way(&folder).await;
    let wanted = json!({"connected": true, "way": "direct", "online": true, "locked": false,
        "battery": 83, "charging": true, "developer_mode": true, "developer_image": true,
        "paired": true, "reason": null, "next": null, "last_failure": null, "shortcut": null, "ask": null,
        "new_version": null});
    assert_eq!(now, wanted);

    tailscale(&folder, &says(iphone(true, "")));
    phone.at().front = Front::Locked;
    let now = with_way(&folder).await;
    assert_eq!(
        (&now["way"], &now["locked"]),
        (&json!("relay"), &json!(true))
    );
    assert_eq!(now["reason"]["code"], "locked");
    let out = text(&status(&folder, &[]).await.stdout);
    assert!(out.starts_with("connected, The iPhone is locked."), "{out}");
    assert!(out.contains("through a relay, so it can be slow"), "{out}");
    assert!(out.contains("Battery: 83%, charging"), "{out}");
    assert!(out.trim_end().ends_with(Cause::Locked.next()), "{out}");
}

/// Neither the battery nor Tailscale may hold up the answer.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn is_quick_when_the_rest_hangs() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    tailscale(&folder, "exec sleep 20");
    phone.at().power_time = LONG;
    // What the command waits for takes as long every time. A busy computer does not.
    let mut times = Vec::new();
    let now = loop {
        let began = Instant::now();
        let now = as_json(&folder).await;
        times.push(began.elapsed());
        if times.last() < Some(&Duration::from_secs(2)) {
            break now;
        }
        assert!(times.len() < 5, "{times:?}");
    };
    for unknown in ["way", "online", "battery", "charging"] {
        assert_eq!(now[unknown], Value::Null, "{unknown}");
    }
    assert_eq!(now["locked"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn says_why_and_remembers_it() {
    let (phone, folder) = (Fake::new(), Folder::new());
    common::save(&folder);
    // The file that was saved is no pairing.
    let out = status(&folder, &[]).await;
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let said = text(&out.stderr);
    assert!(said.starts_with("error: cannot read the pairing"), "{said}");
    assert!(said.contains(Cause::PairingFile.means()), "{said}");
    assert!(
        said.trim_end().ends_with(Cause::PairingFile.next()),
        "{said}"
    );
    let last = || LastFailure::load(&folder.0).unwrap().code;
    assert_eq!(last(), Cause::PairingFile);

    // The background process notices it without anyone asking.
    phone.at().reachable = false;
    let _ending = keep(&folder, &phone, LONG).await;
    wait_while!(last() != Cause::Unknown);
    orchardhand::cli::keeper::stop(&folder.0).await.unwrap();
    phone.at().reachable = true;
    let _keeping = keep(&folder, &phone, LONG).await;
    let now = as_json(&folder).await;
    assert_eq!(now["last_failure"]["code"], "unknown");
}

/// The wait for a request that runs is no silence of the iPhone.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_batch_is_in_use_and_not_silent() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let steps = folder.0.join("steps.txt");
    std::fs::write(&steps, "home\nwait 10\nwait 10\nwait 10\n").unwrap();
    let mut batch = ohand(&folder)
        .arg("run")
        .arg(&steps)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    wait_while!(phone.at().buttons.is_empty());
    let began = Instant::now();
    // Also later than an iPhone may take to answer.
    for after in [0, 12] {
        tokio::time::sleep(Duration::from_secs(after)).await;
        let asked = Instant::now();
        let now = as_json(&folder).await;
        assert!(asked.elapsed() < Duration::from_secs(5));
        assert_eq!(
            (&now["connected"], &now["reason"]["code"]),
            (&Value::Bool(true), &"in_use".into())
        );
    }
    assert!(began.elapsed() < Duration::from_secs(28));
    assert!(batch.try_wait().unwrap().is_none(), "it still runs");
    assert_eq!(LastFailure::load(&folder.0), None);
    batch.kill().unwrap();
    batch.wait().unwrap();
}

/// As through a relay.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_answer_is_an_answer() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().front_time = Duration::from_secs(5);
    let now = as_json(&folder).await;
    assert_eq!(
        (&now["connected"], &now["locked"]),
        (&true.into(), &false.into())
    );
    assert_eq!(now["reason"], Value::Null);
}

/// Only whoever waits hears of the relay, once. The owner who has to unlock the iPhone
/// has something else to do. The iPhone waits until the command was heard, because a busy
/// computer starts it late.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_waits_says_that_a_relay_is_on_the_way() {
    const MOUNTS: &str = "Mounting Apple's developer disk image";
    const LOCKED: &str = "The iPhone is locked. Unlock it to continue.";
    const RELAY: &str = "through a Tailscale relay";
    // Longer than the command waits before it looks for a relay.
    let long = Duration::from_secs(14);
    let wait = async |what, time, direct: &str| {
        let (phone, folder) = (Fake::new(), Folder::new());
        let (end, ended) = oneshot::channel();
        phone.at().waits = Some((what, ended));
        reports(
            &folder,
            json!({"BackendState": "Running",
            "Peer": {"nodekey:SECRET": iphone(true, direct)}}),
        );
        let _keeping = keep(&folder, &phone, LONG).await;
        let mut command = Command::from(for_tailscale(&folder, &["apps", "--json"]));
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut command = command.kill_on_drop(true).spawn().unwrap();
        let mut lines = BufReader::new(command.stderr.take().unwrap()).lines();
        let mut said = Vec::new();
        let mut hear = async |wanted: &str| {
            while let Some(line) = lines.next_line().await.unwrap() {
                said.push(line);
                if said.last().unwrap().contains(wanted) {
                    return;
                }
            }
        };
        timeout(LONG, hear(what)).await.unwrap();
        let _ = timeout(time, hear(RELAY)).await;
        end.send(()).unwrap();
        hear("nothing more, so up to the end").await;
        let out = command.wait_with_output().await.unwrap();
        assert!(out.status.success());
        assert!(serde_json::from_slice::<Value>(&out.stdout).is_ok());
        let said = said.join("\n");
        assert!(
            said.contains(what) && !said.contains("SECRET") && !said.contains("100.64."),
            "{said}"
        );
        let times = said.matches(RELAY).count();
        if times > 0 {
            // A separate command waits just as long on the same connection.
            let asked = folder.0.join("asked");
            std::fs::remove_file(&asked).unwrap();
            let steps = folder.0.join("steps.txt");
            std::fs::write(&steps, "home\nwait 14\n").unwrap();
            let again = with_tailscale(&folder, &["run", steps.to_str().unwrap(), "--json"]).await;
            assert!(again.status.success(), "{}", text(&again.stderr));
            assert!(serde_json::from_slice::<Value>(&again.stdout).is_ok());
            assert!(asked.exists());
            assert!(!text(&again.stderr).contains(RELAY));
            assert_eq!(phone.at().connections, 1);
        }
        times
    };
    let through_relay = async {
        // On a busy computer `tailscale` can come too late, and the way stays unknown.
        for _ in 0..3 {
            match wait(MOUNTS, long, "").await {
                0 => {}
                times => return times,
            }
        }
        0
    };
    let times = tokio::join!(
        through_relay,
        wait(MOUNTS, long, "192.0.2.1:41641"),
        wait(LOCKED, long, ""),
        wait(MOUNTS, Duration::ZERO, ""),
    );
    assert_eq!(times, (1, 0, 0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_gives_the_relay_tip_only_on_standard_error() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    through_relay(&folder);
    phone.at().capture_time = Duration::from_secs(14);
    let out = Command::from(for_tailscale(&folder, &["setup"]))
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    let (said, tip) = (text(&out.stdout), text(&out.stderr));
    assert!(
        out.status.success() && said.contains("Connected to your iPhone."),
        "{said}{tip}"
    );
    assert!(!said.contains("Tailscale relay"), "{said}");
    assert_eq!(tip.matches("Tailscale relay").count(), 1, "{tip}");
    assert!(!tip.contains("SECRET") && !tip.contains("100.64."), "{tip}");
}

/// The ready signal has standard error to itself. The next command can still give the tip.
#[tokio::test(flavor = "multi_thread")]
async fn waiting_for_focus_leaves_the_relay_tip_for_the_next_command() {
    use orchardhand::{control::Front, serve::state::SETTINGS};

    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    through_relay(&folder);
    folder.guide(SETTINGS);
    std::fs::write(folder.0.join("labs.json"), r#"["focus"]"#).unwrap();
    phone.at().front = Front::Home;
    phone.at().tree = Some(guide_cases::shown(true, true));
    assert!(
        common::run(&folder, &["open", SETTINGS])
            .await
            .status
            .success()
    );

    // Only the first read is slow. The switch is already on, so there is no cue.
    let before = phone.at().trees;
    phone.at().tree_time = Duration::from_secs(14);
    let first_read = async {
        wait_while!(phone.at().trees == before);
        phone.at().tree_time = Duration::ZERO;
    };
    let args = [
        "wait",
        "--guide",
        "--focus",
        "--name",
        "Wi-Fi",
        "--value",
        "on",
        "--timeout",
        "30",
        "--json",
    ];
    let began = Instant::now();
    let (out, ()) = tokio::join!(with_tailscale(&folder, &args), first_read);
    assert_eq!(guide_cases::end(&out), guide_cases::ended("already", "", 5));
    assert!(began.elapsed() >= Duration::from_secs(10));
    assert!(out.stderr.is_empty(), "{}", text(&out.stderr));

    phone.at().list_time = Duration::from_secs(14);
    let out = with_tailscale(&folder, &["apps", "--json"]).await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(serde_json::from_slice::<Value>(&out.stdout).is_ok());
    assert_eq!(
        text(&out.stderr)
            .matches("through a Tailscale relay")
            .count(),
        1
    );
    assert_eq!(phone.at().connections, 1);
}

/// A connection alone is not enough.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn an_iphone_that_stays_silent_is_a_failure() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    tailscale(&folder, &says(iphone(true, "")));
    phone.at().front_time = LONG;
    let out = status(&folder, &["--json"]).await;
    assert_eq!(out.status.code(), Some(1));
    let now: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        (&now["connected"], &now["reason"]["code"]),
        (&Value::Bool(false), &"no_answer".into())
    );
    assert_eq!(now["next"], Cause::NoAnswer.next());
    assert_eq!(LastFailure::load(&folder.0).unwrap().code, Cause::NoAnswer);
}

/// Not only the status. Each step is on a line of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_says_what_to_do_when_the_iphone_is_silent() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().no_front = Some(Fault::Slow);
    for args in [&["screen"][..], &["tap", "--name", "OK"]] {
        let out = common::run(&folder, args).await;
        let said = text(&out.stdout) + &text(&out.stderr);
        assert!(said.contains(&by_line(Cause::NoAnswer.next())), "{said}");
    }
    assert!(phone.at().touches.is_empty());
}

/// The file does not say which iPhone it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_failure_of_another_iphone_is_not_remembered() {
    let folder = Folder::new();
    common::save(&folder);
    let file = folder.0.join("other.plist");
    common::pair(&file);
    let file = file.to_str().unwrap();
    let ask = async |host: &str| {
        let options = [
            "--host",
            host,
            "--pairing-file",
            file,
            "--proxy",
            "127.0.0.1:1",
        ];
        status(&folder, &options).await
    };
    assert_eq!(ask("100.64.0.9").await.status.code(), Some(1));
    assert_eq!(LastFailure::load(&folder.0), None);
    // The saved one counts however it was named.
    assert_eq!(ask("100.64.0.0").await.status.code(), Some(1));
    assert_eq!(LastFailure::load(&folder.0).unwrap().code, Cause::Proxy);

    let save = async |host: &str| {
        let args = ["use", host, "--pairing-file", file];
        assert!(common::run(&folder, &args).await.status.success());
        LastFailure::load(&folder.0).is_some()
    };
    assert!(save("100.64.0.0").await);
    assert!(!save("100.64.0.9").await);
}

/// Without the background process, up to the proxy that is not there.
#[tokio::test(flavor = "multi_thread")]
async fn names_the_proxy_without_its_address() {
    let folder = Folder::new();
    let file = folder.0.join("pairing.plist");
    common::pair(&file);
    let file = file.to_str().unwrap();
    let options = ["--host", "100.64.0.0", "--pairing-file", file];
    let options = [&options[..], &["--proxy", "127.0.0.1:1", "--json"]].concat();
    let out = status(&folder, &options).await;
    assert_eq!(out.status.code(), Some(1));
    let said = text(&out.stdout);
    let now: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(now["way"], "proxy");
    assert_eq!(now["reason"]["code"], "proxy_failed");
    assert_eq!(now["next"], Cause::Proxy.next());
    assert!(
        !said.contains("127.0.0.1") && !said.contains("100.64"),
        "{said}"
    );
}

#[test]
fn the_docs_list_every_cause() {
    let page = include_str!("../docs/reference/status.md");
    for cause in Cause::ALL {
        let row = format!(
            "| `{}` | {} | {} |",
            cause.as_str(),
            cause.means(),
            cause.next()
        );
        assert!(page.contains(&row), "{row}");
    }
}

/// The owner reads names, and the activity log has none.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn lists_agents_by_the_name_of_their_device() {
    use orchardhand::serve::state::{Rights, Store};
    let folder = Folder::new();
    let store = Store::open(&folder.0).unwrap();
    for end in [2, 3] {
        let connect = |s: &mut orchardhand::serve::state::State| {
            let at = "http://100.64.0.1:7717/mcp".into();
            let name = format!("Agent {end}");
            let given = s.connect(store.now(), name, "app".into(), Rights::ALL, at);
            s.came(&given.0, [100, 64, 0, end].into(), None);
        };
        store.update(connect).unwrap();
    }
    let peer = json!({"DNSName": "desk.example.ts.net.", "UserID": 2,
        "TailscaleIPs": ["100.64.0.2"]});
    let all = json!({"BackendState": "Running", "Self": {"UserID": 1},
        "User": {"2": {"LoginName": "she@example.com"}}, "Peer": {"a": peer}});
    tailscale(&folder, &format!("echo '{all}'"));
    let list = async || text(&with_tailscale(&folder, &["connections"]).await.stdout);
    // On a busy computer `tailscale` can come too late.
    let mut said = list().await;
    for _ in 0..20 {
        if said.contains("desk") {
            break;
        }
        said = list().await;
    }
    assert!(
        said.contains("from desk, which belongs to she@example.com"),
        "{said}"
    );
    let unknown = "from 100.64.0.3 (Tailscale does not say whose it is)";
    assert!(said.contains(unknown), "{said}");

    // Without an answer the list still comes.
    tailscale(&folder, "exec sleep 60");
    let began = Instant::now();
    let said = list().await;
    assert!(
        said.contains(unknown) && said.contains("from 100.64.0.2 ("),
        "{said}"
    );
    assert!(began.elapsed() < Duration::from_secs(30));
}

/// A name has to be unique even when the other iPhone belongs to somebody else.
#[tokio::test(flavor = "multi_thread")]
async fn saves_an_iphone_by_its_name_only_when_it_is_the_only_one() {
    let folder = Folder::new();
    let file = folder.0.join("pairing.plist");
    common::pair(&file);
    let file = file.to_str().unwrap();
    let use_it = async |name: &str, more: &[&str]| {
        let out = with_tailscale(&folder, &[&["use", name][..], more].concat()).await;
        for messages in [&out.stdout, &out.stderr] {
            let said = text(messages);
            assert!(
                !said.contains("100.64.") && !said.contains("SECRET"),
                "{said}"
            );
        }
        (out.status.success(), text(&out.stderr))
    };
    let options = ["--pairing-file", file];
    let saved = || std::fs::read_to_string(folder.0.join("iphone.json")).unwrap_or_default();
    let asked = folder.0.join("asked");
    let says = |state: &str| {
        let peer = |name: &str, end: u8, owner: u8| {
            json!({"DNSName": format!("{name}.example.ts.net."), "OS": "iOS", "UserID": owner,
                "Online": end != 1, "TailscaleIPs": [format!("100.64.0.{end}")]})
        };
        let all = json!({"BackendState": state, "Self": {"UserID": 1}, "Peer": {
            "a": peer("mine", 1, 1), "b": peer("same", 2, 1), "c": peer("SaMe", 3, 2),
            "d": peer("2", 4, 1), "e": {"OS": "linux", "DNSName": "mine.example.ts.net.",
            "TailscaleIPs": ["100.64.0.5"], "HostName": "SECRET"}}});
        reports(&folder, all);
    };
    says("Running");

    // Nothing is looked up for an address, or when the rest is wrong already.
    assert!(use_it("100.64.0.9", &options).await.0);
    let (done, said) = use_it("mine", &[]).await;
    assert!(!done && said.contains("--pairing-file"), "{said}");
    let both = [&options[..], &["--direct", "--proxy", "127.0.0.1:1"]].concat();
    assert!(!use_it("mine", &both).await.0);
    let (done, said) = use_it("mine.example.ts.net", &options).await;
    assert!(!done && said.contains("without a dot"), "{said}");
    assert!(!asked.exists());

    assert!(use_it("2", &options).await.0);
    assert!(saved().contains("\"100.64.0.4\""));
    // Also when it is offline.
    assert!(use_it("MINE", &options).await.0);
    assert!(asked.exists());
    let before = saved();
    assert!(before.contains("\"100.64.0.1\""), "{before}");

    let (done, said) = use_it("same", &options).await;
    assert!(
        !done && said.contains("2 devices") && said.contains("ohand use"),
        "{said}"
    );
    #[cfg(unix)]
    {
        let prompt = for_tailscale(&folder, &["use", "SAME", "--pairing-file", file]);
        let said = common::in_terminal(prompt);
        assert!(
            said.contains("2 devices") && !said.contains("100.64."),
            "{said}"
        );
    }
    let (done, said) = use_it("other", &options).await;
    assert!(!done && said.contains("Yours are: mine, same"), "{said}");
    says("Stopped");
    let (done, said) = use_it("mine", &options).await;
    assert!(!done && said.contains("Tailscale is off"), "{said}");
    reports(
        &folder,
        json!({"BackendState": "Running", "Peer": {
            "a": {"OS": "iOS", "DNSName": "mine.example.ts.net.", "TailscaleIPs": ["100.64.0.9"]},
            "b": {"OS": "iOS", "DNSName": "MINE.example.ts.net.", "TailscaleIPs": null}
        }}),
    );
    let (done, said) = use_it("mine", &options).await;
    assert!(!done && said.contains("clear answer"), "{said}");
    reports(&folder, json!({"BackendState": null}));
    let (done, said) = use_it("mine", &options).await;
    assert!(!done && said.contains("clear answer"), "{said}");
    assert_eq!(saved(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_owner_does_not_make_shared_iphones_yours() {
    let folder = Folder::new();
    let file = folder.0.join("pairing.plist");
    common::pair(&file);
    reports(
        &folder,
        json!({"BackendState": "Running", "Self": {}, "Peer": {
            "a": {"OS": "iOS", "UserID": 2, "DNSName": "shared-secret.example.ts.net.",
                  "TailscaleIPs": ["100.64.0.1"]},
            "b": {"OS": "iOS", "DNSName": "unknown-secret.example.ts.net.",
                  "TailscaleIPs": ["100.64.0.2"]}
        }}),
    );
    let out = with_tailscale(
        &folder,
        &["use", "absent", "--pairing-file", file.to_str().unwrap()],
    )
    .await;
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("Check the name"));
    for message in [&out.stdout, &out.stderr] {
        let said = text(message);
        assert!(
            !said.contains("Yours are") && !said.contains("secret") && !said.contains("100.64."),
            "{said}"
        );
    }
    assert!(!folder.0.join("iphone.json").exists());
}

/// Some terminals erase only one byte of a Korean letter. What is left is no text.
#[cfg(unix)]
#[test]
fn hears_the_owner_after_a_letter_that_was_half_erased() {
    use std::{
        fs::File,
        io::{Read as _, Write as _},
        os::fd::FromRawFd,
        ptr::null_mut,
        sync::mpsc,
    };
    let folder = Folder::new();
    let phone = json!({"OS": "iOS", "UserID": 1, "Online": false, "TailscaleIPs": ["100.64.0.2"]});
    let all = json!({"BackendState": "Running", "Self": {"UserID": 1}, "Peer": {"a": phone}});
    tailscale(&folder, &format!("echo '{all}'"));

    let (mut ours, mut theirs) = (0, 0);
    // SAFETY: Both are filled in, and nothing else owns them.
    let (mut owner, terminal) = unsafe {
        assert_eq!(
            libc::openpty(&mut ours, &mut theirs, null_mut(), null_mut(), null_mut()),
            0
        );
        let mut mode = std::mem::zeroed();
        assert_eq!(libc::tcgetattr(theirs, &mut mode), 0);
        mode.c_iflag &= !libc::IUTF8;
        assert_eq!(libc::tcsetattr(theirs, libc::TCSANOW, &mode), 0);
        (File::from_raw_fd(ours), File::from_raw_fd(theirs))
    };
    let mut setup = for_tailscale(&folder, &["setup"])
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(terminal.try_clone().unwrap())
        .stdout(terminal.try_clone().unwrap())
        .stderr(terminal)
        .spawn()
        .unwrap();
    let mut reader = owner.try_clone().unwrap();
    let (said, heard) = mpsc::channel();
    std::thread::spawn(move || {
        let mut part = [0; 4096];
        while let Ok(n @ 1..) = reader.read(&mut part) {
            let _ = said.send(String::from_utf8_lossy(&part[..n]).into_owned());
        }
    });
    let mut all = String::new();
    let mut waits_for = |what: &str, times: usize| {
        let until = Instant::now() + Duration::from_secs(30);
        while all.matches(what).count() < times {
            let left = until.saturating_duration_since(Instant::now());
            all += &heard.recv_timeout(left).unwrap_or_else(|_| panic!("{all}"));
        }
    };
    // What to do is said again after every Return.
    let again = "turn it on";
    waits_for("Do you listen", 1);
    owner.write_all(b"\r").unwrap();
    waits_for(again, 1);
    owner.write_all("ㅊ\x7fc\r".as_bytes()).unwrap();
    waits_for(again, 2);
    owner.write_all(b"\r").unwrap();
    waits_for(again, 3);
    // The end of the input is not kept from the owner.
    owner.write_all(b"\x04").unwrap();
    waits_for("cannot hear", 1);
    let _ = setup.kill();
    setup.wait().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn reading_is_optional_and_leaves_the_screen_out() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    #[cfg(unix)]
    tailscale(&folder, "echo '{}'");
    let plain = text(&status(&folder, &[]).await.stdout);
    assert!(plain.contains("Input not checked."), "{plain}");
    assert_eq!(phone.at().trees, 0);
    let read = async || {
        let out = status(&folder, &["--read", "--json"]).await;
        let said = text(&out.stdout);
        for private in ["Notes", "Password", "Save", common::APP, "hunter2"] {
            assert!(!said.contains(private), "{said}");
        }
        let report: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(report["checks"]["input"], "unchecked");
        report["checks"]["screen"].clone()
    };
    assert_eq!(read().await, "read");
    let said = text(&status(&folder, &["--try-seven"]).await.stdout);
    assert!(said.contains("Run this in a terminal"), "{said}");
    folder.protect(false, &[common::APP]);
    assert_eq!(read().await, "blocked");
    folder.rules(true);
    assert_eq!(read().await, "blocked");
    folder.rules(false);
    phone.at().front = orchardhand::control::Front::Locked;
    assert_eq!(read().await, "unchecked");
    let p = phone.at();
    assert_eq!((p.trees, p.captures, p.keys), (2, 0, 0));
    assert!(p.touches.is_empty() && p.buttons.is_empty() && p.launched.is_empty());
}

/// The entire conversation with the local process. No login, invitation, audio,
/// picture or screen contents go either way. A delivery receipt alone is not proof.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn only_the_owner_can_ask_for_a_tap_and_sent_is_not_verified() {
    use orchardhand::cli::{
        answer::{Answer, Ending, Request},
        devices::Found,
        wire::{self, FromKeeper, ToKeeper},
    };
    use std::io::{BufRead, Write};

    for (reply, result, wanted) in [
        ("n", "declined", "Input not checked."),
        ("", "declined", "Input not checked."),
        ("y", "sent", "Tap unconfirmed."),
        ("y", "lost", "Tap unconfirmed."),
        ("y", "handover", "Tap unconfirmed."),
        ("y", "refused", "No tap sent."),
        ("y", "changed", "Calculator changed from zero to seven."),
    ] {
        let folder = Folder::new();
        common::save(&folder);
        tailscale(&folder, "echo '{}'");
        let file = folder.0.join("state.json");
        let before = std::fs::read(&file).unwrap();
        let mut listener = wire::Listener::open(&folder.0).unwrap();
        let mut command = for_tailscale(&folder, &["status", "--try-seven"]);
        if result == "changed" {
            command
                .env_remove("REQUEST_METHOD")
                .env("HTTPS_PROXY", "http://127.0.0.1:1055");
        }
        let terminal = tokio::task::spawn_blocking(move || {
            let (ours, theirs) = common::terminal();
            let mut child = command
                .env("LC_ALL", "en_US.UTF-8")
                .stdin(theirs.try_clone().unwrap())
                .stdout(theirs)
                .spawn()
                .unwrap();
            drop(command);
            let mut reader = std::io::BufReader::new(ours);
            let mut said = String::new();
            let mut asked = 0;
            while let Ok(1..) = reader.read_line(&mut said) {
                // The echo of an empty answer is not another question.
                let times = said.matches("press Return to agree.").count();
                if times > asked {
                    asked = times;
                    writeln!(reader.get_mut(), "{reply}").unwrap();
                }
            }
            assert_eq!(asked, 1, "{said}");
            assert!(child.wait().unwrap().success());
            said
        });
        let mut calls = Vec::new();
        let serve = async {
            loop {
                let mut client = listener.accept().await.unwrap();
                let Ok((request, data)) = wire::receive::<ToKeeper>(&mut client).await else {
                    continue;
                };
                assert!(data.is_empty());
                let response = match request {
                    ToKeeper::Check { .. } => {
                        calls.push("connection");
                        let mut found = Found::new("saved", "tailscale");
                        found.connected = true;
                        FromKeeper::Described(found)
                    }
                    ToKeeper::Work {
                        request: Request::CheckScreen,
                        ..
                    } => {
                        calls.push("read");
                        FromKeeper::Done(Box::new(Answer::new(Ending::Ok, None)))
                    }
                    ToKeeper::Work {
                        request: Request::TrySeven,
                        ..
                    } => {
                        calls.push("tap");
                        assert_eq!(calls.len(), 3, "a second request after {result}");
                        match result {
                            "lost" => continue,
                            "handover" => {
                                wire::send(&mut client, &FromKeeper::HandingOver(None), &[])
                                    .await
                                    .unwrap();
                                continue;
                            }
                            "declined" => panic!("a tap was requested without agreement"),
                            _ => {}
                        }
                        let outcome = if result == "refused" {
                            Ending::NotSent
                        } else {
                            Ending::Sent
                        };
                        let mut answer = Answer::new(outcome, None);
                        answer.done = Some(usize::from(outcome == Ending::Sent));
                        answer.calculator_changed = (result == "changed").then_some(true);
                        FromKeeper::Done(Box::new(answer))
                    }
                    _ => panic!("unexpected request"),
                };
                wire::send(&mut client, &response, &[]).await.unwrap();
            }
        };
        let said = tokio::select! {
            result = terminal => result.unwrap(),
            _ = serve => unreachable!(),
        };
        assert!(said.contains(wanted), "{said}");
        assert_eq!(std::fs::read(file).unwrap(), before);
        let mut expected = vec!["connection", "read"];
        if reply == "y" {
            expected.push("tap");
        }
        assert_eq!(calls, expected);
    }
}

async fn runner_reply(folder: &Folder, body: &str, args: &[&str]) -> std::process::Output {
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let mut requests = Vec::new();
    let replies = async {
        loop {
            let mut stream = BufReader::new(listener.accept().await.unwrap().0);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            requests.push(line.trim().to_owned());
            while !line.ends_with("\r\n\r\n") {
                assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
            }
            let reply = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    };
    let args = [&["--runner", url.as_str()][..], args].concat();
    let out = tokio::select! {
        out = status(folder, &args) => out,
        _ = replies => unreachable!(),
    };
    assert_eq!(requests, ["GET /status HTTP/1.1"]);
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn a_runner_only_gets_the_connection_question() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let body = r#"{"value":{"ready":true}}"#;
    let out = runner_reply(&folder, body, &["--try-seven"]).await;
    let said = text(&out.stdout);
    assert!(said.contains("Screen reading not checked."), "{said}");
    assert!(said.contains("Input not checked."), "{said}");
    assert_eq!(phone.at().trees, 0);
    assert_eq!(phone.taps(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn runner_errors_keep_the_cause_and_hide_the_reply() {
    let folder = Folder::new();
    for (detail, cause) in [("stayed locked", Cause::Locked), ("odd", Cause::Unknown)] {
        let message = format!("{detail} com.example.private 192.0.2.1");
        let body = serde_json::json!({
            "value": {"error": "failed", "message": message}
        });
        for args in [
            &[][..],
            &["--verbose"],
            &["--json"],
            &["--verbose", "--json"],
        ] {
            let out = runner_reply(&folder, &body.to_string(), args).await;
            assert_eq!(out.status.code(), Some(1));
            for stream in [&out.stdout, &out.stderr] {
                assert!(!text(stream).contains("com.example.private"));
                assert!(!text(stream).contains("192.0.2.1"));
            }
            let message = cause.without_message().0;
            if args.contains(&"--json") {
                let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(answer["connected"], false);
                assert_eq!(answer["reason"]["code"], cause.as_str());
                assert_eq!(answer["reason"]["message"], message);
                assert_eq!(answer["next"], cause.next());
                let locked = (cause == Cause::Locked).then_some(true);
                assert_eq!(answer["locked"].as_bool(), locked);
            } else {
                let said = text(&out.stderr);
                assert!(said.contains(message));
                assert!(said.contains(&by_line(cause.next())));
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn runner_versions_are_bounded_and_never_change_readiness() {
    use serde_json::json;

    let folder = Folder::new();
    for (os, expected) in [
        (json!({"version": "27.0"}), "27.0"),
        (json!({"version": "27.2.1"}), "27.2.1"),
        (json!({"version": "999.999.999"}), "999.999.999"),
        (json!({}), "unknown"),
        (json!({"version": 27}), "unknown"),
        (json!({"version": "27.0\n\u{1b}\0\u{202e}"}), "unknown"),
        (json!({"version": "27.0 extra"}), "unknown"),
        (json!({"version": "27.0.0.1"}), "unknown"),
        (json!({"version": "27.0000"}), "unknown"),
        (json!({"version": "27..1"}), "unknown"),
    ] {
        let body = json!({"value": {"ready": true, "os": os}}).to_string();
        for args in [
            &[][..],
            &["--verbose"],
            &["--json"],
            &["--verbose", "--json"],
        ] {
            let out = runner_reply(&folder, &body, args).await;
            assert!(out.status.success());
            assert!(out.stderr.is_empty());
            if args.contains(&"--json") {
                let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(answer["connected"], true);
                assert_eq!(answer["way"], "runner");
                assert!(answer["reason"].is_null() && answer["next"].is_null());
                let fields = answer.as_object().unwrap();
                for (key, value) in fields {
                    if !matches!(key.as_str(), "connected" | "way") {
                        assert!(value.is_null());
                    }
                }
            } else {
                let ready = format!("ready (runner, iOS {expected})");
                let lines = [
                    ready.as_str(),
                    "Screen reading not checked.",
                    "Input not checked.",
                ];
                assert!(text(&out.stdout).lines().eq(lines));
            }
        }
    }
}
