//! Several steps in one request.

use super::*;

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
    async fn batch(&self, steps: Value) -> Value {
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
    let log = std::fs::read_to_string(server.store.dir().join("actions.jsonl")).unwrap();
    assert!(log.contains("iphone_batch") && log.contains("sent 10 of 10"));
    assert!(!log.contains("0.3"), "{log}");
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
    server.phone.show_during_look(app_in_front(VAULT));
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
    server.phone.show_during_look(app_in_front(VAULT));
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
        while server.phone.actions().len() < 2 {
            sleep(Duration::from_millis(5)).await;
        }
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
        assert_eq!(report["outcome"], "unknown", "{answer}");
        assert_eq!(
            (&report["done"], &report["stopped"]["step"]),
            (&1.into(), &2.into())
        );
        assert_eq!(images(&answer), 0);
        let log = std::fs::read_to_string(server.store.dir().join("actions.jsonl")).unwrap();
        assert!(log.contains("unknown after 1 of 4"), "{log}");
    }
}

/// Shorter than it takes the server to look again by itself.
#[tokio::test]
async fn taking_control_for_a_moment_between_two_steps_ends_a_batch() {
    let server = start(Fake::default()).await;
    let steps = json!([
        open_step(OTHER),
        { "action": "pause", "seconds": 0.05 },
        open_step(APP)
    ]);
    let batch = server.call("iphone_batch", json!({ "steps": steps }));
    let (answer, ()) = tokio::join!(result(batch), async {
        in_use(&server.phone).await;
        server.store.update(|s| (s.take(), s.give())).unwrap();
    });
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
    let steps = json!({ "steps": [act("home"), act("picture")] });
    let refused = result(server.call_as(Some(&blind), "iphone_batch", steps)).await;
    assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
    assert_eq!(server.phone.actions(), ["home"]);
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
    let log = std::fs::read_to_string(server.store.dir().join("actions.jsonl")).unwrap();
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
        { "action": "pause", "seconds": 1 },
        tap(0.2),
        tap(0.3),
        tap(0.4)
    ]);
    let quick: Vec<_> = (0..20).map(|_| tap(0.1)).collect();
    for (name, change) in changes {
        for steps in [paused.clone(), json!(quick)] {
            let server = start(Fake::default()).await;
            let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
            let batch = json!({ "steps": steps, "capture": server.look().await });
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
                let at = std::time::Instant::now();
                let taps = server.phone.actions().len();
                (at, taps)
            };
            let ended = async {
                let answer = running.await;
                (answer, std::time::Instant::now())
            };
            let all = async { tokio::join!(ended, waiting, of_other, end) };
            let all = timeout(Duration::from_secs(20), all).await;
            let ((batch, stopped), waiting, of_other, (at, taps)) = all.expect(name);
            let case = format!("{name}: {batch}");
            assert!(stopped - at < Duration::from_secs(1), "{case}");
            assert_eq!(
                batch["structuredContent"]["outcome"], "partly_sent",
                "{case}"
            );
            assert_eq!(images(&batch), 0, "{case}");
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
