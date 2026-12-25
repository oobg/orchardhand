//! What the owner says to the shortcut, and what comes back.

use super::{
    commands::{Both, both, with_a_person},
    *,
};
use crate::{
    cli::own,
    serve::{shortcut::Door, voice},
};

const PRESET: &str = "tap --type button --name 'Mina Park'";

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
    voice::allow(&both.server.store, &both.server.id).unwrap();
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
async fn stop_status_and_repeat_always_work() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    let _serving = handover::serve(&server.store).unwrap();
    assert_eq!(phone.say("status").await.0, "told");
    assert!(phone.say("다시 말해 줘").await.1.contains("없어요"));
    let (state, kept) = phone.say("water the plants").await;
    assert_eq!(state, "kept");
    assert_eq!(phone.say("repeat").await.1, kept);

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
    for (tool, arguments) in [
        ("iphone_next_request", json!({})),
        ("iphone_wait_event", waiting.clone()),
    ] {
        let refused = as_other(tool, arguments).await;
        assert_eq!(refused["isError"], true);
        assert!(refused.to_string().contains(&other));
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
        assert_eq!(next(server).await, request, "the answer may have been lost");
        voice::allow(&server.store, &other).unwrap();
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
        ("done", "Your agent says: The plants have water.")
    );
    assert_eq!(phone.say("repeat").await.1, said);
    assert!(voice::deny(&server.store, &server.id).unwrap());
    assert!(!server.voice.may_answer(&server.id));
}

#[tokio::test]
async fn a_request_is_done_at_most_once() {
    let (both, phone) = heard(|voice| voice.times.kept = Duration::from_secs(3)).await;
    let server = &both.server;
    let resource = server.site.resource();
    let (other, tokens) = connect(&server.store, Rights::ALL, &resource);
    voice::allow(&server.store, &other).unwrap();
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
    voice::allow(&server.store, &third).unwrap();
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

async fn result_of(request: reqwest::RequestBuilder) -> Value {
    result(request).await
}
