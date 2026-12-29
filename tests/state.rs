//! `ohand state` as a real program, with a pretend iPhone.

mod common;

use std::{process::Stdio, time::Duration};

use common::{APP, BANK, Fake, Folder, keep, ohand, run, save, text};
use orchardhand::cli::{saved::Address, wire};
use orchardhand::control::{
    Device, Front,
    tree::{Orientation, RawElement, RawTree},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::timeout,
};

const LONG: Duration = Duration::from_secs(600);

async fn state(folder: &Folder) -> Value {
    let out = run(folder, &["state", "--json"]).await;
    let state: Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", text(&out.stderr)));
    assert_eq!(state["reason"].is_null(), out.status.success());
    state
}

fn parts(state: &Value) -> [&Value; 4] {
    ["place", "app", "covered_by", "keyboard"].map(|name| &state[name])
}

fn unknown() -> [Value; 4] {
    ["unknown"; 4].map(Value::from)
}

fn screen(app_name: &str, keys: &[&str]) -> RawTree {
    let key = |name: &&str| RawElement {
        name: Some((*name).into()),
        frame: Some([20.0, 700.0, 30.0, 40.0]),
        traits: Some(1 << 6),
        ..RawElement::default()
    };
    let text = RawElement {
        name: Some("Hello".into()),
        frame: Some([20.0, 100.0, 350.0, 40.0]),
        traits: Some(1 << 6),
        ..RawElement::default()
    };
    RawTree {
        size: Some((390.0, 844.0)),
        app_name: Some(app_name.into()),
        elements: [vec![text], keys.iter().map(key).collect()].concat(),
        has_ended: true,
        ..RawTree::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_connection_nothing_is_known_and_none_is_made() {
    let folder = Folder::new();
    save(&folder);
    let now = state(&folder).await;
    assert_eq!(parts(&now), unknown().each_ref());
    assert_eq!(now["age_ms"], "unknown");
    let out = run(&folder, &["state"]).await;
    assert!(text(&out.stdout).starts_with("Nothing is known"));
    let out = run(&folder, &["stop"]).await;
    assert!(text(&out.stdout).contains("No connection was open"));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_tells_what_other_commands_read_and_asks_for_nothing() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().tree = Some(RawTree {
        orientation: Some(Orientation::LandscapeLeft),
        ..screen("Notes", &[])
    });
    assert!(run(&folder, &["screen"]).await.status.success());
    let read = phone.at().trees;
    // Nobody asks what is in front now.
    phone.at().front = Front::Home;
    let now = state(&folder).await;
    assert_eq!(
        parts(&now),
        [&json!("app"), &json!(APP), &json!(null), &json!(null)]
    );
    assert!(now["age_ms"].is_u64() && now["at"].as_str().unwrap().contains('T'));
    assert_eq!(phone.at().trees, read);
    assert_eq!(now["orientation"], "landscape_left");
    let said = text(&run(&folder, &["state"]).await.stdout);
    assert!(said.contains(APP) && said.contains("It may have changed since."));

    // Something of iOS is on top of the app.
    phone.at().front = Front::App(APP.into());
    phone.at().tree = Some(screen(" ", &[]));
    run(&folder, &["screen"]).await;
    let now = state(&folder).await;
    assert_eq!((&now["place"], &now["app"]), (&json!("app"), &json!(APP)));
    assert_eq!(now["covered_by"], "system");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_input_ends_what_was_read() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    assert!(run(&folder, &["screen"]).await.status.success());
    assert_eq!(state(&folder).await["covered_by"], json!(null));
    let opened = run(&folder, &["open", "com.example.web"]).await;
    assert!(opened.status.success());
    let now = state(&folder).await;
    assert_eq!(now["app"], "com.example.web");
    assert_eq!(now["covered_by"], "unknown");
    assert_eq!(now["keyboard"], "unknown");
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_not_sure_when_a_change_can_go_unnoticed() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    // The screen is watched from the first press or touch on.
    let pressed = run(&folder, &["home"]).await;
    assert!(pressed.status.success(), "{}", text(&pressed.stderr));
    for flickers in [false, true, false] {
        phone.at().flickers = flickers;
        assert!(run(&folder, &["screen"]).await.status.success());
        assert_eq!(state(&folder).await["sure"], !flickers);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owners_rules_count_here_too() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    assert!(run(&folder, &["screen"]).await.status.success());
    folder.protect(false, &[BANK, APP]);
    assert_eq!(parts(&state(&folder).await), unknown().each_ref());
    run(&folder, &["status"]).await;
    let now = state(&folder).await;
    assert_eq!(
        (&now["place"], &now["app"]),
        (&json!("app"), &json!("hidden"))
    );
    assert_eq!(
        (&now["at"], &now["age_ms"]),
        (&json!("unknown"), &json!("unknown"))
    );
    assert_eq!(now["sure"], false);
    let said = text(&run(&folder, &["state"]).await.stdout);
    assert!(!said.contains(APP));

    folder.rules(true);
    let now = state(&folder).await;
    assert_eq!(parts(&now), unknown().each_ref());
    assert_eq!(now["reason"]["code"], "taken_over");
}

#[tokio::test(flavor = "multi_thread")]
async fn it_does_not_wait_for_a_command_that_runs() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    assert!(run(&folder, &["screen"]).await.status.success());
    let steps = folder.0.join("steps");
    std::fs::write(&steps, "open com.example.web\nwait 60\n").unwrap();
    let args = ["run", steps.to_str().unwrap()];
    let answered = async {
        while state(&folder).await["app"] != "com.example.web" {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::select! {
        out = run(&folder, &args) => panic!("it ended first: {}", text(&out.stderr)),
        done = tokio::time::timeout(Duration::from_secs(30), answered) => done.unwrap(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_again_and_again_does_not_keep_the_connection_open() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, Duration::from_secs(3)).await;
    assert!(run(&folder, &["screen"]).await.status.success());
    let mut answers = 0;
    let ends = async {
        while !keeping.is_finished() {
            answers += usize::from(state(&folder).await["app"] == APP);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(30), ends).await;
    assert!(ended.is_ok(), "it still runs after {answers} answers");
    assert!(answers > 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn after_the_owner_had_control_it_starts_anew() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    assert!(run(&folder, &["screen"]).await.status.success());
    assert_eq!(state(&folder).await["app"], APP);
    run(&folder, &["take"]).await;
    run(&folder, &["status"]).await;
    assert_eq!(state(&folder).await["reason"]["code"], "taken_over");
    let given = run(&folder, &["give"]).await;
    assert!(given.status.success(), "{}", text(&given.stderr));
    let now = state(&folder).await;
    assert_eq!(now["reason"], json!(null));
    assert_eq!(parts(&now), unknown().each_ref());
    assert_eq!(now["at"], "unknown");
    assert!(run(&folder, &["screen"]).await.status.success());
    assert_eq!(state(&folder).await["app"], APP);
}

/// Without asking the iPhone, over every connection, and without keeping one open.
#[tokio::test(flavor = "multi_thread")]
async fn whoever_watches_hears_what_changes() {
    let (phone, folder) = (Fake::new(), Folder::new());
    save(&folder);
    let mut watching = tokio::process::Command::from(ohand(&folder));
    watching.args(["state", "--watch", "--json"]);
    watching.stdin(Stdio::null()).stdout(Stdio::piped());
    let mut watching = watching.kill_on_drop(true).spawn().unwrap();
    let mut lines = BufReader::new(watching.stdout.take().unwrap()).lines();
    let mut next = async || {
        let line = timeout(Duration::from_secs(20), lines.next_line()).await;
        let line = line.expect("nothing came").unwrap().expect("it ended");
        serde_json::from_str::<Value>(&line).unwrap()
    };
    assert_eq!(parts(&next().await), unknown().each_ref());

    let _keeping = keep(&folder, &phone, LONG).await;
    phone.at().tree = Some(screen("Notes", &[]));
    assert!(run(&folder, &["screen"]).await.status.success());
    let read = phone.at().trees;
    let mut now = next().await;
    // The app may be told before the rest.
    while now["covered_by"] == "unknown" {
        now = next().await;
    }
    assert_eq!((&now["app"], &now["keyboard"]), (&json!(APP), &json!(null)));

    phone.at().front = Front::App(BANK.into());
    run(&folder, &["screen"]).await;
    let hidden = next().await;
    assert_eq!(
        (&hidden["app"], &hidden["at"]),
        (&json!("hidden"), &json!("unknown"))
    );
    run(&folder, &["take"]).await;
    assert_eq!(next().await["reason"]["code"], "taken_over");
    run(&folder, &["give"]).await;
    assert_eq!(parts(&next().await), unknown().each_ref());
    assert_eq!(phone.at().trees, read);
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_only_watches_keeps_no_connection_open() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, Duration::from_secs(1)).await;
    let watching = run(&folder, &["state", "--watch"]);
    let ended = async { timeout(Duration::from_secs(20), keeping).await };
    tokio::select! {
        _ = watching => panic!("it stopped watching"),
        ended = ended => ended.expect("it goes on").unwrap().unwrap(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_can_wait_for_news_about_the_screen() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    let wait = ["wait", "screen.state", "--timeout", "20", "--json"];
    let (told, ()) = tokio::join!(run(&folder, &wait), async {
        // Nobody can tell from outside when it waits.
        tokio::time::sleep(Duration::from_secs(2)).await;
        run(&folder, &["screen"]).await;
    });
    let told: Value = serde_json::from_slice(&told.stdout).unwrap();
    assert_eq!(told["outcome"], "came", "{told}");
    // It leaves the control of whoever makes it.
    assert!(!told.to_string().contains(APP));
}

/// Also with a keyboard on the screen, because that needs another part of the reading.
#[tokio::test(flavor = "multi_thread")]
async fn it_knows_only_what_was_good_enough_for_an_answer() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let _keeping = keep(&folder, &phone, LONG).await;
    for last in [screen(" ", &[]), screen("Notes", &["ㅁ", "ㄴ", "ㅇ"])] {
        let first = phone.at().trees;
        phone.at().tree_time = Duration::from_millis(400);
        phone.at().tree = Some(titled("One", screen("Notes", &[])));
        phone.at().moves();
        let changes = async {
            for (n, tree) in [(1, titled("Two", screen("Notes", &[]))), (2, last)] {
                while phone.at().trees < first + n + 1 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                phone.at().tree = Some(tree);
            }
            std::future::pending::<()>().await;
        };
        let out = tokio::select! {
            out = run(&folder, &["screen"]) => out,
            () = changes => unreachable!(),
        };
        assert!(!out.status.success(), "{}", text(&out.stdout));
        let now = state(&folder).await;
        assert_eq!(
            parts(&now),
            [
                &json!("app"),
                &json!(APP),
                &json!("unknown"),
                &json!("unknown")
            ]
        );
    }
}

fn titled(title: &str, mut tree: RawTree) -> RawTree {
    tree.elements[0].name = Some(title.into());
    tree
}

/// After this the iPhone is ready for input, and the next tap needs no other picture.
async fn tap(folder: &Folder) {
    let picture = folder.0.join("now.png");
    let look = ["screen", "--image", picture.to_str().unwrap()];
    assert!(run(folder, &look).await.status.success());
    let tapped = run(folder, &["tap", "0.5", "0.5"]).await;
    assert!(tapped.status.success(), "{}", text(&tapped.stdout));
    assert!(run(folder, &look).await.status.success());
}

/// It begins to tell with the first input.
#[tokio::test(flavor = "multi_thread")]
async fn one_can_wait_for_what_the_iphone_tells_on_its_own() {
    let notes = Front::App("com.example.notes".into());
    let (mut phone, folder) = (orchardhand::fake::Fake::default(), Folder::new());
    phone.tells();
    let mut fronts = phone.fronts().unwrap();
    let (dir, address, iphone) = (folder.0.clone(), save(&folder), phone.clone());
    folder.protect(false, &[BANK]);
    let keeping = async move { orchardhand::cli::keeper::keep(&dir, address, iphone, LONG).await };
    let _keeping = common::has_begun(&folder, tokio::spawn(keeping)).await;
    let mut waits = async |event: &str, seconds: &str, act: &dyn Fn()| {
        phone.show(notes.clone());
        // Until the fake reports Notes, screen and tap can still see the lock screen.
        let ready = fronts.wait_for(|heard| heard.as_ref().is_some_and(|h| h.front == notes));
        timeout(Duration::from_secs(20), ready)
            .await
            .expect("the iPhone did not report Notes")
            .unwrap();
        tap(&folder).await;
        let wait = ["wait", event, "--timeout", seconds, "--json"];
        let (told, ()) = tokio::join!(run(&folder, &wait), async {
            // Nobody can tell from outside when it waits.
            tokio::time::sleep(Duration::from_secs(2)).await;
            act();
        });
        let told: Value = serde_json::from_slice(&told.stdout).unwrap();
        (
            told["outcome"].clone(),
            told["event"].clone(),
            told["reason"].clone(),
        )
    };
    let (outcome, event, _) =
        waits("app.changed", "20", &|| phone.show(Front::App(BANK.into()))).await;
    assert_eq!((outcome, &event["app"]), ("came".into(), &json!("hidden")));
    assert!(!event.to_string().contains(BANK));
    let (outcome, event, _) = waits("app.changed", "20", &|| phone.show(Front::Home)).await;
    assert_eq!((outcome, &event["place"]), ("came".into(), &json!("home")));
    let (outcome, event, _) = waits("phone.locked", "20", &|| phone.show(Front::Locked)).await;
    assert_eq!(
        (outcome, &event["type"]),
        ("came".into(), &json!("phone.locked"))
    );
    // It told all the time, and then not any more.
    assert_eq!(waits("app.changed", "4", &|| ()).await.0, "timed_out");
    let take = || {
        let store = orchardhand::serve::state::Store::open(&folder.0).unwrap();
        orchardhand::serve::handover::take(&store).unwrap();
    };
    let (outcome, _, reason) = waits("app.changed", "4", &take).await;
    assert_eq!(outcome, "unknown");
    assert!(
        reason.as_str().unwrap().contains("all the time"),
        "{reason}"
    );
}

/// A command that finds the connection broken does not end the process before that is told.
#[tokio::test(flavor = "multi_thread")]
async fn one_can_wait_for_the_loss_of_the_connection() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, Duration::from_secs(8)).await;
    tap(&folder).await;
    // One listener is there even if starting the command below takes a while. It
    // leaves the answer in the pipe until the command has received its own.
    let mut slow = wire::connect(&folder.0).await.unwrap();
    let request = wire::ToKeeper::Await {
        version: wire::VERSION.into(),
        address: Address::load(&folder.0).unwrap().unwrap(),
        event: orchardhand::notices::Kind::Lost,
        millis: 25_000,
    };
    wire::send(&mut slow, &request, &[]).await.unwrap();
    let wait = ["wait", "control.lost", "--timeout", "25", "--json"];
    let (told, ()) = tokio::join!(run(&folder, &wait), async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        phone.at().breaks = true;
        phone.at().reachable = false;
        run(&folder, &["tap", "0.5", "0.5"]).await;
    });
    let told: Value = serde_json::from_slice(&told.stdout).unwrap();
    assert_eq!(told["outcome"], "came", "{told}");
    assert_eq!(told["event"]["type"], "control.lost");

    let (reply, _) = wire::receive::<Value>(&mut slow).await.unwrap();
    assert_eq!(reply["told"]["outcome"], "came", "{reply}");
    assert_eq!(reply["told"]["event"]["type"], "control.lost");
    let closed = timeout(Duration::from_millis(200), wire::until_left(&mut slow));
    assert!(closed.await.is_err(), "the process closed the pipe first");
    drop(slow);
    timeout(Duration::from_secs(10), keeping)
        .await
        .expect("the process stayed after both readers left")
        .unwrap()
        .unwrap();
}

/// It answers, so it is not lost, but the process does not stay for whoever only watches.
#[tokio::test(flavor = "multi_thread")]
async fn a_locked_iphone_that_lets_nobody_in_ends_the_wait_and_the_process() {
    let (phone, folder) = (Fake::new(), Folder::new());
    let keeping = keep(&folder, &phone, Duration::from_secs(8)).await;
    tap(&folder).await;
    let mut watch = tokio::process::Command::from(ohand(&folder));
    watch.args(["state", "--watch"]).stdout(Stdio::null());
    let _watching = watch.kill_on_drop(true).spawn().unwrap();
    let wait = ["wait", "control.lost", "--timeout", "29", "--json"];
    let (told, ()) = tokio::join!(run(&folder, &wait), async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let break_it = || {
            let mut phone = phone.at();
            phone.breaks = true;
            phone.reachable = false;
            phone.unreachable = "the iPhone stayed locked; unlock it and try again";
        };
        break_it();
        run(&folder, &["tap", "0.5", "0.5"]).await;
    });
    let told: Value = serde_json::from_slice(&told.stdout).unwrap();
    assert_eq!(told["outcome"], "unknown", "{told}");
    let reason = told["reason"].as_str().unwrap();
    assert!(reason.contains("may be locked"), "{told}");
    let ended = timeout(Duration::from_secs(60), keeping).await;
    ended.expect("it goes on").unwrap().unwrap();
}
