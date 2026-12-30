//! Several steps in one request.

use super::*;
use crate::{
    cli::runs,
    control::tree::{Orientation, RawElement, RawTree},
};

const OTHER: &str = "com.example.other";

fn tap(x: f64) -> Value {
    json!({ "action": "tap", "x": x, "y": 0.5 })
}

fn open_step(app: &str) -> Value {
    json!({ "action": "open_app", "app": app })
}

fn act(action: &str) -> Value {
    json!({ "action": action })
}

impl Server {
    /// Looks first and then sends these steps.
    pub(super) async fn batch(&self, steps: Value) -> Value {
        let capture = self.look().await;
        let batch = json!({ "steps": steps, "capture": capture });
        result(self.call("iphone_batch", batch)).await
    }
}

#[tokio::test]
async fn does_the_steps_in_order_and_shows_the_end() {
    let server = start(Fake::default()).await;
    let answer = server
        .batch(json!([
            tap(0.1),
            tap(0.2),
            { "action": "scroll", "direction": "down" },
            act("picture"),
            open_step(OTHER),
            { "action": "wait_for_app", "app": OTHER, "seconds": 0 },
            { "action": "pause", "seconds": 0.05 },
            tap(0.3),
            act("home"),
            act("back"),
        ]))
        .await;
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "sent", "{answer}");
    assert_eq!(
        (&report["done"], &report["app"]),
        (&10.into(), &OTHER.into())
    );
    assert_eq!(report["pictures"], json!([4]));
    assert_eq!(images(&answer), 2);
    assert_eq!(
        server.phone.actions(),
        [
            "down 0.1 0.5",
            "up 0.1 0.5",
            "down 0.2 0.5",
            "up 0.2 0.5",
            "down 0.5 0.7",
            "up 0.5 0.35",
            "open com.example.other",
            "down 0.3 0.5",
            "up 0.3 0.5",
            "home",
            "open com.example.other",
        ]
    );
    assert_eq!(server.phone.connections(), 1);
    // The picture at the end is a look for the next input.
    let next = json!({ "x": 0.5, "y": 0.5, "capture": report["capture"] });
    assert_eq!(server.outcome("iphone_tap", next).await.0, "sent");
    let log = logged_actions(&server.store, "iphone_tap", "sent").await;
    assert!(log.contains("iphone_batch") && log.contains("sent 10 of 10"));
    assert!(!log.contains("0.3"), "{log}");
}

#[tokio::test]
async fn only_a_wait_for_the_app_that_appeared_can_confirm_a_switch() {
    for wanted in [OTHER, APP] {
        let server = start(Fake::default()).await;
        let phone = server.phone.clone();
        server
            .phone
            .during_input(move || phone.show(app_in_front(OTHER)));
        let wait = json!({ "action": "wait_for_app", "app": wanted, "seconds": 0 });
        let answer = server.batch(json!([tap(0.1), wait, act("home")])).await;
        let report = &answer["structuredContent"];
        if wanted == OTHER {
            assert_eq!(report["done"], 3, "{answer}");
            assert!(report["stopped"].is_null());
            assert_eq!(
                server.phone.actions(),
                ["down 0.1 0.5", "up 0.1 0.5", "home"]
            );
        } else {
            assert_eq!(report["done"], 0, "{answer}");
            assert_eq!(report["stopped"]["step"], 1, "{answer}");
            assert_eq!(server.phone.actions(), ["down 0.1 0.5", "up 0.1 0.5"]);
        }
    }
}

#[tokio::test]
async fn a_batch_uses_up_its_capture() {
    let server = start(Fake::default()).await;
    let batch = json!({ "steps": [tap(0.1)], "capture": server.look().await, "show": false });
    let answer = result(server.call("iphone_batch", batch.clone())).await;
    assert_eq!(answer["structuredContent"]["outcome"], "sent");
    assert_eq!(images(&answer), 0);
    let before = server.phone.actions();
    let again = result(server.call("iphone_batch", batch)).await;
    assert_eq!(again["structuredContent"]["outcome"], "not_sent");
    assert_eq!(server.phone.actions(), before);
}

#[tokio::test]
async fn refuses_a_batch_that_cannot_work_as_a_whole() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    let picture = act("picture");
    for (steps, capture) in [
        (json!([]), Some(capture)),
        (json!([act("picture")]), Some(capture)),
        (json!([tap(0.1)]), None),
        (json!([tap(0.1), tap(1.1)]), Some(capture)),
        (
            json!([tap(0.1), { "action": "pause", "seconds": 11 }]),
            Some(capture),
        ),
        (
            json!([tap(0.1), { "action": "pause", "seconds": -1 }]),
            Some(capture),
        ),
        (
            json!([tap(0.1), picture, picture, picture, picture]),
            Some(capture),
        ),
        (Value::from(vec![tap(0.1); 21]), Some(capture)),
        (json!([tap(0.1), open_step(VAULT)]), Some(capture)),
        (json!([tap(0.1), open_step("Passwords")]), Some(capture)),
        (
            json!([tap(0.1), { "action": "wait_for_app", "app": VAULT }]),
            Some(capture),
        ),
    ] {
        let batch = json!({ "steps": steps, "capture": capture });
        let answer = result(server.call("iphone_batch", batch)).await;
        let report = &answer["structuredContent"];
        assert_eq!(report["outcome"], "not_sent", "{steps}: {answer}");
        assert_eq!(report["done"], 0);
        assert_eq!(answer["isError"], true);
    }
    server.assert_untouched();
}

#[tokio::test]
async fn a_protected_app_ends_a_batch_and_stays_unseen() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    let phone = server.phone.clone();
    server
        .phone
        .during_input(move || phone.show_during_look(app_in_front(VAULT)));
    let steps = json!([tap(0.1), act("picture"), tap(0.2)]);
    let batch = json!({ "steps": steps, "capture": capture });
    let answer = result(server.call("iphone_batch", batch)).await;
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "partly_sent", "{answer}");
    assert_eq!(
        (&report["done"], &report["stopped"]["step"]),
        (&1.into(), &2.into())
    );
    assert_eq!(images(&answer), 0);
    assert!(!answer.to_string().contains(VAULT));
    assert_eq!(server.phone.actions(), ["down 0.1 0.5", "up 0.1 0.5"]);

    // Not at the end either.
    server.phone.show(app_in_front(APP));
    let capture = server.look().await;
    let phone = server.phone.clone();
    server
        .phone
        .during_input(move || phone.show_during_look(app_in_front(VAULT)));
    let batch = json!({ "steps": [tap(0.1)], "capture": capture });
    let answer = result(server.call("iphone_batch", batch)).await;
    assert_eq!(images(&answer), 0, "{answer}");
    assert!(!answer.to_string().contains(VAULT));
}

#[tokio::test]
async fn does_not_go_back_to_a_protected_app() {
    let server = start(Fake::default()).await;
    let steps = json!([open_step(OTHER), open_step(APP)]);
    assert_eq!(server.batch(steps).await["structuredContent"]["done"], 2);
    server
        .store
        .update(|s| s.protected.insert(OTHER.into()))
        .unwrap();
    let before = server.phone.actions();
    let answer = server.batch(json!([act("back")])).await;
    assert_eq!(
        answer["structuredContent"]["outcome"], "not_sent",
        "{answer}"
    );
    assert_eq!(server.phone.actions(), before);
}

/// Does something while the second step runs. That one never ends by itself, so
/// this does not depend on how fast the computer is.
async fn while_running(change: impl FnOnce(&Store)) -> (Server, Value) {
    let server = start(Fake::with(Trouble::LaterSilence)).await;
    let steps = json!([
        open_step(OTHER),
        open_step(APP),
        open_step(OTHER),
        act("home")
    ]);
    let batch = server.call("iphone_batch", json!({ "steps": steps }));
    let began = std::time::Instant::now();
    let (answer, ()) = tokio::join!(result(batch), async {
        wait_while!(server.phone.actions().len() < 2);
        change(&server.store);
    });
    // Otherwise the step only ended because the iPhone did not answer.
    assert!(began.elapsed() < quick().open);
    let before = server.phone.actions();
    sleep(2 * SLOW).await;
    assert_eq!(server.phone.actions(), before, "nothing comes later");
    assert_eq!(before.len(), 2);
    (server, answer)
}

#[tokio::test]
async fn taking_control_or_protecting_an_app_ends_a_batch() {
    let take = while_running(|s| {
        s.update(|s| s.take()).unwrap();
    });
    // Not even when control is back before the server noticed.
    let both = while_running(|s| {
        s.update(|s| (s.take(), s.give())).unwrap();
    });
    // Not one that the batch names, because it could still get there.
    let protect = while_running(|s| {
        s.update(|s| s.protected.insert("com.example.new".into()))
            .unwrap();
    });
    let (take, both, protect) = tokio::join!(take, both, protect);
    for ((server, answer), taken) in [(take, true), (both, true), (protect, false)] {
        let report = &answer["structuredContent"];
        assert_eq!(report["reason"] == "taken_over", taken, "{answer}");
        assert_eq!(server.phone.looks(), 0, "it was stopped");
        assert_eq!(report["recovery"]["screen"], "not_compared");
        assert_eq!(report["outcome"], "unknown", "{answer}");
        assert_eq!(
            (&report["done"], &report["stopped"]["step"]),
            (&1.into(), &2.into())
        );
        assert_eq!(images(&answer), 0);
        let log = logged_actions(&server.store, "iphone_batch", "unknown").await;
        assert!(log.contains("unknown after 1 of 4"), "{log}");
    }
}

#[tokio::test]
async fn taking_control_for_a_moment_between_two_steps_ends_a_batch() {
    let steps = json!([
        open_step(OTHER),
        { "action": "pause", "seconds": 0.05 },
        open_step(APP)
    ]);
    let server = start(Fake::default()).await;
    server.phone.during_input(take_and_give(&server.store));
    let batch = server.call("iphone_batch", json!({ "steps": steps }));
    let answer = result(batch).await;
    assert_eq!(server.phone.actions(), [format!("open {OTHER}")]);
    let report = &answer["structuredContent"];
    assert_eq!(report["reason"], "taken_over", "{answer}");
    // And the agent has to look before it goes on.
    let again = json!({ "steps": [act("home")] });
    let again = result(server.call("iphone_batch", again)).await;
    assert_eq!(again["structuredContent"]["outcome"], "not_sent", "{again}");
    server.look().await;
    let home = json!({ "steps": [act("home")] });
    let home = result(server.call("iphone_batch", home)).await;
    assert_eq!(home["structuredContent"]["outcome"], "sent", "{home}");
}

#[tokio::test]
async fn an_agent_that_leaves_ends_its_batch_and_has_to_look() {
    let server = start(Fake::with(Trouble::Slow)).await;
    let steps = json!([
        open_step(OTHER),
        open_step(APP),
        open_step(OTHER),
        open_step(APP)
    ]);
    let batch = server.raw("iphone_batch", json!({ "steps": steps }));
    let stream = server.send(&batch).await;
    in_use(&server.phone).await;
    drop(stream);
    sleep(4 * SLOW).await;
    let before = server.phone.actions();
    assert!(before.len() < 3, "{before:?}");
    server.phone.trouble(Trouble::None);
    let home = json!({ "steps": [act("home")] });
    let refused = result(server.call("iphone_batch", home.clone())).await;
    assert_eq!(
        refused["structuredContent"]["outcome"], "not_sent",
        "{refused}"
    );
    assert_eq!(server.phone.actions(), before);
    server.look().await;
    let done = result(server.call("iphone_batch", home)).await;
    assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
}

#[tokio::test]
async fn a_batch_stops_at_a_step_that_may_have_arrived() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    server.phone.trouble(Trouble::AfterAction);
    let steps = json!([act("home"), tap(0.1), tap(0.2)]);
    let batch = json!({ "steps": steps, "capture": capture });
    let answer = result(server.call("iphone_batch", batch)).await;
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "unknown", "{answer}");
    assert_eq!(
        (&report["done"], &report["stopped"]["step"]),
        (&0.into(), &1.into())
    );
    assert_eq!(report["recovery"]["step"], 1);
    assert_eq!(report["recovery"]["delivery"], "uncertain");
    assert_eq!(report["recovery"]["screen"], "not_compared");
    assert!(
        report["recovery"]["advice"]
            .as_str()
            .unwrap()
            .contains("Do not replay")
    );
    assert_eq!(server.phone.actions(), ["home"], "never repeated");
}

#[tokio::test]
async fn a_batch_needs_the_same_permissions_as_its_steps() {
    let server = start(Fake::default()).await;
    let connect = |read| {
        let rights = Rights {
            read,
            control: !read,
        };
        connect(&server.store, rights, &server.site.resource())
            .1
            .access
    };
    let (reader, blind) = (connect(true), connect(false));
    let steps = json!({ "steps": [act("home")] });
    let refused = server.call_as(Some(&reader), "iphone_batch", steps.clone());
    assert_eq!(refused.send().await.unwrap().status(), 403);
    server.assert_untouched();

    let done = result(server.call_as(Some(&blind), "iphone_batch", steps)).await;
    assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
    assert_eq!(images(&done), 0);
    for step in [
        act("picture"),
        json!({"action": "wait_for_app", "app": OTHER}),
    ] {
        let steps = json!({ "steps": [act("home"), step] });
        let refused = result(server.call_as(Some(&blind), "iphone_batch", steps)).await;
        let report = &refused["structuredContent"];
        assert_eq!(report["outcome"], "not_sent");
        assert_eq!(
            report["stopped"]["reason"],
            access::NO_PERMISSION,
            "{report}"
        );
    }
    assert_eq!(server.phone.actions(), ["home"]);
}

#[tokio::test]
async fn a_batch_reports_a_picture_failure_in_its_own_words() {
    let server = start(Fake::with(Trouble::Look)).await;
    let steps = json!({ "steps": [act("home"), act("picture")], "show": false });
    let answer = result(server.call("iphone_batch", steps)).await;
    assert_eq!(
        answer["structuredContent"]["stopped"]["reason"],
        "the iPhone could not complete the request",
        "{answer}"
    );
    assert!(!answer.to_string().contains("Account 1234"));
}

#[tokio::test]
async fn a_batch_says_when_a_finger_may_still_be_down() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    server.phone.trouble(Trouble::Lift);
    let batch = json!({ "steps": [tap(0.1), act("home")], "capture": capture });
    let answer = result(server.call("iphone_batch", batch)).await;
    assert_eq!(
        answer["structuredContent"]["outcome"], "unknown",
        "{answer}"
    );
    let detail = answer["structuredContent"]["detail"].as_str().unwrap();
    assert!(detail.contains("did not confirm"), "{answer}");
    let log = logged_actions(&server.store, "iphone_batch", "unknown").await;
    assert!(log.contains("may still be pressed"), "{log}");
    assert!(!server.phone.actions().contains(&"home".to_owned()));
}

/// Whichever way the owner ends it, only the agent that it is about stops.
#[tokio::test]
async fn a_batch_and_what_waits_stop_when_the_agent_may_no_longer_act() {
    type Change = fn(&mut state::State, &str);
    let changes: [(&str, Change); 3] = [
        ("disconnect", |s, id| {
            s.connections.remove(id);
        }),
        ("disconnect --all", |s, _| {
            s.disconnect_all();
        }),
        ("no control", |s, id| {
            s.connections.get_mut(id).unwrap().rights.control = false;
        }),
    ];
    let paused = json!([
        tap(0.1),
        { "action": "pause", "seconds": 10 },
        { "action": "pause", "seconds": 10 },
        tap(0.2),
        tap(0.3),
        tap(0.4)
    ]);
    let quick: Vec<_> = (0..20).map(|_| tap(0.1)).collect();
    for (name, change) in changes {
        for (steps, named) in [
            (paused.clone(), false),
            (paused.clone(), true),
            (json!(quick), false),
        ] {
            let server = start(Fake::default()).await;
            let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
            let mut batch = json!({ "steps": steps, "capture": server.look().await });
            if named {
                batch["name"] = json!("morning");
            }
            let running = result(server.call("iphone_batch", batch));
            let waiting = async {
                in_use(&server.phone).await;
                result(server.call("iphone_open_app", open_app())).await
            };
            let of_other = async {
                in_use(&server.phone).await;
                sleep(Duration::from_millis(20)).await;
                let open = json!({ "app": OTHER });
                let call = server.call_as(Some(&other.access), "iphone_open_app", open);
                result(call).await
            };
            let end = async {
                in_use(&server.phone).await;
                sleep(Duration::from_millis(150)).await;
                server.store.update(|s| change(s, &server.id)).unwrap();
                server.phone.actions().len()
            };
            let all = async { tokio::join!(running, waiting, of_other, end) };
            let all = timeout(Duration::from_secs(20), all).await;
            // The pauses alone would take that long.
            let (batch, waiting, of_other, taps) = all.expect(name);
            let case = format!("{name}: {batch}");
            assert_eq!(
                batch["structuredContent"]["outcome"], "partly_sent",
                "{case}"
            );
            assert_eq!(images(&batch), 0, "{case}");
            let kept = runs::list(server.store.dir()).unwrap();
            let kept: Vec<_> = kept.iter().map(|run| run.state).collect();
            let expected: &[_] = if named { &[runs::State::Partial] } else { &[] };
            assert_eq!(kept, expected, "{case}");
            assert_eq!(
                waiting["structuredContent"]["outcome"], "not_sent",
                "{name}"
            );
            let actions = server.phone.actions();
            assert!(!actions.contains(&format!("open {APP}")), "{name}");
            // One more may have been on its way.
            let later = actions.iter().skip(taps).filter(|a| a.starts_with("down"));
            assert!(later.count() <= 1, "{name}: {actions:?}");
            let lifted = |what: &str| actions.iter().filter(|a| a.starts_with(what)).count();
            assert_eq!(lifted("down"), lifted("up"), "{name}");
            let goes_on = name != "disconnect --all";
            let outcome = &of_other["structuredContent"]["outcome"];
            assert_eq!(outcome == "sent", goes_on, "{name}: {of_other}");
        }
    }
}

#[tokio::test]
async fn a_batch_with_a_name_does_not_run_twice_at_a_time() {
    let server = start(Fake::with(Trouble::Slow)).await;
    let named = |name: &str| json!({ "steps": [act("home")], "name": name });
    let folder = server.store.dir().to_owned();
    let (first, second) = tokio::join!(
        result(server.call("iphone_batch", named("morning"))),
        async {
            wait_while!(runs::list(&folder).unwrap().is_empty());
            result(server.call("iphone_batch", named("Morning"))).await
        }
    );
    assert_eq!(first["structuredContent"]["outcome"], "sent", "{first}");
    let second = &second["structuredContent"];
    assert_eq!(second["outcome"], "not_sent", "{second}");
    let why = second["stopped"]["reason"].as_str().unwrap();
    assert!(why.contains("already"), "{why}");
    assert_eq!(server.phone.actions(), ["home"]);
    let ran = runs::list(&folder).unwrap();
    assert_eq!((ran.len(), ran[0].state), (1, runs::State::Sent));

    assert!(ran[0].by.is_some());

    // It is the same routine when the person runs it.
    let held = runs::Run::start(&folder, None, "morning", None).unwrap();
    let held = held.unwrap();
    let both = result(server.call("iphone_batch", named("morning"))).await;
    assert_eq!(both["structuredContent"]["outcome"], "not_sent", "{both}");
    assert_eq!(both["structuredContent"]["reason"], "already_running");
    drop(held);
    let wrong = result(server.call("iphone_batch", named("../x"))).await;
    assert_eq!(wrong["structuredContent"]["outcome"], "not_sent", "{wrong}");
    assert!(wrong.to_string().contains("up to 40 letters"), "{wrong}");

    std::fs::write(folder.join("runs.json"), "{").unwrap();
    let damaged = result(server.call("iphone_batch", named("morning"))).await;
    let said = damaged.to_string();
    assert!(
        said.contains("cannot be used, so nothing was sent"),
        "{said}"
    );
    let path = folder.to_str().unwrap();
    assert!(
        !said.contains(path) && !said.contains("runs.json"),
        "{said}"
    );
    assert_eq!(server.phone.actions(), ["home"]);
}

#[tokio::test]
async fn a_batch_with_a_name_runs_only_once_in_its_time() {
    let server = start(Fake::default()).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    let folder = server.store.dir().to_owned();
    let daily = |name: &str| json!({ "steps": [act("home")], "name": name, "once_per": "12h" });
    let send = |token: &str, batch: Value| {
        let call = server.call_as(Some(token), "iphone_batch", batch);
        async { result(call).await["structuredContent"].clone() }
    };
    let why = |report: &Value| report["stopped"]["reason"].as_str().unwrap().to_owned();
    let person = |once_per: Option<u64>| {
        let once_per = once_per.map(Duration::from_secs);
        runs::Run::start(&folder, None, "morning", once_per).unwrap()
    };

    // Then an agent has to look first.
    let returned = || async {
        let look = server.call_as(Some(&other.access), "iphone_screenshot", json!({}));
        result(look).await;
    };

    // What is refused does not use up the name.
    let mut blind = daily("morning");
    blind["steps"] = json!([tap(0.1)]);
    let refused = send(&other.access, blind).await;
    assert_eq!(refused["outcome"], "not_sent", "{refused}");
    server.store.update(|s| s.take()).unwrap();
    let refused = send(&other.access, daily("morning")).await;
    assert_eq!(refused["reason"], "taken_over", "{refused}");
    server.store.update(|s| s.give()).unwrap();
    let refused = send(&other.access, daily("morning")).await;
    assert_eq!(refused["outcome"], "not_sent", "{refused}");
    returned().await;

    let first = send(&other.access, daily("morning")).await;
    assert_eq!(first["outcome"], "sent", "{first}");
    let again = send(&other.access, daily("Morning")).await;
    assert_eq!(
        (&again["outcome"], &again["reason"]),
        (&"not_sent".into(), &"already_done".into())
    );
    assert!(!why(&again).contains("not yours"), "{again}");
    server.store.update(|s| s.take()).unwrap();
    let refused = send(&other.access, daily("morning")).await;
    assert_eq!(refused["reason"], "taken_over", "{refused}");
    assert!(!why(&refused).contains("morning"), "{refused}");
    server.store.update(|s| s.give()).unwrap();
    returned().await;
    // Every other one sees it too, but not who it was.
    let report = result(server.call("iphone_batch", daily("morning"))).await;
    let report = &report["structuredContent"];
    assert_eq!(report["reason"], "already_done", "{report}");
    assert!(why(report).contains("not yours"), "{report}");
    assert!(!why(report).contains("Test"), "{report}");
    assert_eq!(person(Some(60)).unwrap_err().code, "already_done");
    assert_eq!(server.phone.actions(), ["home"]);

    // Nobody knows how far these came.
    for state in [runs::State::Partial, runs::State::Unknown] {
        person(None).unwrap().finish(state);
        let report = send(&other.access, daily("morning")).await;
        assert_eq!(report["outcome"], "not_sent", "{report}");
        assert_eq!(report["reason"], "run_unclear", "{report}");
        let why = why(&report);
        assert!(
            why.contains(state.as_str()) && why.contains("Ask the user to look"),
            "{why}"
        );
    }
    assert_eq!(server.phone.actions(), ["home"]);
    let named = json!({ "steps": [act("home")], "name": "morning" });
    assert_eq!(send(&other.access, named).await["outcome"], "sent");

    for (key, value) in [
        ("name", Value::Null),
        ("once_per", json!("31d")),
        ("once_per", json!("x")),
    ] {
        let mut wrong = daily("evening");
        wrong[key] = value;
        let report = send(&other.access, wrong).await;
        assert_eq!(report["outcome"], "not_sent", "{report}");
        assert!(why(&report).contains("once_per"), "{report}");
    }
    assert_eq!(server.phone.actions(), ["home", "home"]);
}

/// Another process can hold the list for seconds, for example a suspended one.
#[tokio::test]
async fn the_list_of_runs_never_holds_up_the_iphone() {
    let server = start(Fake::with(Trouble::Slow)).await;
    let folder = server.store.dir().to_owned();
    let named = json!({ "steps": [act("home")], "name": "morning" });
    let other = async {
        in_use(&server.phone).await;
        let held = crate::cli::saved::lock(&folder, "runs.json").unwrap();
        // Has its turn after the batch, which has ended for the iPhone by then.
        result(server.call("iphone_status", json!({}))).await;
        // If the iPhone had waited for the list, that would have been given up by now, and
        // the end of the batch would not be in it.
        drop(held);
    };
    let (first, ()) = tokio::join!(result(server.call("iphone_batch", named)), other);
    assert_eq!(first["structuredContent"]["outcome"], "sent", "{first}");
    assert_eq!(runs::list(&folder).unwrap()[0].state, runs::State::Sent);
}

#[tokio::test]
async fn an_input_does_not_begin_once_the_owner_took_control() {
    for gives in [false, true] {
        for is_batch in [false, true] {
            let server = start(Fake::default()).await;
            let capture = server.look().await;
            if gives {
                server.phone.before_input(take_and_give(&server.store));
            } else {
                let store = server.store.clone();
                server.phone.before_input(move || {
                    store.update(|s| s.take()).unwrap();
                });
            }
            let answer = if is_batch {
                let steps = json!([tap(0.1), tap(0.2)]);
                let batch = json!({ "steps": steps, "capture": capture });
                result(server.call("iphone_batch", batch)).await
            } else {
                let tap = json!({ "x": 0.1, "y": 0.5, "capture": capture });
                result(server.call("iphone_tap", tap)).await
            };
            assert_eq!(server.phone.actions(), [""; 0], "{answer}");
            let report = &answer["structuredContent"];
            assert_eq!(report["outcome"], "not_sent", "{answer}");
            assert!(answer.to_string().contains("took control"), "{answer}");
        }
    }
}

#[tokio::test]
async fn all_rules_are_asked_again_right_before_an_input() {
    let changes: [fn(&mut state::State); 3] = [
        |s| {
            s.take();
        },
        |s| s.connections.clear(),
        |s| {
            s.protected.insert(APP.into());
        },
    ];
    for change in changes {
        for (tool, arguments) in [
            ("iphone_tap", json!({ "x": 0.1, "y": 0.5 })),
            ("iphone_scroll", json!({ "direction": "down" })),
            (
                "iphone_enter_text",
                json!({ "text": "hi", "keyboard": "english" }),
            ),
            ("iphone_batch", json!({ "steps": [tap(0.1), tap(0.2)] })),
        ] {
            let server = start(Fake::default()).await;
            let mut arguments = arguments;
            arguments["capture"] = server.look().await.into();
            let store = server.store.clone();
            let change = move || store.update(change).unwrap();
            server.phone.before_input(change);
            let answer = result(server.call(tool, arguments)).await;
            assert_eq!(server.phone.actions(), [""; 0], "{tool} {answer}");
            let report = &answer["structuredContent"];
            assert_eq!(report["outcome"], "not_sent", "{tool} {answer}");
        }
    }
}

#[tokio::test]
async fn an_input_does_not_begin_when_nobody_can_tell_who_has_control() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    let file = server.store.dir().join("state.json");
    let rules = std::fs::read(&file).unwrap();
    let damaged = file.clone();
    (server.phone).before_input(move || std::fs::write(damaged, b"{").unwrap());
    let tap = json!({ "x": 0.1, "y": 0.5, "capture": capture });
    let tap = server.call("iphone_tap", tap);
    let answer = result(tap).await;
    std::fs::write(&file, rules).unwrap();
    assert_eq!(server.phone.actions(), [""; 0], "{answer}");
    assert_eq!(answer["structuredContent"]["outcome"], "not_sent");
}

/// A text field that has the cursor, below the point 0.1 0.5, and the English keyboard.
pub(super) fn message_field(text: &str) -> RawTree {
    let element = |name: &str, value: &str, traits| RawElement {
        name: Some(name.into()),
        value: Some(value.into()),
        frame: Some([20.0, 400.0, 350.0, 40.0]),
        traits: Some(traits),
        ..RawElement::default()
    };
    let mut elements = vec![element("Message", text, 1 << 18 | 1 << 21)];
    elements.extend(["a", "s", "d"].map(|key| element(key, "", 1 << 5)));
    RawTree {
        size: Some((390.0, 844.0)),
        orientation: Some(Orientation::Portrait),
        app_name: Some("Orchard".into()),
        elements,
        has_ids: true,
        has_ended: true,
        ..RawTree::default()
    }
}

pub(super) fn type_step(text: &str) -> Value {
    json!({ "action": "type", "text": text })
}

#[tokio::test]
async fn a_batch_taps_a_field_and_types_into_it_and_keeps_no_text() {
    const TEXT: &str = "zebraquagga";
    let server = start(Fake::default()).await;
    server.phone.shows(message_field(""));
    let steps = json!([tap(0.1), type_step(TEXT), { "action": "pause", "seconds": 0 }]);
    let batch = server.batch(steps);
    // The field shows the text once all of its keys have arrived.
    let writes = async {
        while server.phone.actions().len() < 2 + TEXT.len() {
            sleep(Duration::from_millis(5)).await;
        }
        server.phone.shows(message_field(TEXT));
    };
    let (answer, ()) = tokio::join!(batch, writes);
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "sent", "{answer}");
    assert_eq!(report["done"], 3);
    assert!(!answer.to_string().contains(TEXT));

    // Here the field never shows it.
    server.phone.shows(message_field(""));
    let steps = json!([tap(0.1), type_step(TEXT), act("home")]);
    let answer = server.batch(steps).await;
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "partly_sent", "{answer}");
    assert_eq!(
        (&report["done"], &report["stopped"]["outcome"]),
        (&1.into(), &"sent".into())
    );
    let why = report["stopped"]["reason"].as_str().unwrap();
    assert!(
        why.ends_with("Do not type it again before you have looked at the screen"),
        "{why}"
    );
    assert!(!server.phone.actions().contains(&"home".into()));
    assert!(!answer.to_string().contains(TEXT));

    let mut folders = vec![server.store.dir().to_owned()];
    while let Some(folder) = folders.pop() {
        for file in std::fs::read_dir(folder).unwrap() {
            let path = file.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            // A socket cannot be read.
            if !path.is_file() {
                continue;
            }
            let data = std::fs::read(&path).unwrap();
            let is_in = String::from_utf8_lossy(&data).contains(TEXT);
            assert!(!is_in, "{}", path.display());
        }
    }
    let step = crate::serve::desk::Move::Type {
        text: TEXT.into(),
        into: None,
    };
    assert!(!format!("{step:?}").contains(TEXT));
}

#[tokio::test]
async fn taking_control_between_a_tap_and_a_text_leaves_the_text_out() {
    let server = start(Fake::default()).await;
    server.phone.shows(message_field(""));
    server.phone.during_input(take_and_give(&server.store));
    let answer = server.batch(json!([tap(0.1), type_step("hello")])).await;
    assert_eq!(answer["structuredContent"]["reason"], "taken_over");
    let keys = |action: &String| action.starts_with("key");
    assert!(!server.phone.actions().iter().any(keys), "{answer}");
}

#[tokio::test]
async fn a_text_that_no_key_can_make_is_named_by_its_step_and_not_repeated() {
    let server = start(Fake::default()).await;
    server.phone.shows(message_field(""));
    let answer = server.batch(json!([tap(0.1), type_step("ok 🙂")])).await;
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "not_sent", "{answer}");
    assert_eq!(
        (&report["done"], &report["stopped"]["step"]),
        (&0.into(), &2.into())
    );
    let why = report["stopped"]["reason"].as_str().unwrap();
    assert!(
        why.contains("character 4") && !answer.to_string().contains('🙂'),
        "{why}"
    );
    assert_eq!(server.phone.actions(), [""; 0]);
}

pub(super) fn name_step(name: &str) -> Value {
    json!({ "action": "tap", "name": name })
}

/// What a real iPhone gives there has only a space as the name of the app.
fn on_home() -> RawTree {
    RawTree {
        app_name: Some(" ".into()),
        ..keypad_tree()
    }
}

fn wait_step(name: &str, seconds: f64) -> Value {
    json!({ "action": "wait_for_name", "name": name, "seconds": seconds })
}

#[tokio::test]
async fn a_wait_without_a_capture_pins_the_direction_for_the_next_named_tap() {
    let server = start(Fake::default()).await;
    let mut tree = keypad_tree();
    tree.size = Some((800.0, 390.0));
    tree.orientation = Some(Orientation::LandscapeLeft);
    tree.elements.truncate(1);
    tree.elements[0].name = Some("Next".into());
    server.phone.shows(tree.clone());
    let phone = server.phone.clone();
    server.phone.after_reading(move || {
        tree.orientation = Some(Orientation::LandscapeRight);
        phone.shows(tree);
    });
    let order = json!({ "steps": [wait_step("Next", 0.0), name_step("Next")], "show": false });
    let answer = result(server.call("iphone_batch", order)).await;
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "not_sent", "{answer}");
    assert_eq!(report["stopped"]["step"], 2, "{answer}");
    assert_eq!(
        report["stopped"]["reason"],
        crate::control::Reason::Landscape.to_string(),
        "{answer}"
    );
    server.assert_untouched();
}

fn if_step(name: &str, then: Value, other: Value) -> Value {
    json!({ "action": "if_name", "name": name, "then": then, "else": other })
}

#[tokio::test]
async fn a_batch_does_only_the_steps_that_fit_the_screen() {
    let row = |name| {
        json!([
            name_step("Secret plan"),
            if_step(
                name,
                json!([name_step("Secret plan"), tap(0.1), tap(0.2)]),
                json!([tap(0.8), tap(0.9)])
            ),
            tap(0.5),
        ])
    };
    for (name, left_out, done, points) in [
        ("Secret plan", json!([6, 7]), 6, vec!["0.1", "0.2", "0.5"]),
        ("Not now", json!([3, 4, 5]), 5, vec!["0.8", "0.9", "0.5"]),
    ] {
        let server = start(keypad()).await;
        let answer = server.batch(row(name)).await;
        let report = &answer["structuredContent"];
        assert_eq!(report["outcome"], "sent", "{answer}");
        assert_eq!(
            (&report["left_out"], &report["done"]),
            (&left_out, &done.into())
        );
        let times = report["step_ms"].as_array().unwrap();
        for (i, time) in times.iter().enumerate() {
            let is_left_out = left_out.as_array().unwrap().contains(&json!(i + 1));
            assert_eq!(time.is_null(), is_left_out, "{times:?}");
        }
        assert_eq!(times.len(), 8);
        let downs: Vec<_> = server.phone.actions();
        let downs = downs.iter().filter_map(|a| a.strip_prefix("down "));
        let at: Vec<_> = downs.filter_map(|at| at.strip_suffix(" 0.5")).collect();
        assert!(at.ends_with(&points), "{at:?}");
        assert_eq!(server.phone.actions().len(), 2 * (done as usize - 1));
    }
}

#[tokio::test]
async fn a_batch_that_had_nothing_to_do_says_so_and_shows_the_screen() {
    let server = start(keypad()).await;
    let steps = json!([if_step("Not now", json!([name_step("Not now")]), json!([]))]);
    let answer = server.batch(steps).await;
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "not_sent", "{answer}");
    assert_eq!(
        (&report["left_out"], &report["done"]),
        (&json!([2]), &1.into())
    );
    assert_eq!((&report["stopped"], images(&answer)), (&Value::Null, 1));
    assert_ne!(answer["isError"], true);
    assert_eq!(server.phone.actions(), [""; 0]);
    let next = json!({ "x": 0.5, "y": 0.5, "capture": report["capture"] });
    assert_eq!(server.outcome("iphone_tap", next).await.0, "sent");
}

#[tokio::test]
async fn a_condition_changes_no_rule_for_its_steps() {
    let phone = Fake::default();
    let mut tree = keypad_tree();
    tree.elements[2].name = Some("Delete".into());
    phone.shows(tree);
    let server = start(phone).await;
    let home = || json!([act("home")]);
    let types = json!([type_step("a")]);
    for (steps, step, why) in [
        // A name that may not be undone.
        (
            json!([if_step("Delete", json!([name_step("Delete")]), json!([]))]),
            2,
            "may not be undone",
        ),
        // Its tap may be left out, or the text.
        (
            json!([
                name_step("Delete"),
                if_step("Delete", types.clone(), json!([]))
            ]),
            3,
            "right before a text",
        ),
        (
            json!([
                if_step("Delete", json!([name_step("7")]), json!([])),
                type_step("a")
            ]),
            3,
            "right before a text",
        ),
        (
            json!([act("home"), if_step("Delete", json!([]), json!([]))]),
            2,
            "give steps",
        ),
        (
            json!([
                act("home"),
                if_step("Delete", home(), json!([act("home"), { "action": "tap" }]))
            ]),
            5,
            "a tap needs",
        ),
        // Nobody can tell on the Home Screen.
        (
            json!([act("home"), if_step("Delete", home(), home())]),
            2,
            "Home Screen",
        ),
    ] {
        if why == "Home Screen" {
            server.phone.shows(on_home());
        }
        let answer = server.batch(steps).await;
        let stopped = &answer["structuredContent"]["stopped"];
        assert_eq!(stopped["step"], step, "{answer}");
        let reason = stopped["reason"].as_str().unwrap();
        assert!(reason.contains(why), "{reason}");
    }
    assert_eq!(server.phone.actions(), ["home"]);
    let inner = if_step("Delete", home(), json!([]));
    let nested = json!([if_step("Delete", json!([inner]), json!([]))]);
    let batch = json!({ "steps": nested });
    let answer = result(server.call("iphone_batch", batch)).await;
    assert!(answer.to_string().contains("unknown variant"), "{answer}");
}

#[tokio::test]
async fn a_batch_repeats_steps_until_a_name_comes_up() {
    let scroll = json!({ "action": "scroll", "direction": "down" });
    let until = |name: &str, times: u32| json!({ "action": "repeat_until_name", "name": name, "steps": [scroll], "times": times });
    let scrolls = |server: &Server| {
        let actions = server.phone.actions();
        actions.iter().filter(|a| a.starts_with("down")).count()
    };
    let server = start(keypad()).await;
    let answer = server
        .batch(json!([until("Secret plan", 5), act("home")]))
        .await;
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "sent", "{answer}");
    assert_eq!(
        (&report["left_out"], &report["repeated"], &report["done"]),
        (&json!([2]), &Value::Null, &2.into())
    );
    assert_eq!(scrolls(&server), 0);
    server.phone.show(app_in_front(APP));

    // It comes with the third scroll.
    let comes = async {
        while scrolls(&server) < 3 {
            sleep(Duration::from_millis(1)).await;
        }
        let mut next = keypad_tree();
        next.elements[2].name = Some("Next page".into());
        server.phone.shows(next);
        std::future::pending::<()>().await;
    };
    let steps = json!([until("Next page", 10), name_step("Next page")]);
    let answer = tokio::select! {
        answer = server.batch(steps) => answer,
        () = comes => unreachable!(),
    };
    let report = &answer["structuredContent"];
    assert_eq!(
        (&report["outcome"], &report["done"]),
        (&"sent".into(), &3.into())
    );
    let times = scrolls(&server) - 1;
    assert!((3..=4).contains(&times), "{times}");
    assert_eq!(report["repeated"], json!([{ "step": 1, "times": times }]));

    let before = scrolls(&server);
    let answer = server
        .batch(json!([until("Nowhere", 2), act("home")]))
        .await;
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "partly_sent", "{answer}");
    assert_eq!(
        (&report["stopped"]["step"], &report["done"]),
        (&1.into(), &0.into())
    );
    assert_eq!(report["repeated"], json!([{ "step": 1, "times": 2 }]));
    assert_eq!(scrolls(&server) - before, 2);
}

#[tokio::test]
async fn repeating_ends_with_control_and_at_a_protected_app() {
    async fn repeats(change: impl FnOnce(&Server)) -> (Server, Value) {
        let server = start(keypad()).await;
        let scroll = json!({ "action": "scroll", "direction": "down" });
        let until = json!({
            "action": "repeat_until_name", "name": "Nowhere", "steps": [scroll], "times": 10
        });
        let scrolls = |server: &Server| {
            let actions = server.phone.actions();
            actions.iter().filter(|a| a.starts_with("up")).count()
        };
        let (answer, ()) = tokio::join!(server.batch(json!([until])), async {
            wait_while!(scrolls(&server) < 2);
            change(&server);
        });
        let before = scrolls(&server);
        assert!(before < 10, "{answer}");
        sleep(2 * SLOW).await;
        assert_eq!(scrolls(&server), before, "nothing comes later");
        (server, answer)
    }
    let take = repeats(|server| {
        server.store.update(|s| s.take()).unwrap();
    });
    let protect = repeats(|server| {
        let protect = |s: &mut state::State| s.protected.insert("com.example.new".into());
        server.store.update(protect).unwrap();
    });
    let vault = repeats(|server| server.phone.show(app_in_front(VAULT)));
    let (take, protect, vault) = tokio::join!(take, protect, vault);
    for ((_, answer), taken) in [(take, true), (protect, false), (vault, false)] {
        let report = &answer["structuredContent"];
        assert_eq!(report["reason"] == "taken_over", taken, "{answer}");
        // What earlier rounds did still counts.
        let outcome = report["outcome"].as_str().unwrap();
        assert!(["partly_sent", "unknown"].contains(&outcome), "{answer}");
        assert!(!answer.to_string().contains(VAULT), "{answer}");
    }
}

#[tokio::test]
async fn repeating_has_limits_and_the_same_rules() {
    let phone = Fake::default();
    let mut tree = keypad_tree();
    tree.elements[2].name = Some("Delete".into());
    phone.shows(tree);
    let server = start(phone).await;
    let until = |steps: Value, more: Value| {
        let mut step = json!({ "action": "repeat_until_name", "name": "Nowhere", "steps": steps });
        let more = more.as_object().unwrap().clone();
        step.as_object_mut().unwrap().extend(more);
        json!([step])
    };
    for (steps, step, why) in [
        (
            until(json!([name_step("Delete")]), json!({})),
            2,
            "may not be undone",
        ),
        (until(json!([tap(0.5)]), json!({})), 2, "tap by name"),
        (until(json!([act("picture")]), json!({})), 2, "no picture"),
        (until(json!([]), json!({})), 1, "give the steps"),
        (
            until(json!([act("home")]), json!({ "times": 11 })),
            1,
            "times",
        ),
        (
            until(json!([act("home")]), json!({ "times": 0 })),
            1,
            "times",
        ),
        (
            until(json!([act("home")]), json!({ "seconds": 41 })),
            1,
            "seconds",
        ),
        (
            until(json!([act("home")]), json!({ "seconds": 0 })),
            1,
            "did not come up",
        ),
        (
            until(json!([type_step("a")]), json!({})),
            2,
            "right before a text",
        ),
    ] {
        let answer = server.batch(steps).await;
        let stopped = &answer["structuredContent"]["stopped"];
        assert_eq!(stopped["step"], step, "{answer}");
        let reason = stopped["reason"].as_str().unwrap();
        assert!(reason.contains(why), "{reason}");
        assert_eq!(answer["structuredContent"]["outcome"], "not_sent");
    }
    assert_eq!(server.phone.actions(), [""; 0]);
}

/// Does this a moment after the first input.
async fn after_an_input(server: &Server, then: impl FnOnce(&Fake)) {
    while server.phone.actions().is_empty() {
        sleep(Duration::from_millis(5)).await;
    }
    sleep(Duration::from_millis(300)).await;
    then(&server.phone);
    std::future::pending::<()>().await;
}

#[tokio::test]
async fn a_batch_waits_for_a_name_and_ends_with_the_text_of_the_screen() {
    let server = start(keypad()).await;
    let mut next = keypad_tree();
    next.elements[2].name = Some("Next page".into());
    let steps = json!([
        name_step("Secret plan"),
        wait_step("Next page", 5.0),
        name_step("Next page"),
    ]);
    let capture = server.look().await;
    let batch = json!({ "steps": steps, "capture": capture, "answer": "text" });
    let answer = tokio::select! {
        answer = result(server.call("iphone_batch", batch)) => answer,
        () = after_an_input(&server, |phone| phone.shows(next)) => unreachable!(),
    };
    let report = &answer["structuredContent"];
    assert_eq!(
        (&report["outcome"], &report["done"]),
        (&"sent".into(), &3.into()),
        "{answer}"
    );
    assert_eq!((images(&answer), &report["capture"]), (0, &Value::Null));
    let said = answer["content"].as_array().unwrap().last().unwrap()["text"]
        .as_str()
        .unwrap();
    assert!(said.contains("Next page"), "{said}");
    // The text has the number of its screen, for a tap by name.
    let screen = said.split("screen ").nth(1).unwrap();
    let screen = screen.split(' ').next().unwrap();
    let tap = json!({ "name": "Next page", "screen": screen, "answer": "nothing" });
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "sent");
    assert_eq!(server.phone.actions().len(), 6);
}

#[tokio::test]
async fn a_name_that_does_not_come_ends_a_batch() {
    let server = start(keypad()).await;
    let steps = json!([
        name_step("Secret plan"),
        wait_step("Next page", 0.3),
        act("home"),
    ]);
    let answer = server.batch(steps).await;
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "partly_sent", "{answer}");
    let stopped = &report["stopped"];
    assert_eq!(
        (&stopped["step"], &stopped["outcome"]),
        (&2.into(), &"not_sent".into())
    );
    let why = stopped["reason"].as_str().unwrap();
    assert!(
        why.starts_with("it did not come up: nothing on the screen"),
        "{why}"
    );
    assert_eq!(server.phone.actions().len(), 2);

    // On the Home Screen nothing has a name, so nobody waits there.
    server.phone.shows(on_home());
    let answer = server
        .batch(json!([act("home"), wait_step("Next page", 10.0)]))
        .await;
    let why = &answer["structuredContent"]["stopped"]["reason"];
    assert!(why.to_string().contains("Home Screen"), "{answer}");
    server.phone.show(app_in_front(APP));
    server.phone.shows(keypad_tree());
    assert_eq!(server.phone.actions().len(), 3);

    for bad in [
        json!({ "action": "wait_for_name" }),
        json!({ "action": "wait_for_name", "type": "button" }),
        wait_step("Next page", 11.0),
    ] {
        let answer = server.batch(json!([act("home"), bad])).await;
        let step = &answer["structuredContent"]["stopped"]["step"];
        assert_eq!(step, 2, "{answer}");
    }
    assert_eq!(server.phone.actions().len(), 3);
}

#[tokio::test]
async fn waiting_for_a_name_ends_at_a_protected_app() {
    let server = start(keypad()).await;
    let protect = |s: &mut state::State| s.protected.insert(OTHER.into());
    server.store.update(protect).unwrap();
    let mut other = keypad_tree();
    other.elements[2].name = Some("Next page".into());
    let capture = server.look().await;
    let steps = json!([
        name_step("Secret plan"),
        wait_step("Next page", 5.0),
        act("home")
    ]);
    let batch = json!({ "steps": steps, "capture": capture, "answer": "text" });
    let comes = |phone: &Fake| {
        phone.show(app_in_front(OTHER));
        phone.shows(other);
    };
    let answer = tokio::select! {
        answer = result(server.call("iphone_batch", batch)) => answer,
        () = after_an_input(&server, comes) => unreachable!(),
    };
    let stopped = &answer["structuredContent"]["stopped"];
    assert_eq!(stopped["step"], 2, "{answer}");
    assert_eq!(server.phone.actions().len(), 2);
    let said = answer.to_string();
    assert!(
        !said.contains("Next page") && !said.contains(OTHER),
        "{said}"
    );
}

#[tokio::test]
async fn an_agent_chooses_a_field_without_a_name_by_its_type() {
    let phone = Fake::default();
    let mut tree = keypad_tree();
    tree.elements[2].name = Some(String::new());
    tree.elements[2].value = Some("Search".into());
    tree.elements[2].traits = Some(1 << 10);
    phone.shows(tree);
    let server = start(phone).await;
    let screen = &read_now(&server).await;
    let tap = |kind: &str| json!({ "type": kind, "screen": screen, "show": false });
    let tapped = server.outcome("iphone_tap", tap("search_field")).await;
    assert_eq!(tapped.0, "sent");
    let step = |kind: &str| json!([{ "action": "tap", "type": kind }]);
    let answer = server.batch(step("search_field")).await;
    assert_eq!(answer["structuredContent"]["outcome"], "sent", "{answer}");
    let before = server.phone.actions().len();
    // A button could do anything.
    let refused = result(server.call("iphone_tap", tap("button"))).await;
    assert!(
        refused.to_string().contains("by its type alone"),
        "{refused}"
    );
    let refused = server.batch(step("button")).await;
    assert!(
        refused.to_string().contains("by its type alone"),
        "{refused}"
    );
    let without = json!({ "type": "search_field" });
    let refused = result(server.call("iphone_tap", without)).await;
    assert!(
        refused.to_string().contains("iphone_read_screen"),
        "{refused}"
    );
    assert_eq!(server.phone.actions().len(), before);
}

/// The schema leaves out that these can be null, to be shorter. Some agents send that for
/// everything they do not use.
#[tokio::test]
async fn null_is_the_same_as_leaving_something_out() {
    let server = start(keypad()).await;
    let tap = json!({
        "x": null, "y": null, "capture": null, "name": "Secret plan", "type": null,
        "number": null, "pick": null, "screen": read_now(&server).await, "answer": null, "goal": null
    });
    let tapped = result(server.call("iphone_tap", tap)).await;
    assert_eq!(tapped["structuredContent"]["outcome"], "sent", "{tapped}");
    let tap = json!({ "action": "tap", "name": "Secret plan", "type": null, "x": null, "y": null });
    let steps = json!([
        tap,
        { "action": "wait_for_name", "name": "Secret plan", "type": null, "seconds": 0 },
        { "action": "if_name", "name": "Secret plan", "type": null, "then": [tap] },
        { "action": "repeat_until_name", "name": "Secret plan", "type": null, "steps": [tap] },
    ]);
    let batch = json!({
        "steps": steps, "capture": null, "name": null, "once_per": null, "answer": null,
        "goal": null
    });
    let before = server.phone.actions().len();
    let answer = result(server.call("iphone_batch", batch)).await;
    assert_eq!(answer["structuredContent"]["outcome"], "sent", "{answer}");
    // Two taps. The name is there already, so nothing is repeated.
    assert_eq!(server.phone.actions().len(), before + 4);

    // This is no field for a text, which is a problem with and without null.
    let problems = async |text: Value| {
        let field = json!({ "action": "tap", "name": "Secret plan" });
        let check = json!({ "steps": [field, text], "check": true });
        let answer = result(server.call("iphone_batch", check)).await;
        let problems = answer["structuredContent"]["problems"].clone();
        assert!(problems.is_array(), "{answer}");
        problems
    };
    let without = problems(json!({ "action": "type", "text": "a" })).await;
    let with = json!({ "action": "type", "text": "a", "name": null, "type": null });
    assert_eq!(problems(with).await, without);
    let text = json!({
        "text": "", "screen": null, "capture": null, "keyboard": null, "answer": null, "goal": null
    });
    let without = result(server.call("iphone_enter_text", json!({ "text": "" }))).await;
    let with = result(server.call("iphone_enter_text", text)).await;
    let report = &with["structuredContent"];
    assert_eq!(report["outcome"], "not_sent", "{with}");
    assert_eq!(report["detail"], without["structuredContent"]["detail"]);
    assert!(
        report["detail"]
            .as_str()
            .unwrap()
            .contains("this needs `screen`"),
        "{with}"
    );
}

#[tokio::test]
async fn a_batch_taps_by_name_and_says_only_what_fits() {
    let rows = || {
        let mut tree = keypad_tree();
        tree.elements[0].name = Some("12".into());
        tree.elements[1].name = Some("12".into());
        tree
    };
    let phone = Fake::default();
    phone.shows(rows());
    let server = start(phone).await;
    let button = json!({ "action": "tap", "name": "12", "type": "button" });
    let answer = server
        .batch(json!([button, name_step("Secret plan")]))
        .await;
    assert_eq!(answer["structuredContent"]["outcome"], "sent", "{answer}");
    let before = server.phone.actions().len();
    assert_eq!(before, 4);
    for (name, why) in [("12", "Give the type"), ("Nowhere", "exactly this name")] {
        let answer = server.batch(json!([name_step(name)])).await;
        let stopped = &answer["structuredContent"]["stopped"];
        assert_eq!(stopped["outcome"], "not_sent", "{answer}");
        assert!(
            stopped["reason"].as_str().unwrap().contains(why),
            "{answer}"
        );
        assert!(!answer.to_string().contains("Secret"));
    }
    for (name, said) in [("Delete", "may not be undone"), ("8", "Ask the person")] {
        let mut tree = rows();
        tree.elements[2].name = Some(name.into());
        server.phone.shows(tree);
        let answer = server.batch(json!([name_step(name)])).await;
        let why = answer["structuredContent"]["stopped"]["reason"]
            .as_str()
            .unwrap();
        assert!(why.contains(said), "{answer}");
    }
    assert_eq!(server.phone.actions().len(), before);

    let capture = server.look().await;
    for bad in [
        json!({ "action": "tap" }),
        json!({ "action": "tap", "x": 0.5, "y": 0.5, "name": "7" }),
        json!({ "action": "tap", "x": 0.5, "y": 0.5, "type": "button" }),
        json!({ "action": "type", "text": "a", "type": "text_field" }),
    ] {
        let batch = json!({ "steps": [act("home"), bad], "capture": capture });
        let answer = result(server.call("iphone_batch", batch)).await;
        assert_eq!(
            answer["structuredContent"]["stopped"]["step"], 2,
            "{answer}"
        );
    }
    assert_eq!(server.phone.actions().len(), before);
}

#[tokio::test]
async fn a_name_in_a_batch_needs_the_permission_to_look() {
    let server = start(keypad()).await;
    let control = Rights {
        read: false,
        control: true,
    };
    let (_, tokens) = connect(&server.store, control, &server.site.resource());
    let into = json!({ "action": "type", "text": "a", "name": "To" });
    for steps in [
        json!([name_step("Secret plan")]),
        json!([name_step("Nowhere")]),
        json!([into]),
        json!([act("home"), wait_step("Secret plan", 0.0)]),
        json!([if_step("Secret plan", json!([act("home")]), json!([]))]),
    ] {
        let batch = json!({ "steps": steps, "capture": 1 });
        let call = server.call_as(Some(&tokens.access), "iphone_batch", batch);
        let answer = result(call).await;
        let why = &answer["structuredContent"]["stopped"]["reason"];
        assert_eq!(why, access::NO_PERMISSION, "{answer}");
    }
    assert_eq!(server.phone.actions(), [""; 0]);
}

#[tokio::test]
async fn a_batch_says_how_long_each_step_took() {
    let server = start(keypad()).await;
    let steps = json!([
        name_step("Secret plan"),
        wait_step("Nowhere", 0.5),
        tap(0.5)
    ]);
    let answer = server.batch(steps).await;
    let report = &answer["structuredContent"];
    let times = &report["step_ms"];
    assert!(times[0].is_u64() && times[2].is_null(), "{answer}");
    let (waited, total) = (times[1].as_u64().unwrap(), &report["time"]["total"]);
    assert!(
        (500..=total.as_u64().unwrap()).contains(&waited),
        "{answer}"
    );
}

#[tokio::test]
async fn a_text_in_a_batch_can_name_its_field() {
    for (name, outcome) in [("Message", "sent"), ("Subject", "partly_sent")] {
        let server = start(Fake::default()).await;
        let text = json!({ "action": "type", "text": "a", "name": name });
        let mut tree = message_field("");
        tree.orientation = Some(Orientation::Portrait);
        tree.elements.push(RawElement {
            name: Some("New".into()),
            frame: Some([20.0, 100.0, 350.0, 40.0]),
            traits: Some(1),
            ..RawElement::default()
        });
        server.phone.shows(tree);
        let writes = async {
            let is_key = |action: &String| action.starts_with("key");
            while !server.phone.actions().iter().any(is_key) {
                sleep(Duration::from_millis(5)).await;
            }
            server.phone.shows(message_field("a"));
            std::future::pending::<()>().await;
        };
        let answer = tokio::select! {
            answer = server.batch(json!([name_step("New"), text])) => answer,
            () = writes => unreachable!(),
        };
        assert_eq!(answer["structuredContent"]["outcome"], outcome, "{answer}");
    }
}

#[tokio::test]
async fn an_agent_hears_when_the_screen_looks_the_same_after_a_batch() {
    const SAME: &str = "the same as when you last looked";
    let server = start(keypad()).await;
    let says_so = |answer: &Value| detail(answer).contains(SAME);
    let done = server.batch(json!([tap(0.1), tap(0.2)])).await;
    assert!(says_so(&done), "{done}");
    let done = server.batch(json!([open_step(OTHER), tap(0.2)])).await;
    assert!(says_so(&done), "{done}");

    // These may well change nothing.
    let done = server.batch(json!([act("home"), act("picture")])).await;
    assert!(!says_so(&done), "{done}");
    let left_out = json!({ "action": "if_name", "name": "Nowhere", "then": [tap(0.1)] });
    let done = server.batch(json!([left_out, act("home")])).await;
    assert_eq!(done["structuredContent"]["left_out"], json!([2]), "{done}");
    assert!(!says_so(&done), "{done}");

    // It is known already that this one did not do everything.
    let stopped = server.batch(json!([tap(0.1), name_step("Nowhere")])).await;
    let report = &stopped["structuredContent"];
    assert_eq!(report["outcome"], "partly_sent", "{stopped}");
    assert!(!stopped.to_string().contains(SAME), "{stopped}");

    // With the texts.
    let server = &server;
    let with_text = |steps: Value| async move {
        let capture = server.look().await;
        result(server.call("iphone_read_screen", json!({}))).await;
        let batch = json!({ "steps": steps, "capture": capture, "answer": "text" });
        result(server.call("iphone_batch", batch)).await
    };
    let done = with_text(json!([tap(0.1)])).await;
    assert!(says_so(&done), "{done}");
    // What was typed is withheld, so the texts would say the same every time.
    server.phone.shows(message_field("a"));
    let before = server.phone.actions().len();
    let writes = async {
        // The tap goes down and up, and then the key.
        while server.phone.actions().len() < before + 3 {
            sleep(Duration::from_millis(5)).await;
        }
        server.phone.shows(message_field("as"));
    };
    let (done, ()) = tokio::join!(with_text(json!([tap(0.1), type_step("s")])), writes);
    assert!(done.to_string().contains("withheld"), "{done}");
    assert!(!says_so(&done), "{done}");

    // Something else is there now.
    let capture = server.look().await;
    result(server.call("iphone_read_screen", json!({}))).await;
    server.phone.shows(RawTree {
        orientation: Some(Orientation::Portrait),
        app_name: Some("Orchard".into()),
        elements: vec![RawElement {
            name: Some("Other".into()),
            ..RawElement::default()
        }],
        has_ended: true,
        ..RawTree::default()
    });
    let batch = json!({ "steps": [tap(0.1)], "capture": capture, "answer": "text" });
    let done = result(server.call("iphone_batch", batch)).await;
    assert!(done.to_string().contains("Other"), "{done}");
    assert_eq!(detail(&done), "", "{done}");
}

impl Server {
    /// What a check says about these steps.
    async fn check(&self, steps: Value, capture: Option<u64>) -> Value {
        let batch = json!({ "steps": steps, "capture": capture, "check": true });
        result(self.call("iphone_batch", batch)).await["structuredContent"].take()
    }
}

fn numbers(problems: &Value) -> Vec<u64> {
    let problems = problems.as_array().unwrap().iter();
    problems.map(|p| p["step"].as_u64().unwrap()).collect()
}

#[tokio::test]
async fn a_check_names_every_problem_and_sends_nothing() {
    let server = start(keypad()).await;
    let capture = server.look().await;
    let (looks, armed) = (server.phone.looks(), server.phone.preparations());
    let bad = json!({ "action": "tap" });
    let steps = json!([
        name_step("Secret plan"),
        open_step(VAULT),
        bad,
        if_step("7", json!([bad]), json!([act("home")])),
        open_step("No such app"),
        { "action": "pause", "seconds": 11 },
    ]);
    let batch = json!({ "steps": steps, "capture": capture, "check": true });
    let answer = result(server.call("iphone_batch", batch)).await;
    let report = &answer["structuredContent"];
    assert_eq!(answer["isError"], true);
    assert_eq!(report["outcome"], "not_sent", "{answer}");
    assert_eq!(numbers(&report["problems"]), [2, 3, 5, 7, 8], "{answer}");
    let rest: Vec<_> = report["not_checked"].as_array().unwrap().iter().collect();
    assert_eq!(rest.len(), 1, "{answer}");
    assert_eq!(rest[0]["steps"], json!([1, 4, 6]));
    // A run says the first one that it can tell in the same words.
    let alone = server.batch(json!([open_step(VAULT)])).await;
    assert_eq!(
        alone["structuredContent"]["stopped"]["reason"],
        report["problems"][0]["reason"]
    );
    server.assert_untouched();
    assert_eq!((server.phone.looks(), images(&answer)), (looks + 1, 0));
    assert_eq!(server.phone.preparations(), armed);
}

#[tokio::test]
async fn a_good_check_uses_up_nothing_and_is_no_permission() {
    let server = start(keypad()).await;
    let capture = server.look().await;
    let armed = server.phone.preparations();
    let steps = || json!([tap(0.1), tap(0.2), act("home")]);
    let good = server.check(steps(), Some(capture)).await;
    assert_eq!(good["problems"], json!([]), "{good}");
    assert_eq!(good["not_checked"][0]["steps"], json!([2, 3]), "{good}");
    assert!(good["detail"].as_str().unwrap().contains("no promise"));
    server.assert_untouched();
    assert_eq!(server.phone.preparations(), armed);
    // The log has it, and no word of the steps.
    log_ends_with(&server.store, "iphone_batch", "checked").await;

    // Another app comes to the front, and the good check does not help.
    server.phone.show(app_in_front(OTHER));
    let batch = json!({ "steps": steps(), "capture": capture });
    let refused = result(server.call("iphone_batch", batch.clone())).await;
    assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
    server.assert_untouched();
    let capture = server.look().await;
    server.check(steps(), Some(capture)).await;
    let batch = json!({ "steps": steps(), "capture": capture });
    let done = result(server.call("iphone_batch", batch)).await;
    assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
}

#[tokio::test]
async fn a_check_leaves_the_picture_of_another_agent_alone() {
    let server = start(keypad()).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    let theirs = |tool, order| result(server.call_as(Some(&other.access), tool, order));
    let old = server.look().await;
    let look = theirs("iphone_screenshot", json!({})).await;
    let about = look["content"][1]["text"].as_str().unwrap();
    let number = about.strip_prefix("Capture ").unwrap().split('.').next();
    let number: u64 = number.unwrap().parse().unwrap();
    let looks = server.phone.looks();
    // Its own picture is no longer the newest one. A run would take another.
    let check = server.check(json!([tap(0.1)]), Some(old)).await;
    assert_eq!(check["problems"], json!([]), "{check}");
    assert_eq!(check["not_checked"][0]["steps"], json!([1]), "{check}");
    assert_eq!(server.phone.looks(), looks);
    let order = json!({ "steps": [tap(0.1)], "capture": number });
    let done = theirs("iphone_batch", order).await;
    assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
}

#[tokio::test]
async fn a_check_says_no_more_than_the_batch_would() {
    let server = start(keypad()).await;
    server.look().await;
    let steps = || json!([name_step("Secret plan")]);
    let run = || json!({ "steps": steps() });
    // A protected app is in front.
    server
        .store
        .update(|s| {
            s.protected.insert(APP.into());
        })
        .unwrap();
    for steps in [steps(), json!([name_step("Nowhere")])] {
        let check = server.check(steps, None).await;
        let real = result(server.call("iphone_batch", run())).await;
        let why = &real["structuredContent"]["stopped"]["reason"];
        assert_eq!(&check["problems"][0]["reason"], why, "{check}");
        assert!(!check.to_string().contains(APP), "{check}");
    }
    server.store.update(|s| s.protected.clear()).unwrap();
    // No permission to look, so nobody says whether the name is there.
    let control = Rights {
        read: false,
        control: true,
    };
    let (_, blind) = connect(&server.store, control, &server.site.resource());
    for name in ["Secret plan", "Nowhere"] {
        let order = json!({ "steps": [name_step(name)], "check": true });
        let call = server.call_as(Some(&blind.access), "iphone_batch", order);
        let answer = result(call).await;
        let why = &answer["structuredContent"]["problems"][0]["reason"];
        assert_eq!(why, access::NO_PERMISSION, "{answer}");
    }
    // Only looking is not enough either.
    let look = Rights {
        read: true,
        control: false,
    };
    let (_, reader) = connect(&server.store, look, &server.site.resource());
    let order = json!({ "steps": steps(), "check": true });
    let refused = server.call_as(Some(&reader.access), "iphone_batch", order);
    assert_eq!(refused.send().await.unwrap().status(), 403);
    server.store.update(|s| s.take()).unwrap();
    let taken = server.check(steps(), None).await;
    assert_eq!(taken["reason"], "taken_over", "{taken}");
    server.assert_untouched();
}

/// Whether the name is there makes no difference then, for a check and for a run.
#[tokio::test]
async fn a_check_says_that_the_user_took_control_meanwhile() {
    let mut heard = Vec::new();
    for (name, check) in [
        ("Secret plan", true),
        ("Nowhere", true),
        ("Secret plan", false),
        ("Nowhere", false),
    ] {
        let server = start(keypad()).await;
        // It is the last thing that a check does when the name is there.
        let store = server.store.clone();
        server.phone.after_reading(move || {
            store.update(|s| s.take()).unwrap();
        });
        let order = json!({ "steps": [name_step(name)], "check": check });
        let answer = result(server.call("iphone_batch", order)).await;
        assert_eq!(answer["isError"], true, "{answer}");
        let mut said = answer["structuredContent"].clone();
        assert_eq!(said["reason"], "taken_over", "{name}: {said}");
        said.as_object_mut().unwrap().remove("time");
        let why = match check {
            true => said["problems"][0]["reason"].clone(),
            false => said["stopped"]["reason"].clone(),
        };
        heard.push((why, said));
        server.assert_untouched();
    }
    let whys: Vec<_> = heard.iter().map(|(why, _)| why).collect();
    assert!(whys.iter().all(|why| **why == access::TAKEN), "{whys:?}");
    assert_eq!(heard[0], heard[1]);
}

#[tokio::test]
async fn agents_can_only_check_so_often() {
    let server = start(keypad()).await;
    let connect = || connect(&server.store, Rights::ALL, &server.site.resource()).1;
    let agents = [connect(), connect(), connect(), connect()];
    let check = async |tokens: &Tokens| {
        let order = json!({ "steps": [open_step(VAULT)], "check": true });
        let call = server.call_as(Some(&tokens.access), "iphone_batch", order);
        let answer = result(call).await;
        let why = answer["structuredContent"]["problems"][0]["reason"].clone();
        why.as_str().unwrap_or_default().to_owned()
    };
    for agent in &agents[..3] {
        for _ in 0..20 {
            let why = check(agent).await;
            assert!(why.contains("the user protects this app"), "{why}");
        }
        assert!(check(agent).await.contains("too often"));
    }
    // All together have a limit too, so a new connection does not help.
    assert!(check(&agents[3]).await.contains("too often"));
    let open = json!({ "app": "settings", "check": true });
    let refused = result(server.call("iphone_open_app", open)).await;
    assert_eq!(
        refused["structuredContent"]["problems"][0]["reason"],
        desk::TOO_MANY_CHECKS
    );
    server.assert_untouched();
    // A batch needs no check.
    let order = json!({ "steps": [name_step("Secret plan")] });
    let call = server.call_as(Some(&agents[0].access), "iphone_batch", order);
    let done = result(call).await;
    assert_ne!(
        done["structuredContent"]["stopped"]["reason"],
        desk::TOO_MANY_CHECKS
    );
}

#[tokio::test]
async fn a_check_has_no_name_and_leaves_no_run() {
    let server = start(keypad()).await;
    for named in [
        json!({ "name": "morning" }),
        json!({ "name": "morning", "once_per": "12h" }),
    ] {
        let mut order = json!({ "steps": [act("home")], "check": true });
        let order = order.as_object_mut().unwrap();
        order.extend(named.as_object().unwrap().clone());
        let answer = result(server.call("iphone_batch", json!(order))).await;
        let why = &answer["structuredContent"]["problems"][0]["reason"];
        assert!(why.as_str().unwrap().contains("without `name`"), "{answer}");
    }
    // So the routine still runs.
    let order = json!({ "steps": [act("home")], "name": "morning", "once_per": "12h" });
    let (outcome, _) = server.outcome("iphone_batch", order).await;
    assert_eq!(outcome, "sent");
}
