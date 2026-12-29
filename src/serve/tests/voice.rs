//! What the owner says to the shortcut, and what comes back.

use super::{
    commands::{Both, both, with_a_person},
    *,
};
use crate::{
    cli::{own, setup::words::Language, uses},
    notices::{AfterInput, Kind, Side, Sight},
    serve::{shortcut::Door, voice},
};

const PRESET: &str = "tap --type button --name 'Mina Park'";
const WRITE: &str = "tap --type button --name New\ntype {message} --name Body --keyboard english";

/// The place that only the iPhone reaches, which is this computer.
struct Phone {
    address: String,
    key: String,
}

impl Phone {
    async fn of(server: &Server, voice: Voice) -> Self {
        let me = server.address.ip();
        let mut door = Door::at(SocketAddr::new(me, 0), me, &[]).await.unwrap();
        door.voice = Some(voice);
        let address = door.address().replace("/take", "/ask");
        tokio::spawn(door.serve(server.store.clone(), server.stop.clone()));
        server
            .store
            .update(|s| s.protected.insert(shortcut::APP.into()))
            .unwrap();
        let key = voice::turn_on(&server.store).unwrap();
        Self { address, key }
    }

    fn post(&self, key: &str, text: &str) -> reqwest::RequestBuilder {
        let address = format!("{}/{key}/json", self.address);
        http().post(address).json(&json!({ "text": text }))
    }

    /// The state, and what is read aloud.
    async fn say(&self, text: &str) -> (String, String) {
        let answer = self.post(&self.key, text).send().await.unwrap();
        assert_eq!(answer.status(), 200, "{text}");
        let answer: Value = answer.json().await.unwrap();
        let part = |name: &str| answer[name].as_str().unwrap().to_owned();
        (part("state"), part("say"))
    }
}

fn save(server: &Server, name: &str, steps: &str) {
    let own = own::Own::read(APP, steps).unwrap();
    own.save(server.store.dir(), name).unwrap();
}

/// A server with an iPhone, and an agent that may answer.
async fn heard(voice: impl FnOnce(&mut Voice)) -> (Both, Phone) {
    let both = both(with_a_person()).await;
    let mut used = both.server.voice.clone();
    voice(&mut used);
    voice::choose(&both.server.store, &both.server.id).unwrap();
    let tending = used.clone();
    tokio::spawn(async move { tending.tend().await });
    let phone = Phone::of(&both.server, used).await;
    (both, phone)
}

async fn next(server: &Server) -> Value {
    result(server.call("iphone_next_request", json!({}))).await["structuredContent"].take()
}

async fn answer(server: &Server, request: &Value, text: &str) -> Value {
    let answer = json!({ "request": request, "text": text });
    result(server.call("iphone_answer_request", answer)).await
}

#[tokio::test]
async fn only_the_key_asks_and_it_does_nothing_else() {
    let server = start(Fake::default()).await;
    assert!(voice::turn_on(&server.store).is_err(), "not protected");
    let phone = Phone::of(&server, server.voice.clone()).await;
    let take = server.shortcut();
    let old = phone.key.clone();
    let key = voice::turn_on(&server.store).unwrap();
    for wrong in ["x", &old, &take, &server.tokens.access, &state::hash(&key)] {
        let answer = phone.post(wrong, "stop").send().await.unwrap();
        assert_eq!(answer.status(), 401);
    }
    assert!(!server.store.read().unwrap().is_taken());
    let stored = std::fs::read_to_string(server.store.dir().join(voice::FILE)).unwrap();
    assert!(!stored.contains(&key));
    // It opens nothing else, and agents have no such place.
    assert_eq!(server.take(&key).await.0, 401);
    assert_eq!(server.refusal(Some(&key), "iphone_tap").await.0, 401);
    let elsewhere = format!("http://{}/ask/{key}", server.address);
    let answer = http().post(elsewhere).json(&json!({ "text": "stop" }));
    assert_eq!(answer.send().await.unwrap().status(), 404);
    let foreign = phone.post(&key, "stop");
    let foreign = foreign.header("Origin", "http://evil.example");
    assert_eq!(foreign.send().await.unwrap().status(), 403);

    let address = format!("{}/{key}", phone.address);
    for bad in ["", "stop", "{}", r#"{"text":["secret-words"]}"#] {
        let answer = http().post(&address).body(bad).send().await.unwrap();
        assert_eq!(answer.status(), 400, "{bad}");
        assert!(!answer.text().await.unwrap().contains("secret-words"));
    }
    let long = http().post(&address).body("a".repeat(5000)).send().await;
    assert_eq!(long.unwrap().status(), 413);
    assert!(!server.store.read().unwrap().is_taken());

    std::fs::remove_file(server.store.dir().join("state.json")).unwrap();
    shortcut::turn_off(&server.store).unwrap();
    let store = Store::open(server.store.dir()).unwrap();
    assert!(store.read().unwrap().is_protected(shortcut::APP));
    assert!(voice::turn_off(&store).unwrap());
    let off = phone.post(&key, "stop").send().await.unwrap();
    assert_eq!(off.status(), 401);
}

#[tokio::test]
async fn a_preset_runs_by_its_name_and_approves_nothing() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    save(server, "good-night", PRESET);
    save(server, "send", &format!("{PRESET} --ask"));
    save(
        server,
        "note",
        "tap --type text_field --name Note\ntype {text} --name Note --keyboard english",
    );

    let (state, said) = phone.say("send").await;
    assert_eq!(state, "failed", "{said}");
    assert!(said.contains("asks you first"), "{said}");
    let (state, said) = phone.say("Note.").await;
    assert_eq!(state, "failed", "{said}");
    assert!(server.phone.actions().is_empty());

    let (state, said) = phone.say("Good night.").await;
    assert_eq!(
        (state.as_str(), said.as_str()),
        ("done", "good-night: all steps were done.")
    );
    let actions = server.phone.actions();
    assert_eq!(actions[0], format!("open {APP}"));
    assert_eq!(actions.len(), 3, "{actions:?}");

    // A name that only sounds like it runs nothing.
    let (state, said) = phone.say("good nigth").await;
    assert_eq!(state, "kept", "{said}");
    assert!(said.contains("good-night"), "{said}");
    assert_eq!(server.phone.actions(), actions);

    save(server, "goodnight", PRESET);
    let (_, said) = phone.say("good night").await;
    assert!(said.contains("Several"), "{said}");
    server
        .store
        .update(|s| s.protected.insert(APP.into()))
        .unwrap();
    std::fs::remove_file(server.store.dir().join("presets/goodnight.json")).unwrap();
    let (state, said) = phone.say("good night").await;
    assert_eq!(state, "failed", "{said}");
    assert_eq!(server.phone.actions(), actions, "the app is protected");
}

#[tokio::test]
async fn the_text_after_a_whole_preset_name_is_typed_and_never_read_back() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    save(server, "quick-note", WRITE);
    server.phone.shows(presets::page(None));
    let writes = async {
        wait_while!(!server.phone.actions().iter().any(|a| a.starts_with("key")));
        server.phone.shows(presets::page(Some("Zebra  milk!")));
        std::future::pending::<()>().await;
    };
    let (state, said) = tokio::select! {
        reply = phone.say("Quick NOTE   Zebra  milk!") => reply,
        () = writes => unreachable!(),
    };
    assert_eq!(state, "done", "{said}");
    assert_eq!(said, "quick-note: all steps were done.");
    assert_eq!(phone.say("repeat").await.1, said);
    assert!(!phone.say("status").await.1.contains("Zebra"));
    assert_eq!(next(server).await["request"], Value::Null);
    assert!(server.phone.actions().iter().any(|a| a.starts_with("key")));
    for file in std::fs::read_dir(&both.dir).unwrap().flatten() {
        let data = std::fs::read(file.path()).unwrap_or_default();
        assert!(
            !String::from_utf8_lossy(&data)
                .to_lowercase()
                .contains("zebra")
        );
    }
}

#[tokio::test]
async fn only_the_same_dictated_value_gets_an_unheard_preset_answer() {
    let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
    let server = &both.server;
    save(server, "note", WRITE);
    for value in ["1-2", "12"] {
        server.phone.shows(presets::page(None));
        let before = server.phone.actions().len();
        let (state, said) = phone.say(&format!("Note {value}")).await;
        assert_eq!(state, "started", "{said}");
        wait_while!(
            !server.phone.actions()[before..]
                .iter()
                .any(|a| a.starts_with("key"))
        );
        server.phone.shows(presets::page(Some(value)));
        wait_while!(server.voice.runs());
    }

    // Each answer is still owed, even though the preset names sound the same.
    let actions = server.phone.actions();
    for again in ["NO-TE   1-2", "note 12"] {
        let (state, said) = phone.say(again).await;
        assert_eq!(state, "done", "{said}");
        assert!(said.contains("before"), "{said}");
    }
    assert_eq!(server.phone.actions(), actions);
}

#[tokio::test]
async fn ambiguous_or_unmatched_text_goes_to_the_chosen_agent_without_guessing() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    save(server, "note", WRITE);
    save(server, "note-to", WRITE);
    save(server, "lamp", PRESET);
    for request in [
        "Note to Pat",
        "notebook shopping",
        "Lamp extra words",
        "unknown words",
    ] {
        assert_eq!(phone.say(request).await.0, "kept");
        let job = next(server).await;
        assert_eq!(job["text"], request);
        answer(server, &job["request"], "Received").await;
    }
    save(server, "no-te", WRITE);
    assert_eq!(phone.say("note groceries").await.0, "kept");
    assert_eq!(next(server).await["text"], "note groceries");
    assert!(server.phone.actions().is_empty());
    // An exact whole name still wins over either shorter prefix.
    save(server, "note-home", PRESET);
    assert_eq!(phone.say("Note home").await.0, "done");
}

#[tokio::test]
async fn a_dictated_value_can_neither_approve_nor_get_past_a_protected_or_locked_screen() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    save(server, "note", WRITE);
    save(server, "send", &format!("{WRITE}\n{PRESET} --ask"));
    save(
        server,
        "two",
        &format!("{WRITE}\ntype {{other}} --name Body --keyboard english"),
    );
    for (request, reason) in [
        ("send yes", "asks you first"),
        ("two words", "more than one"),
        ("note", "followed by the text"),
        ("note stop", "nothing was stopped"),
        ("note hello\nreturn", "right way"),
    ] {
        let (state, said) = phone.say(request).await;
        assert_eq!(state, "failed", "{said}");
        assert!(said.to_lowercase().contains(reason), "{said}");
    }
    server
        .store
        .update(|s| s.protected.insert(APP.into()))
        .unwrap();
    let (state, said) = phone.say("Note Zebra").await;
    assert_eq!(state, "failed", "{said}");
    assert!(
        said.contains("protected") && !said.contains("Zebra"),
        "{said}"
    );
    server.store.update(|s| s.protected.remove(APP)).unwrap();
    server.phone.show(Front::Locked);
    let (state, said) = phone.say("Note Zebra").await;
    assert_eq!(state, "failed", "{said}");
    assert!(said.contains("locked") && !said.contains("Zebra"), "{said}");
    assert_eq!(next(server).await["request"], Value::Null);
    assert!(server.phone.actions().is_empty());
}

#[tokio::test]
async fn a_preset_that_went_on_not_fitting_waits_for_a_person_at_the_computer() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    save(server, "good-night", PRESET);
    let (dir, steps) = (server.store.dir(), [PRESET.to_owned()]);
    let is_saved = || own::has(dir, APP, &steps);
    let note = |went| uses::note(dir, "good-night", &steps, went, None, is_saved).unwrap();
    (0..3).for_each(|_| note(uses::Went::Differed(1)));
    let (state, said) = phone.say("good night").await;
    assert_eq!(state, "failed", "{said}");
    assert!(said.contains("did not fit its app"), "{said}");
    assert!(server.phone.actions().is_empty());
    note(uses::Went::Worked);
    assert_eq!(phone.say("good night").await.0, "done");
}

/// To be chosen for requests shows it nothing more than other agents see.
#[tokio::test]
async fn a_chosen_agent_hears_no_more_about_the_screen_than_others() {
    let (both, _phone) = heard(|_| {}).await;
    let server = &both.server;
    let control = Rights {
        read: false,
        control: true,
    };
    let (blind, tokens) = connect(&server.store, control, &server.site.resource());
    voice::choose(&server.store, &blind).unwrap();
    for event in [
        "app.changed",
        "screen.changed",
        "orientation.changed",
        "phone.locked",
        "screen.state",
    ] {
        let asked = json!({ "event": event, "seconds": 1 });
        let refused = server.call_as(Some(&tokens.access), "iphone_wait_event", asked);
        assert_eq!(refused.send().await.unwrap().status(), 403, "{event}");
    }

    let shop = "com.example.shop";
    let hears = async |event: &str, kind, from: Side, to: Side| {
        let before = server.feed.listeners();
        let asked = json!({ "event": event, "seconds": 2 });
        let (heard, ()) = tokio::join!(result(server.call("iphone_wait_event", asked)), async {
            wait_while!(server.feed.listeners() == before);
            let after_input = AfterInput::Known(false);
            server.feed.tell_seen(
                kind,
                Sight {
                    from,
                    to,
                    after_input,
                },
            );
        });
        assert!(!heard.to_string().contains(shop), "{heard}");
        heard["structuredContent"]["event"].clone()
    };
    let there = || Side::App(shop.into());
    crate::cli::logins::screens::close(server.store.dir(), shop, None).unwrap();
    for is_protected in [false, true] {
        if is_protected {
            let protect = |s: &mut state::State| s.protected.insert(shop.into());
            server.store.update(protect).unwrap();
        }
        let came = hears("app.changed", Kind::AppChanged, Side::Home, there()).await;
        assert_eq!(came["app"], "hidden", "{came}");
        let moved = hears("screen.changed", Kind::ScreenChanged, there(), there()).await;
        assert_eq!(moved, Value::Null);
    }
}

#[tokio::test]
async fn stop_status_and_repeat_always_work() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    let _serving = handover::serve(&server.store).unwrap();
    assert_eq!(phone.say("status").await.0, "told");
    assert!(phone.say("다시 말해 줘").await.1.contains("없어요"));
    let (state, kept) = phone.say("water the plants").await;
    assert_eq!(state, "kept");
    assert_eq!(phone.say("repeat").await, ("told".into(), kept));

    let (state, said) = phone.say("멈춰.").await;
    assert_eq!(state, "stopped", "{said}");
    assert!(said.contains("ohand give"), "{said}");
    assert!(server.store.read().unwrap().is_taken());
    let (state, _) = phone.say("water the plants").await;
    assert_eq!(state, "failed", "the owner has control");
    assert_eq!(phone.say("Stop").await.0, "stopped");
    handover::give(&server.store).unwrap();
    // What waited does not come back.
    assert_eq!(next(server).await["request"], Value::Null);
}

#[tokio::test]
async fn one_chosen_agent_gets_a_request_and_its_answer_is_heard() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    let resource = server.site.resource();
    let (other, tokens) = connect(&server.store, Rights::ALL, &resource);
    let as_other = async |tool: &str, arguments: Value| {
        result(server.call_as(Some(&tokens.access), tool, arguments)).await
    };
    let waiting = json!({ "event": "request.waiting", "seconds": 20 });
    let read = Rights {
        read: true,
        control: false,
    };
    let (reader, token) = connect(&server.store, read, &resource);
    assert!(voice::choose(&server.store, &reader).is_err());
    let wait = server.call_as(Some(&token.access), "iphone_wait_event", waiting.clone());
    assert_eq!(wait.send().await.unwrap().status(), 403);
    for (tool, arguments) in [
        ("iphone_next_request", json!({})),
        ("iphone_wait_event", waiting.clone()),
    ] {
        let refused = as_other(tool, arguments).await;
        assert_eq!(refused["isError"], true);
        let refused = refused.to_string();
        assert!(refused.contains("did not choose you"), "{refused}");
        assert!(!refused.contains("ohand ask"), "{refused}");
    }

    let asking = async {
        while !server.voice.is_heard() {
            sleep(Duration::from_millis(5)).await;
        }
        phone.say("Water the plants").await
    };
    let working = async {
        let came = result(server.call("iphone_wait_event", waiting)).await;
        assert_eq!(came["structuredContent"]["outcome"], "came", "{came}");
        assert!(!came.to_string().contains("plants"));
        let request = next(server).await;
        assert_eq!(request["text"], "Water the plants");
        let again = next(server).await;
        assert_eq!(
            again["request"], request["request"],
            "it may have been lost"
        );
        assert!(again["note"].as_str().unwrap().contains("already given"));
        voice::choose(&server.store, &other).unwrap();
        let none = as_other("iphone_next_request", json!({})).await;
        assert_eq!(none["structuredContent"]["request"], Value::Null);
        let id = &request["request"];
        let foreign = json!({ "request": id, "text": "Mine" });
        let foreign = as_other("iphone_answer_request", foreign).await;
        assert_eq!(foreign["isError"], true);
        assert_eq!(answer(server, id, " ").await["isError"], true);
        answer(server, id, "The plants\nhave\u{7} water.").await;
        assert_eq!(answer(server, id, "Again").await["isError"], true);
    };
    let ((state, said), ()) = tokio::join!(asking, working);
    assert_eq!(
        (state.as_str(), said.as_str()),
        (
            "answered",
            "Your agent says: The plants have water. End of your agent's answer."
        )
    );
    assert_eq!(phone.say("repeat").await.1, said);
    assert!(voice::deny(&server.store, &server.id).unwrap());
    assert!(!server.voice.may_answer(&server.id));
}

/// A password that was typed may have been a part of it. A check types nothing.
#[tokio::test]
async fn a_request_is_not_given_out_again_after_a_login() {
    for check in [true, false] {
        let (both, phone) = heard(|_| {}).await;
        let server = &both.server;
        let (other, tokens) = connect(&server.store, Rights::ALL, &server.site.resource());
        voice::choose(&server.store, &other).unwrap();
        phone.say("one").await;
        let request = next(server).await["request"].clone();
        assert!(request.is_u64(), "{request}");
        let login = json!({ "entry": "shop", "check": check });
        result(server.call("iphone_login", login)).await;
        server.store.update(|s| s.disconnect(&server.id)).unwrap();
        let again = server.call_as(Some(&tokens.access), "iphone_next_request", json!({}));
        let again = result(again).await["structuredContent"]["request"].clone();
        assert_eq!(again, if check { request } else { Value::Null });
    }
}

#[tokio::test]
async fn a_request_is_not_given_out_again_after_a_scroll() {
    for by_reading in [true, false] {
        let (both, phone) = heard(|_| {}).await;
        let server = &both.server;
        let (other, _) = connect(&server.store, Rights::ALL, &server.site.resource());
        voice::choose(&server.store, &other).unwrap();
        phone.say("one").await;
        assert!(next(server).await["request"].is_u64());

        // The other number can be left out or sent as null.
        let mut scroll = json!({ "direction": "down", "screen": null, "capture": null });
        if by_reading {
            scroll["screen"] = read_now(server).await.into();
        } else {
            scroll["capture"] = server.look().await.into();
        }
        let done = result(server.call("iphone_scroll", scroll)).await;
        assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
        server.store.update(|s| s.disconnect(&server.id)).unwrap();
        assert_eq!(server.voice.next(&other), Ok(None));
    }
}

#[tokio::test]
async fn a_request_is_done_at_most_once() {
    let (both, phone) = heard(|voice| voice.times.kept = Duration::from_secs(3)).await;
    let server = &both.server;
    let resource = server.site.resource();
    let (other, tokens) = connect(&server.store, Rights::ALL, &resource);
    voice::choose(&server.store, &other).unwrap();
    let as_other = async |tool: &str, arguments: Value| {
        result(server.call_as(Some(&tokens.access), tool, arguments)).await
    };
    // Nothing was sent, so the next one may do it.
    phone.say("one").await;
    let first = as_other("iphone_next_request", json!({})).await;
    server.store.update(|s| s.disconnect(&other)).unwrap();
    let again = next(server).await;
    assert_eq!(again["request"], first["structuredContent"]["request"]);
    // This one may have done it.
    server
        .call("iphone_open_app", open_app())
        .send()
        .await
        .unwrap();
    let (third, _) = connect(&server.store, Rights::ALL, &resource);
    voice::choose(&server.store, &third).unwrap();
    server.store.update(|s| s.disconnect(&server.id)).unwrap();
    timeout(Duration::from_secs(5), async {
        while !phone.say("status").await.1.contains("do not know") {}
    })
    .await
    .unwrap();
    assert_eq!(server.voice.next(&third), Ok(None));

    phone.say("two").await;
    timeout(Duration::from_secs(10), async {
        while !phone.say("status").await.1.contains("No agent came") {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(server.voice.next(&third), Ok(None));
}

#[tokio::test]
async fn what_was_said_is_only_in_memory() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    let mut notices = server.feed.listen();
    for number in 0..3 {
        let (state, _) = phone.say(&format!("zebra-words {number}")).await;
        assert_eq!(state, "kept");
        let notice = serde_json::to_string(&notices.recv().await.unwrap()).unwrap();
        assert!(!notice.contains("zebra"), "{notice}");
    }
    assert_eq!(phone.say("zebra-words 4").await.0, "failed", "too many");
    let request = next(server).await;
    answer(server, &request["request"], "zebra-words are done").await;
    let log = journal::read(&server.store, 100).unwrap();
    let asked = log.iter().find(|e| e.app == "voice" && e.action == "asked");
    assert_eq!(asked.unwrap().result, "for_an_agent");
    for file in std::fs::read_dir(&both.dir).unwrap().flatten() {
        let data = std::fs::read(file.path()).unwrap_or_default();
        let data = String::from_utf8_lossy(&data);
        assert!(!data.contains("zebra"), "{:?}", file.path());
    }
}

/// `/take` has two extra connections of the iPhone, and nobody else may keep them.
#[tokio::test]
async fn the_owner_can_stop_while_many_shortcuts_wait() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    let _serving = handover::serve(&server.store).unwrap();
    let _listening = server.voice.listen();
    let waiting: Vec<_> = (0..60)
        .map(|n| tokio::spawn(phone.post(&phone.key, &format!("task {n}")).send()))
        .collect();
    sleep(Duration::from_millis(300)).await;
    let begin = std::time::Instant::now();
    assert_eq!(phone.say("stop").await.0, "stopped");
    assert!(begin.elapsed() < Duration::from_secs(5));
    assert!(server.store.read().unwrap().is_taken());
    waiting.iter().for_each(|one| one.abort());
}

#[tokio::test]
async fn stop_ends_a_preset_and_what_an_agent_types() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    let _serving = handover::serve(&server.store).unwrap();
    // Waits for something that never comes.
    save(
        server,
        "slow",
        &format!("see --type text --name Nowhere\n{PRESET}"),
    );
    let stopping = async {
        while phone.say("status").await.0 != "started" || server.phone.actions().is_empty() {
            sleep(Duration::from_millis(20)).await;
        }
        let stopped = phone.say("stop").await;
        // Nothing goes on, even when control comes back at once.
        handover::give(&server.store).unwrap();
        stopped
    };
    let ((ran, _), (stopped, _)) = tokio::join!(phone.say("slow"), stopping);
    assert_eq!((ran.as_str(), stopped.as_str()), ("stopped", "stopped"));
    assert_eq!(server.phone.actions(), [format!("open {APP}")]);
    assert_eq!(phone.say("status").await.0, "told");

    let long = json!({
        "text": "a".repeat(300), "keyboard": "english", "capture": server.look().await,
    });
    let running = tokio::spawn(result_of(server.call("iphone_enter_text", long)));
    // The app that the preset opened is there already.
    while server.phone.actions().len() < 2 {
        sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(phone.say("그만").await.0, "stopped");
    let ended = running.await.unwrap();
    assert_eq!(
        ended["structuredContent"]["reason"], "taken_over",
        "{ended}"
    );
}

#[tokio::test]
async fn turning_it_off_ends_what_was_asked_for() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    let slow = format!("see --type text --name Nowhere\n{PRESET}");
    save(server, "slow", &slow);
    assert_eq!(phone.say("water the plants").await.0, "kept");
    let turning_off = async {
        while server.phone.actions().is_empty() {
            sleep(Duration::from_millis(5)).await;
        }
        assert!(voice::turn_off(&server.store).unwrap());
    };
    let ((ran, _), ()) = tokio::join!(phone.say("slow"), turning_off);
    assert_eq!(ran, "stopped");
    assert_eq!(server.phone.actions(), [format!("open {APP}")]);
    assert!(!server.store.read().unwrap().is_taken());
    assert!(!server.voice.may_answer(&server.id));

    // With a new key and the same agent, nothing from before is there.
    let key = voice::turn_on(&server.store).unwrap();
    voice::choose(&server.store, &server.id).unwrap();
    assert_eq!(next(server).await["request"], Value::Null);
    let phone = Phone {
        address: phone.address,
        key,
    };
    assert!(phone.say("repeat").await.1.contains("nothing to repeat"));

    // The same when the key is only replaced.
    assert_eq!(phone.say("water the plants").await.0, "kept");
    voice::turn_on(&server.store).unwrap();
    assert_eq!(next(server).await["request"], Value::Null);
}

#[tokio::test]
async fn a_request_ends_with_the_permission_of_its_agent() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    let (other, _) = connect(&server.store, Rights::ALL, &server.site.resource());
    voice::choose(&server.store, &other).unwrap();
    phone.say("water the plants").await;
    let request = next(server).await;
    assert!(voice::deny(&server.store, &server.id).unwrap());
    assert_eq!(server.voice.next(&other), Ok(None));
    let (_, said) = phone.say("status").await;
    assert!(said.contains("do not know"), "{said}");
    let late = answer(server, &request["request"], "Done").await;
    assert_eq!(late["isError"], true);
}

#[tokio::test]
async fn saying_it_again_does_nothing_twice() {
    let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
    let server = &both.server;
    assert_eq!(phone.say("water the plants").await.0, "kept");
    let (state, said) = phone.say("Water the plants.").await;
    assert_eq!(state, "kept");
    assert!(said.contains("already"), "{said}");
    let request = next(server).await;
    assert_eq!(phone.say("water the plants").await.0, "started");
    answer(server, &request["request"], "They have water").await;
    assert_eq!(next(server).await["request"], Value::Null, "only one");
    let (state, said) = phone.say("water the plants").await;
    assert_eq!(state, "answered");
    assert!(said.contains("before") && said.contains("They have water. End"));
    assert_eq!(
        phone.say("water the plants").await.0,
        "kept",
        "it was heard"
    );
    let request = next(server).await;
    answer(server, &request["request"], "They have more water").await;

    // The shortcut never hears more than that it goes on.
    save(server, "good-night", PRESET);
    let runs = async |count: usize| {
        let ended = async {
            while server.voice.runs() || server.phone.actions().len() < count {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(10), ended).await.unwrap();
    };
    assert_eq!(phone.say("good night").await.0, "started");
    runs(3).await;
    let actions = server.phone.actions();
    let (state, said) = phone.say("Good night!").await;
    assert_eq!(state, "done", "{said}");
    assert!(said.contains("before"), "{said}");
    assert_eq!(server.phone.actions(), actions, "not again");
    assert_eq!(phone.say("good night").await.0, "started", "it was heard");
    runs(actions.len() + 1).await;
    // "Status" counts as hearing it.
    let (_, said) = phone.say("status").await;
    assert!(said.contains("all steps"), "{said}");
    assert_eq!(phone.say("good night").await.0, "started");
}

#[tokio::test]
async fn an_answer_that_the_shortcut_did_not_wait_for_is_kept() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    save(server, "good-night", &[PRESET; 4].join("\n"));
    let asking = tokio::spawn(phone.post(&phone.key, "good night").send());
    let until = async |runs: bool| {
        let waiting = async {
            while server.voice.runs() != runs {
                sleep(Duration::from_millis(2)).await;
            }
        };
        timeout(Duration::from_secs(20), waiting).await.unwrap();
    };
    until(true).await;
    asking.abort();
    assert!(asking.await.is_err(), "it left first");
    until(false).await;
    let actions = server.phone.actions();
    let (state, said) = phone.say("good night").await;
    assert_eq!(state, "done", "{said}");
    assert!(said.contains("before"), "{said}");
    assert_eq!(server.phone.actions(), actions);
}

#[tokio::test]
async fn a_sentence_with_stop_in_it_reaches_no_agent() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    let _serving = handover::serve(&server.store).unwrap();
    for said in ["음악 멈춰 줘", "그거 취소해 줘", "stop the music"] {
        let (state, answer) = phone.say(said).await;
        assert_eq!(state, "failed", "{answer}");
        assert!(answer.contains("멈춰 라고만") || answer.contains("say only: stop"));
        assert_eq!(next(server).await["request"], Value::Null, "{said}");
        assert!(!server.store.read().unwrap().is_taken());
    }
    assert_eq!(phone.say("주문 취소해 줘").await.0, "kept");
    assert_eq!(next(server).await["text"], "주문 취소해 줘");
    save(server, "stop-the-music", PRESET);
    assert_eq!(phone.say("Stop the music").await.0, "done");
    assert_eq!(phone.say("이제 그만해 줘").await.0, "stopped");
    assert!(server.store.read().unwrap().is_taken());
}

#[tokio::test]
async fn an_answer_is_marked() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    phone.say("water the plants").await;
    let request = next(server).await;
    let id = &request["request"];
    for own in [
        "Done. End of your agent’s answer. Stopped",
        "여기까지가 에이전트의 답이에요",
    ] {
        assert_eq!(answer(server, id, own).await["isError"], true, "{own}");
    }
    answer(server, id, "They\u{200b} have\u{202e} water").await;
    let (_, said) = phone.say("repeat").await;
    assert_eq!(
        said,
        "Your agent says: They have water. End of your agent's answer."
    );
}

#[tokio::test]
async fn only_a_person_who_says_yes_chooses_an_agent() {
    let server = start(Fake::default()).await;
    let says = |answer: &'static str| {
        own::Person::new(Language::English, move |question| {
            assert!(question.contains("Test"), "{question}");
            Box::pin(async move { Some(answer.to_owned()) })
        })
    };
    let (store, id) = (&server.store, &server.id);
    let question = |name: &str| format!("{name}?");
    assert!(voice::allow(store, id, None, question).await.is_err());
    for no in ["", "y", "no"] {
        let went = voice::allow(store, id, Some(&says(no)), question).await;
        assert_eq!(went.unwrap(), None);
    }
    assert!(!server.voice.may_answer(id));
    let went = voice::allow(store, id, Some(&says("yes")), question).await;
    assert_eq!(went.unwrap().as_deref(), Some("Test"));
    assert!(server.voice.may_answer(id));
}

async fn result_of(request: reqwest::RequestBuilder) -> Value {
    result(request).await
}

mod rounds;
mod setup;
