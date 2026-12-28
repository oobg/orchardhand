//! The page on the iPhone that lets an agent in, and the terminal next to it.

use std::{
    collections::VecDeque,
    sync::atomic::{AtomicUsize, Ordering},
};

use tokio::sync::{Mutex, mpsc};

use super::*;
use crate::{
    cli::{
        setup::words::{Language, Line, Words as Said},
        way::{Computer, Whose},
    },
    notices::Kind as Notable,
    serve::{
        invite::note,
        login::{INVITATION, INVITED},
        shortcut::Door,
        state::{INVITATION_LIFE, Step, WELCOME_LIFE},
        welcome::{Invite, NotOpen, Owner, ask, end_in_time, let_in_with},
    },
};

/// The server, and the page for the iPhone, which is this computer.
struct Home {
    server: Server,
    page: String,
    /// Where another computer asks.
    asks: String,
    serving: Option<handover::Running>,
    /// What the command that invites holds.
    command: std::sync::Mutex<Option<handover::Inviting>>,
}

async fn home() -> Home {
    let server = start(Fake::default()).await;
    let serving = handover::serve(&server.store).unwrap();
    let me = server.address.ip();
    let names = ["my-mac".to_owned()];
    let door = Door::at(SocketAddr::new(me, 0), me, &names);
    let mut door = door.await.unwrap();
    door.look = |_, _| {
        let (name, owner) = ("laptop".into(), "me@example.com".into());
        Box::pin(async { Whose::Own(Computer { name, owner }) })
    };
    let asks = door.asking();
    let sites = std::slice::from_ref(&server.site);
    let (page, none) = (door.pages(), Err("none".into()));
    let address = page[0].clone();
    server.store.update(|s| s.serves("one")).unwrap();
    note(&server.store, sites, Trust::Nothing, "one", none, Ok(page)).unwrap();
    tokio::spawn(door.serve(server.store.clone(), server.stop.clone()));
    let store = server.store.clone();
    tokio::spawn(async move { end_in_time(&store).await });
    Home {
        server,
        page: address,
        asks,
        serving: Some(serving),
        command: Default::default(),
    }
}

impl Home {
    /// What the page sends.
    async fn send(&self, path: &str, code: &str) -> (u16, Value) {
        let request = http().post(format!("{}{path}", self.page));
        let request = request.header("Origin", &self.page).body(code.to_owned());
        let answer = request.send().await.unwrap();
        let status = answer.status().as_u16();
        (status, answer.json().await.unwrap_or_default())
    }

    /// As when the owner has begun, and what an agent would have to know.
    fn begin(&self) -> String {
        let store = &self.server.store;
        let inviting =
            handover::take_to_invite(store, "one", "Cloud".into(), Rights::ALL, false).unwrap();
        let code = inviting.keys.code.clone();
        *self.command.lock().unwrap() = Some(inviting);
        code
    }

    /// The system lets go of what the command held.
    fn command_dies(&self) {
        drop(self.command.lock().unwrap().take().unwrap());
    }

    async fn is_over(&self) {
        let ends = async {
            while self.step() != Step::Over {
                sleep(Duration::from_millis(50)).await;
            }
        };
        let ends = tokio::time::timeout(Duration::from_secs(10), ends).await;
        assert!(ends.is_ok(), "it goes on");
    }

    fn step(&self) -> Step {
        self.server.store.read().unwrap().welcomed().unwrap().step
    }

    fn is_taken(&self) -> bool {
        self.server.store.read().unwrap().is_taken()
    }

    /// The agent uses the text.
    async fn log_in(&self, text: &str) -> (u16, Value) {
        let (_, after) = text.split_once("pre-authorized_code=").unwrap();
        let code = after.lines().next().unwrap();
        let fields = [
            ("grant_type", INVITATION),
            ("client_id", INVITED),
            ("pre-authorized_code", code),
        ];
        self.server.token(&fields).await
    }
}

#[tokio::test]
async fn one_press_on_the_iphone_makes_one_invitation() {
    let home = home().await;
    let code = home.begin();
    for _ in 0..3 {
        let page = http().get(&home.page).send().await.unwrap();
        assert_eq!(page.status(), 200);
        assert_eq!(home.send("/step", &code).await.1["step"], "waiting");
    }
    let (status, made) = home.send("/invite", &code).await;
    assert_eq!((status, &made["step"]), (200, &json!("invited")));
    let text = made["text"].as_str().unwrap().to_owned();
    let check = home.send("/step", &code).await.1;
    assert!(check["remaining_ms"].as_u64().unwrap() > 0);
    assert_eq!(check["round"], made["round"]);
    assert!(check["text"].is_null());
    let (status, again) = home.send("/invite", &code).await;
    assert_eq!((status, &again["text"]), (200, &Value::Null), "only once");

    let mut told = home.server.feed.listen();
    let (status, tokens) = home.log_in(&text).await;
    assert_eq!(status, 200, "{tokens}");
    assert_eq!(told.try_recv().unwrap().kind, Notable::Invited);
    assert_eq!(home.send("/step", &code).await.1["step"], "connected");
    // Both the new agent and the one from before go on.
    for token in [
        tokens["access_token"].as_str().unwrap(),
        &home.server.tokens.access,
    ] {
        let look = home
            .server
            .call_as(Some(token), "iphone_screenshot", json!({}));
        assert_eq!(images(&result(look).await), 1);
    }
    let log = std::fs::read_dir(home.server.store.dir()).unwrap();
    let secret = text.split_once("pre-authorized_code=").unwrap().1;
    let secret = secret.lines().next().unwrap();
    for file in log.map(|file| file.unwrap().path()) {
        if file.extension().is_none_or(|end| end != "lock") {
            let kept = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
            assert!(!kept.contains(secret), "{}", file.display());
        }
    }
}

#[tokio::test]
async fn no_agent_sees_or_touches_the_iphone_until_the_invitation_is_used() {
    let home = home().await;
    let refused = async || {
        for (tool, input) in [
            ("iphone_screenshot", json!({})),
            ("iphone_read_screen", json!({})),
            ("iphone_status", json!({})),
            ("iphone_open_app", open_app()),
            ("iphone_tap", json!({ "x": 0.5, "y": 0.5, "capture": 1 })),
        ] {
            let answer = result(home.server.call(tool, input)).await;
            let said = answer.to_string();
            let says_who = said.contains("taken_over") || said.contains("took control");
            assert!(says_who && images(&answer) == 0, "{tool}: {said}");
            assert!(!said.contains("pre-authorized"), "{said}");
        }
    };
    let code = home.begin();
    refused().await;
    let text = home.send("/invite", &code).await.1["text"].to_string();
    refused().await;
    assert_eq!(home.log_in(&text.replace("\\n", "\n")).await.0, 200);
    let status = result(home.server.call("iphone_status", json!({}))).await;
    assert!(!status.to_string().contains("taken_over"));
}

#[tokio::test]
async fn only_this_page_in_the_browser_of_the_iphone_gets_an_answer() {
    let home = home().await;
    let code = home.begin();
    let page = http().get(&home.page).send().await.unwrap();
    let header = |name: &str| page.headers()[name].to_str().unwrap().to_owned();
    assert_eq!(header("Cache-Control"), "no-store");
    assert_eq!(header("X-Frame-Options"), "DENY");
    let policy = header("Content-Security-Policy");
    for rule in [
        "default-src 'none'",
        "frame-ancestors 'none'",
        "form-action 'none'",
    ] {
        assert!(policy.contains(rule), "{policy}");
    }
    for path in ["/invite", "/step"] {
        for origin in [
            None,
            Some("null"),
            Some("http://evil.example"),
            Some("http://my-mac"),
        ] {
            let mut request = http().post(format!("{}{path}", home.page));
            if let Some(origin) = origin {
                request = request.header("Origin", origin);
            }
            let answer = request.body(code.clone()).send().await.unwrap();
            assert_eq!(answer.status(), 403, "{path} {origin:?}");
        }
        let looked = http().get(format!("{}{path}", home.page)).send().await;
        assert_eq!(looked.unwrap().status(), 405);
        let elsewhere = http().post(home.server.url(path)).body(code.clone());
        let status = elsewhere.send().await.unwrap().status();
        assert_eq!(status, 404, "the address for agents has no such page");
    }
    let rebound = http().get(&home.page).header("Host", "evil.example").send();
    assert_eq!(rebound.await.unwrap().status(), 403);
    let port = home.page.rsplit(':').next().unwrap();
    let named = http()
        .get(&home.page)
        .header("Host", format!("my-mac:{port}"));
    assert_eq!(named.send().await.unwrap().status(), 200);
    assert_eq!(home.step(), Step::Waiting, "nothing was used up");
    assert!(
        !home
            .server
            .store
            .read()
            .unwrap()
            .welcomed()
            .unwrap()
            .is_open
    );

    let other = Door::at(
        SocketAddr::new(home.server.address.ip(), 0),
        "100.64.0.9".parse().unwrap(),
        &[],
    );
    let other = other.await.unwrap();
    let address = other.pages()[0].clone();
    tokio::spawn(other.serve(home.server.store.clone(), home.server.stop.clone()));
    assert!(http().get(address).send().await.is_err(), "not the iPhone");
}

#[tokio::test]
async fn a_code_cannot_be_guessed_and_ends_after_a_while() {
    let home = home().await;
    let code = home.begin();
    let wrong = if code == "123456" { "654321" } else { "123456" };
    for _ in 0..4 {
        assert_eq!(home.send("/step", wrong).await.0, 403);
    }
    assert_eq!(home.send("/step", &code).await.0, 200, "one guess is left");
    assert!(home.is_taken());
    assert_eq!(home.send("/invite", wrong).await.0, 403);
    assert_eq!(home.send("/invite", &code).await.0, 403);
    assert_eq!(home.step(), Step::Over);
    assert!(!home.is_taken(), "agents go on");

    // What comes with an address is no guess, because any page could open that.
    let code = home.begin();
    let link = |home: &Home| {
        let command = home.command.lock().unwrap();
        command.as_ref().unwrap().keys.link.clone()
    };
    for _ in 0..9 {
        let wrong = "A".repeat(link(&home).len());
        assert_eq!(home.send("/step", &wrong).await.0, 403);
    }
    assert_eq!(home.send("/step", &code).await.0, 200);
    // Wrong digits after the button do not end what the owner made.
    let link = link(&home);
    let text = home.send("/invite", &link).await.1["text"].to_string();
    for _ in 0..9 {
        assert_eq!(home.send("/step", wrong).await.0, 403);
    }
    for right in [&code, &link] {
        assert_eq!(home.send("/step", right).await.1["step"], "invited");
    }
    assert_eq!(home.log_in(&text.replace("\\n", "\n")).await.0, 200);

    // Whether the server ended it already does not matter.
    let store = &home.server.store;
    for is_ended in [false, true] {
        let code = home.begin();
        store.wait(WELCOME_LIFE);
        if is_ended {
            store.update(|s| s.lapse(store.now())).unwrap();
            assert_eq!(home.step(), Step::Over);
        }
        let (status, late) = home.send("/invite", &code).await;
        // The server may end it before this comes, so both answers are right at first.
        let is_refused = status == 403 && !is_ended;
        let says_over = status == 200 && late["step"] == "over";
        assert!(is_refused || says_over, "{status}, ended: {is_ended}");
        assert_eq!(late["text"], Value::Null, "ended: {is_ended}");
        // One that was made would go on for longer than this waits.
        home.is_over().await;
        assert!(!home.is_taken(), "agents go on");
    }

    // The command is gone, and the server ends it.
    let code = home.begin();
    let text = home.send("/invite", &code).await.1["text"]
        .as_str()
        .unwrap()
        .to_owned();
    home.server.store.wait(INVITATION_LIFE);
    wait_while!(home.is_taken());
    assert_eq!(home.step(), Step::Over);
    assert_eq!(home.log_in(&text).await.0, 400);
}

#[tokio::test]
async fn whatever_the_owner_does_with_control_counts() {
    let home = home().await;
    let store = &home.server.store;
    // The owner had control before, so agents do not get it.
    handover::take(store).unwrap();
    let code = home.begin();
    let text = home.send("/invite", &code).await.1["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(home.log_in(&text).await.0, 200);
    assert!(home.is_taken() && home.step() == Step::Connected);
    handover::give(store).unwrap();

    // Giving or taking control ends it, with the invitation.
    for gives in [true, false] {
        let code = home.begin();
        let text = home.send("/invite", &code).await.1["text"]
            .as_str()
            .unwrap()
            .to_owned();
        if gives {
            handover::give(store).unwrap();
        } else {
            handover::take(store).unwrap();
        }
        assert_eq!((home.step(), home.is_taken()), (Step::Over, !gives));
        assert_eq!(home.log_in(&text).await.0, 400);
        handover::give(store).unwrap();
    }

    let code = home.begin();
    let text = home.send("/invite", &code).await.1["text"]
        .as_str()
        .unwrap()
        .to_owned();
    store.update(state::State::disconnect_all).unwrap();
    assert_eq!((home.step(), home.is_taken()), (Step::Over, false));
    assert_eq!(home.log_in(&text).await.0, 400);
}

#[tokio::test]
async fn an_invitation_ends_with_its_command() {
    let home = home().await;
    let store = &home.server.store;
    // Whether the text was made already does not matter.
    for is_made in [false, true] {
        let code = home.begin();
        let made = async || home.send("/invite", &code).await.1["text"].to_string();
        let text = if is_made { Some(made().await) } else { None };
        // It goes on for as long as the command does.
        sleep(Duration::from_millis(1500)).await;
        assert!(home.step() != Step::Over && home.is_taken());
        home.command_dies();
        home.is_over().await;
        assert!(!home.is_taken(), "agents go on");
        let late = home.send("/invite", &code).await.1;
        assert_eq!(
            (&late["step"], &late["text"]),
            (&json!("over"), &Value::Null)
        );
        if let Some(text) = text {
            let status = home.log_in(&text.replace("\\n", "\n")).await.0;
            assert_eq!(status, 400);
        }
    }

    // The owner had control before.
    handover::take(store).unwrap();
    home.begin();
    home.command_dies();
    home.is_over().await;
    assert!(home.is_taken());
    handover::give(store).unwrap();
}

/// When the agent from before did not surely stop.
#[tokio::test]
async fn the_owner_can_keep_control_after_an_invitation() {
    let home = home().await;
    let store = &home.server.store;
    for is_locked in [false, true] {
        home.begin();
        {
            let _held = is_locked.then(|| store.lock(true).unwrap());
            let command = home.command.lock().unwrap();
            handover::keep(store, command.as_ref().unwrap()).unwrap();
        }
        home.command_dies();
        home.is_over().await;
        assert!(home.is_taken(), "locked: {is_locked}");
        assert!(handover::give(store).unwrap());
        assert!(!home.is_taken());
    }
    // It ended meanwhile, and the agents had control again.
    home.begin();
    handover::give(store).unwrap();
    assert!(!home.is_taken());
    handover::keep(store, home.command.lock().unwrap().as_ref().unwrap()).unwrap();
    assert!(home.is_taken());
}

#[tokio::test]
async fn says_that_another_program_keeps_the_lock() {
    let home = home().await;
    let store = &home.server.store;
    let lock = std::fs::File::create(store.dir().join("inviting.lock")).unwrap();
    lock.lock().unwrap();
    let begun = handover::take_to_invite(store, "one", "Cloud".into(), Rights::ALL, false);
    let why = begun.err().unwrap().to_string();
    assert!(why.contains("inviting.lock"), "{why}");
    assert!(!home.is_taken(), "agents go on");
}

#[tokio::test]
async fn a_take_during_an_invitation_stays() {
    let home = home().await;
    let store = &home.server.store;
    for is_locked in [false, true] {
        for dies in [false, true] {
            let code = home.begin();
            let text = home.send("/invite", &code).await.1["text"].to_string();
            {
                let _held = is_locked.then(|| store.lock(true).unwrap());
                let take = handover::take(store).unwrap();
                assert_eq!(take.trouble.is_some(), is_locked);
            }
            if dies {
                home.command_dies();
            }
            home.is_over().await;
            assert!(home.is_taken(), "locked: {is_locked}, dies: {dies}");
            let status = home.log_in(&text.replace("\\n", "\n")).await.0;
            assert_eq!(status, 400);
            assert!(home.is_taken());
            assert!(handover::give(store).unwrap());
            assert!(!home.is_taken());
        }
        // The agent came before the server saw the take.
        if is_locked {
            let code = home.begin();
            let text = home.send("/invite", &code).await.1["text"].to_string();
            let held = store.lock(true).unwrap();
            handover::take(store).unwrap();
            drop(held);
            home.log_in(&text.replace("\\n", "\n")).await;
            assert!(home.is_taken());
            handover::give(store).unwrap();
            // Control that the owner has by a mark is not given back either.
            let held = store.lock(true).unwrap();
            handover::take(store).unwrap();
            drop(held);
            home.begin();
            sleep(Duration::from_millis(1500)).await;
            assert_eq!(home.step(), Step::Waiting);
            home.command_dies();
            home.is_over().await;
            assert!(home.is_taken());
            handover::give(store).unwrap();
        }
    }
}

#[tokio::test]
async fn the_browser_can_use_the_inline_script_and_style() {
    use base64::{Engine, prelude::BASE64_STANDARD};
    use sha2::{Digest, Sha256};

    let home = home().await;
    let page = http().get(&home.page).send().await.unwrap();
    let policy = page.headers()["Content-Security-Policy"]
        .to_str()
        .unwrap()
        .to_owned();
    let html = page
        .text()
        .await
        .unwrap()
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    for tag in ["script", "style"] {
        let start = format!("<{tag}>");
        let end = format!("</{tag}>");
        let (_, rest) = html.split_once(&start).unwrap();
        let (text, _) = rest.split_once(&end).unwrap();
        let hash = BASE64_STANDARD.encode(Sha256::digest(text));
        assert!(policy.contains(&format!("{tag}-src 'sha256-{hash}'")));
    }
}

#[tokio::test]
async fn the_page_speaks_korean_and_english() {
    let home = home().await;
    let page = async |languages: &str| {
        let page = http().get(&home.page).header("Accept-Language", languages);
        page.send().await.unwrap().text().await.unwrap()
    };
    let korean = page("ko-KR,ko;q=0.9,en;q=0.8").await;
    assert!(korean.contains("<html lang=\"ko\">") && korean.contains("에이전트 초대하기"));
    let english = page("en-US,ko;q=0.5").await;
    assert!(english.contains("<html lang=\"en\">") && english.contains("Invite an agent"));
    for (page, language, check, until) in [
        (
            &english,
            Language::English,
            "Ask your agent",
            "used or ends",
        ),
        (
            &korean,
            Language::Korean,
            "물어보세요",
            "쓰이거나 끝날 때까지",
        ),
    ] {
        let used = Said::from(Line::ConnectionUnconfirmed).told_in(language, "ohand");
        assert!(page.contains(&used) && used.contains(check));
        let others = Said::from(Line::OthersWait).told_in(language, "ohand");
        assert!(page.contains(&others) && others.contains(until));
        let (ended, held) = match language {
            Language::English => ("This invitation is over", "already connected"),
            Language::Korean => ("이 초대는 끝났습니다", "이미 연결된"),
        };
        let over = page
            .split_once("id=\"over\"")
            .unwrap()
            .1
            .split_once("</section>")
            .unwrap()
            .0;
        assert!(over.contains(ended) && !over.contains("ohand give"));
        let paused = Said::from(Line::AgentsStillPaused).told_in(language, "ohand");
        assert!(paused.contains(held) && !paused.contains("ohand give"));
        for line in [Line::StillKeptOut, Line::InviteUnknown, Line::NobodyCameIn] {
            assert!(
                !Said::from(line)
                    .told_in(language, "ohand")
                    .contains("ohand give")
            );
        }
    }
    assert!(page("de-DE").await.contains("<html lang=\"en\">"));
    for page in [korean, english] {
        let (markup, _) = page.split_once("<script>").unwrap();
        let left = markup.split_once("</style>").unwrap().1;
        assert!(!left.contains('{'), "every word is there: {left}");
    }
}

// --- Another computer asks ---

impl Home {
    async fn asks(&self) -> (u16, Value) {
        let answer = http().post(format!("{}/ask", self.asks)).send();
        let answer = answer.await.unwrap();
        let status = answer.status().as_u16();
        (status, answer.json().await.unwrap_or_default())
    }

    async fn hears(&self, key: &str) -> (u16, String) {
        let answer = http().post(format!("{}/answer", self.asks));
        let answer = answer.body(key.to_owned()).send().await.unwrap();
        (answer.status().as_u16(), answer.text().await.unwrap())
    }

    /// The owner's button on the page.
    async fn decides(&self, code: &str, id: &Value, allows: bool) -> (u16, Value) {
        let answer = http().post(format!("{}/answer", self.page));
        let answer = answer
            .header("Origin", &self.page)
            .json(&json!({ "code": code, "id": id, "allows": allows }));
        let answer = answer.send().await.unwrap();
        let status = answer.status().as_u16();
        (status, answer.json().await.unwrap_or_default())
    }
}

#[tokio::test]
async fn another_computer_is_let_in_when_the_owner_allows_it() {
    let home = home().await;
    assert_eq!(home.asks().await.0, 409, "nobody invites");
    let code = home.begin();
    assert_eq!(home.asks().await.0, 409, "the page is not open yet");
    assert_eq!(home.send("/step", &code).await.1["asks"], Value::Null);
    let help = http().get(&home.asks).send().await.unwrap();
    assert!(help.text().await.unwrap().contains("ohand invite"));

    let (status, asked) = home.asks().await;
    assert_eq!(status, 200);
    let (number, key) = (&asked["number"], asked["key"].as_str().unwrap());
    let shown = home.send("/step", &code).await.1;
    let id = &shown["asks"]["id"];
    assert!(id.as_str().unwrap().len() > 20);
    assert_eq!(
        shown["asks"],
        json!({ "id": id, "of": { "name": "laptop", "owner": "me@example.com" }, "number": number })
    );
    assert_eq!(shown["answered"], false);
    assert!(!shown.to_string().contains(key));
    let other = home.server.store.update(|s| {
        let now = home.server.store.now();
        s.may_ask_welcome(now, [100, 64, 0, 9].into())
    });
    assert_eq!(other.unwrap(), Err(state::NoAsk::Busy), "one at a time");
    assert_eq!(home.hears("wrong").await.0, 410);
    assert_eq!(home.step(), Step::Waiting, "nothing was made yet");

    for other in [number, &json!(""), &json!("another")] {
        let decided = home.decides(&code, other, true).await;
        assert_eq!(decided, (200, json!({ "done": false })));
    }
    assert_eq!(home.decides("000", id, true).await.0, 403);
    let waits = home.hears(key);
    let allows = async {
        sleep(Duration::from_millis(100)).await;
        home.decides(&code, id, true).await
    };
    let ((status, text), decided) = tokio::join!(waits, allows);
    assert_eq!(decided, (200, json!({ "done": true })));
    assert_eq!(status, 200, "{text}");
    assert_eq!(home.step(), Step::Invited);
    assert_eq!(home.send("/step", &code).await.1["answered"], true);
    assert_eq!(home.hears(key).await.0, 410, "only once");
    assert_eq!(home.log_in(&text).await.0, 200);
    assert_eq!(home.step(), Step::Connected);
    for file in ["actions.jsonl", "activity.jsonl", "logins.jsonl"] {
        let log = std::fs::read_to_string(home.server.store.dir().join(file));
        assert!(!log.unwrap_or_default().contains("laptop"), "{file}");
    }
}

#[tokio::test]
async fn whoever_missed_the_answer_can_ask_again() {
    let home = home().await;
    let code = home.begin();
    home.send("/step", &code).await;
    let shown = async || home.send("/step", &code).await.1["asks"].clone();
    let (_, first) = home.asks().await;
    let before = shown().await;
    let (status, second) = home.asks().await;
    assert_eq!(status, 200);
    assert_ne!(first["number"], second["number"]);
    assert_eq!(home.hears(first["key"].as_str().unwrap()).await.0, 410);
    let late = home.decides(&code, &before["id"], true).await.1;
    assert_eq!(late["done"], false, "that one is gone");
    let after = shown().await;
    assert_eq!(after["number"], second["number"]);

    // Not once the owner allowed it.
    assert_eq!(
        home.decides(&code, &after["id"], true).await.1["done"],
        true
    );
    assert_eq!(home.asks().await.0, 429);
    assert_eq!(home.hears(second["key"].as_str().unwrap()).await.0, 200);

    let code = home.begin();
    home.send("/step", &code).await;
    for status in [200, 200, 200, 403] {
        assert_eq!(home.asks().await.0, status, "three in all");
    }
}

#[tokio::test]
async fn whoever_hangs_up_is_remembered_too() {
    static LOOKS: AtomicUsize = AtomicUsize::new(0);
    let home = home().await;
    let code = home.begin();
    home.send("/step", &code).await;
    let me = home.server.address.ip();
    let mut door = Door::at(SocketAddr::new(me, 0), me, &[]).await.unwrap();
    door.look = |_, _| {
        LOOKS.fetch_add(1, Ordering::Relaxed);
        Box::pin(async {
            sleep(Duration::from_secs(1)).await;
            Whose::Other
        })
    };
    let asks = door.asking();
    tokio::spawn(door.serve(home.server.store.clone(), home.server.stop.clone()));
    let ask = || http().post(format!("{asks}/ask"));
    let left = ask().timeout(Duration::from_millis(500)).send().await;
    assert!(left.unwrap_err().is_timeout());
    assert_eq!(LOOKS.load(Ordering::Relaxed), 1, "it was asked about");
    assert_eq!(ask().send().await.unwrap().status(), 403);
    assert_eq!(LOOKS.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn nobody_can_bother_the_owner() {
    let home = home().await;
    let code = home.begin();
    home.send("/step", &code).await;
    // Whoever left is not shown any more, and a late answer does nothing.
    let (_, left) = home.asks().await;
    let shown = async || home.send("/step", &code).await.1["asks"].clone();
    let before = shown().await;
    // The time that really passes counts too.
    home.server.store.wait(90);
    assert_eq!(shown().await, before);
    home.server.store.wait(30);
    assert_eq!(shown().await, Value::Null);
    let late = home.decides(&code, &before["id"], true).await.1;
    assert_eq!(late["done"], false);
    let (_, asked) = home.asks().await;
    assert_ne!(asked["number"], left["number"]);
    let after = shown().await;
    assert_ne!(after["id"], before["id"]);
    // What the page showed before does not count for the one there now.
    let late = home.decides(&code, &before["id"], true).await.1;
    assert_eq!(
        (late["done"].as_bool(), shown().await),
        (Some(false), after.clone())
    );
    let refused = home.decides(&code, &after["id"], false).await.1;
    assert_eq!(refused["done"], true);
    assert_eq!(home.hears(asked["key"].as_str().unwrap()).await.0, 410);
    assert_eq!(home.asks().await.0, 403, "not again");

    // From three computers, for the next one.
    let ask = |last: u8, now: u64| {
        let computer = Computer {
            name: "one".into(),
            owner: "me".into(),
        };
        let from = [100, 64, 0, last].into();
        let store = &home.server.store;
        let asked = store.update(|s| s.ask_welcome(now, from, computer));
        asked.unwrap().map(drop)
    };
    let code = home.begin();
    home.send("/step", &code).await;
    let now = home.server.store.now();
    for (last, after) in [(1, 0), (2, 120), (3, 240)] {
        assert_eq!(ask(last, now + after), Ok(()));
    }
    assert_eq!(ask(4, now + 241), Err(state::NoAsk::Enough));
}

#[tokio::test]
async fn whoever_cannot_ask_does_not_keep_others_waiting() {
    static LOOKS: AtomicUsize = AtomicUsize::new(0);
    let home = home().await;
    let code = home.begin();
    home.send("/step", &code).await;
    let others: [(ask::Look, u16, &str); 2] = [
        (
            |_, _| {
                LOOKS.fetch_add(1, Ordering::Relaxed);
                Box::pin(async { Whose::Other })
            },
            403,
            "ohand invite",
        ),
        (
            |_, _| {
                LOOKS.fetch_add(1, Ordering::Relaxed);
                Box::pin(async { Whose::Unknown })
            },
            503,
            "Ask again",
        ),
    ];
    for (look, status, words) in others {
        LOOKS.store(0, Ordering::Relaxed);
        let me = home.server.address.ip();
        let mut door = Door::at(SocketAddr::new(me, 0), me, &[]).await.unwrap();
        door.look = look;
        let asks = door.asking();
        tokio::spawn(door.serve(home.server.store.clone(), home.server.stop.clone()));
        for _ in 0..5 {
            let asked = http().post(format!("{asks}/ask")).send().await.unwrap();
            assert_eq!(asked.status(), status);
            assert!(asked.text().await.unwrap().contains(words));
        }
        assert_eq!(LOOKS.load(Ordering::Relaxed), 1, "{status}");
    }
    assert_eq!(home.asks().await.0, 200, "one that can");
}

#[tokio::test]
async fn asking_is_not_for_browsers_or_other_devices() {
    let home = home().await;
    let code = home.begin();
    home.send("/step", &code).await;
    for origin in ["http://evil.example", &home.asks, "null"] {
        let asked = http().post(format!("{}/ask", home.asks));
        let asked = asked.header("Origin", origin).send().await.unwrap();
        assert_eq!(asked.status(), 403, "{origin}");
    }
    let rebound = http().post(format!("{}/ask", home.asks));
    let rebound = rebound.header("Host", "evil.example").send().await;
    assert_eq!(rebound.unwrap().status(), 403);
    // The page and the shortcut are not here, and asking is not there.
    for path in ["/step", "/invite", "/take"] {
        let other = http().post(format!("{}{path}", home.asks)).send().await;
        assert_eq!(other.unwrap().status(), 404, "{path}");
    }
    assert_eq!(home.send("/ask", &code).await.0, 404);

    let me = home.server.address.ip();
    let door = Door::at(SocketAddr::new(me, 0), me, &[]).await.unwrap();
    let asks = door.asking();
    tokio::spawn(door.serve(home.server.store.clone(), home.server.stop.clone()));
    // Really asks Tailscale, which may not be there. This computer itself may be a proxy.
    let asked = http().post(format!("{asks}/ask")).send().await.unwrap();
    assert!([403, 503].contains(&asked.status().as_u16()));
    assert_eq!(home.send("/step", &code).await.1["asks"], Value::Null);
}

// --- The terminal ---

/// Types lines, and may press the button on the iPhone.
struct Someone<'a> {
    home: &'a Home,
    lines: Mutex<mpsc::UnboundedReceiver<&'static str>>,
    said: std::sync::Mutex<String>,
    lines_said: std::sync::Mutex<Vec<Line>>,
    /// How opening the page ends, one after the other, and then it works.
    opens: std::sync::Mutex<VecDeque<NotOpen>>,
    /// The iPhone was told, but the page never says anything.
    is_silent: bool,
    copied: std::sync::Mutex<Option<String>>,
    has_clipboard: bool,
    during_copy: Option<fn(&Home)>,
    /// As from the setup.
    starts: bool,
}

impl<'a> Someone<'a> {
    fn new(home: &'a Home) -> (Self, mpsc::UnboundedSender<&'static str>) {
        let (types, lines) = mpsc::unbounded_channel();
        let someone = Self {
            home,
            lines: Mutex::new(lines),
            said: Default::default(),
            lines_said: Default::default(),
            opens: Default::default(),
            is_silent: false,
            copied: Default::default(),
            has_clipboard: true,
            during_copy: None,
            starts: false,
        };
        (someone, types)
    }

    fn said(&self) -> String {
        self.said.lock().unwrap().clone()
    }

    fn count(&self, line: Line) -> usize {
        let said = self.lines_said.lock().unwrap();
        said.iter().filter(|said| **said == line).count()
    }

    async fn hears(&self, line: Line) {
        let heard = async {
            while self.count(line) == 0 {
                sleep(Duration::from_millis(10)).await;
            }
        };
        let heard = tokio::time::timeout(Duration::from_secs(15), heard).await;
        assert!(heard.is_ok(), "no {line:?} in: {}", self.said());
    }

    /// The digits, as they are read aloud.
    fn code(&self) -> String {
        let said = self.said();
        let (_, after) = said.split_once("six digits there: ").unwrap();
        let digits = after.chars().take(16);
        digits.filter(char::is_ascii_digit).collect()
    }

    async fn is_invited(&self) -> Result<bool> {
        let invite = Invite {
            name: "Cloud".into(),
            rights: Rights::ALL,
            starts: self.starts,
        };
        let done = let_in_with(&self.home.server.store, invite, self).await;
        assert!(!self.home.is_taken(), "agents go on");
        done.map(|invitation| invitation.is_some())
    }
}

impl Owner for Someone<'_> {
    fn say(&self, words: &Said) {
        self.lines_said.lock().unwrap().push(words.line);
        self.show(&words.told_in(Language::English, "ohand"));
    }

    fn show(&self, text: &str) {
        let mut said = self.said.lock().unwrap();
        said.push_str(text);
        said.push('\n');
    }

    async fn line(&self) -> Option<String> {
        self.lines.lock().await.recv().await.map(Into::into)
    }

    async fn open(&self, url: &str) -> std::result::Result<(), NotOpen> {
        let key = url.strip_prefix(&format!("{}/#", self.home.page)).unwrap();
        assert!(key.len() > 6, "not the digits");
        let fails = self.opens.lock().unwrap().pop_front();
        if let Some(why) = fails {
            return Err(why);
        }
        if !self.is_silent {
            assert_eq!(self.home.send("/step", key).await.0, 200);
        }
        Ok(())
    }

    fn copy(&self, text: &str) -> bool {
        *self.copied.lock().unwrap() = Some(text.into());
        if let Some(change) = self.during_copy {
            change(self.home);
        }
        self.has_clipboard
    }
}

/// With words alone: nothing to see, and only Return on the computer.
#[tokio::test]
async fn pressing_return_opens_the_page_and_the_rest_comes_by_itself() {
    let home = home().await;
    let (someone, types) = Someone::new(&home);
    let on_the_iphone = async {
        someone.hears(Line::OtherWays).await;
        types.send("a").unwrap();
        someone.hears(Line::PageDigits).await;
        types.send("").unwrap();
        someone.hears(Line::IsOpen).await;
        let made = home.send("/invite", &someone.code()).await.1;
        someone.hears(Line::Invited).await;
        types.send("").unwrap();
        types.send("k").unwrap();
        wait_while!(someone.count(Line::Invited) < 3);
        assert_eq!(someone.count(Line::PressReturn), 1);
        for language in [Language::English, Language::Korean] {
            let line = Said::from(Line::Invited).told_in(language, "ohand");
            assert!(line.contains("wait") || line.contains("기다리세요"));
        }
        home.log_in(made["text"].as_str().unwrap()).await
    };
    let (done, login) = tokio::join!(someone.is_invited(), on_the_iphone);
    assert_eq!((done.unwrap(), login.0), (true, 200));
    let said = someone.said();
    assert!(
        said.contains("Your agent is connected. It runs on"),
        "{said}"
    );
    assert!(!said.contains('█') && !said.contains("http"), "{said}");
    assert_eq!(someone.count(Line::NotOpen), 0);
    let first = &someone.lines_said.lock().unwrap()[..5];
    let expected = [
        Line::MayBoth,
        Line::OthersWait,
        Line::MustReach,
        Line::PressReturn,
        Line::OtherWays,
    ];
    assert_eq!(first, expected);
}

#[tokio::test]
async fn the_text_can_be_copied_when_the_page_does_not_open() {
    let home = home().await;
    for has_clipboard in [true, false] {
        let (mut someone, types) = Someone::new(&home);
        let why = NotOpen::Because("the iPhone does not answer".into());
        someone.opens.lock().unwrap().push_back(why);
        someone.has_clipboard = has_clipboard;
        let owner = async {
            types.send("").unwrap();
            someone.hears(Line::NotOpen).await;
            assert!(someone.said().contains("The iPhone does not answer."));
            assert!(someone.copied.lock().unwrap().is_none(), "nobody asked");
            // Also when the keyboard is still on Korean.
            types.send(if has_clipboard { "ㅊ" } else { "C " }).unwrap();
            someone
                .hears(if has_clipboard {
                    Line::Copied
                } else {
                    Line::GiveText
                })
                .await;
            let text = someone.copied.lock().unwrap().clone().unwrap();
            assert_eq!(someone.said().contains(&text), !has_clipboard);
            types.send("").unwrap();
            types.send("c").unwrap();
            someone.hears(Line::OnlyOnce).await;
            assert_eq!(someone.count(Line::MadeHere), 1);
            assert_eq!(someone.count(Line::Invited), 0);
            assert_eq!(
                someone.said().matches(&text).count(),
                usize::from(!has_clipboard)
            );
            home.log_in(&text).await
        };
        let (done, login) = tokio::join!(someone.is_invited(), owner);
        assert_eq!((done.unwrap(), login.0), (true, 200));
    }
}

#[tokio::test]
async fn using_the_invitation_on_a_login_page_does_not_confirm_a_connection() {
    let home = home().await;
    let (someone, types) = Someone::new(&home);
    let login = async {
        types.send("a").unwrap();
        someone.hears(Line::PageDigits).await;
        let key = someone.code();
        types.send("c").unwrap();
        someone.hears(Line::Copied).await;
        let text = someone.copied.lock().unwrap().clone().unwrap();
        let (_, after) = text.split_once("pre-authorized_code=").unwrap();
        let code = after.lines().next().unwrap();
        let store = &home.server.store;
        let accepted = store
            .update(|s| s.accept(store.now(), code, Rights::ALL))
            .unwrap()
            .unwrap();
        (key, accepted.invitation)
    };
    let (done, (key, invitation)) = tokio::join!(someone.is_invited(), login);
    let page = home.send("/step", &key).await.1;
    assert_eq!(page["step"], "used");
    assert!(page["text"].is_null());
    let store = &home.server.store;
    let id = store
        .update(|s| {
            let (id, _) = s.connect(
                store.now(),
                "App".into(),
                "test".into(),
                Rights::ALL,
                "here".into(),
            );
            s.came(&id, home.server.address.ip(), Some(invitation));
            id
        })
        .unwrap();
    assert_eq!(home.send("/step", &key).await.1["step"], "connected");
    assert!(store.update(|s| s.disconnect(&id)).unwrap());
    assert_eq!(home.send("/step", &key).await.1["step"], "used");
    assert!(done.unwrap());
    assert_eq!(someone.count(Line::ConnectionUnconfirmed), 1);
    assert_eq!(someone.count(Line::AgentConnected), 0);
    assert_eq!(someone.count(Line::AgentConnectedFrom), 0);
}

#[tokio::test]
async fn using_an_invitation_ends_only_the_pause_it_started() {
    for taken in [false, true] {
        let home = home().await;
        let store = &home.server.store;
        if taken {
            store.update(|s| s.take()).unwrap();
        }
        let (someone, types) = Someone::new(&home);
        let owner = async {
            types.send("a").unwrap();
            someone.hears(Line::PageDigits).await;
            let key = someone.code();
            let made = home.send("/invite", &key).await.1;
            someone.hears(Line::Invited).await;
            assert!(home.is_taken());
            let text = made["text"].as_str().unwrap();
            let (_, after) = text.split_once("pre-authorized_code=").unwrap();
            let code = after.lines().next().unwrap();
            let accepted = store
                .update(|s| s.accept(store.now(), code, Rights::ALL))
                .unwrap()
                .unwrap();
            // An existing agent may resume before the new login finishes.
            assert_eq!(home.is_taken(), taken);
            assert_eq!(home.send("/step", &key).await.1["step"], "used");
            assert!(store.update(|s| s.give_up(&accepted.invitation)).unwrap());
            assert!(!store.read().unwrap().is_invited(&accepted.invitation));
            let page = home.send("/step", &key).await.1;
            assert_eq!(page["step"], "used");
            assert!(page["text"].is_null());
            assert!(!someone.said().contains(text));
        };
        let invite = Invite {
            name: "First".into(),
            rights: Rights::ALL,
            starts: true,
        };
        let round = let_in_with(store, invite, &someone);
        assert!(tokio::join!(round, owner).0.unwrap().is_some());
        assert_eq!(someone.count(Line::OthersWait), 1);
        assert_eq!(someone.count(Line::ConnectionUnconfirmed), 1);
        assert_eq!(someone.count(Line::YouHaveControl), usize::from(taken));
        assert_eq!(home.is_taken(), taken);
    }
}

#[tokio::test]
async fn an_unused_invitation_expires_without_offering_to_resume_other_agents() {
    for taken in [false, true] {
        let home = home().await;
        let store = &home.server.store;
        if taken {
            store.update(|s| s.take()).unwrap();
        }
        let (someone, types) = Someone::new(&home);
        let owner = async {
            types.send("a").unwrap();
            someone.hears(Line::PageDigits).await;
            let key = someone.code();
            assert_eq!(home.send("/invite", &key).await.0, 200);
            someone.hears(Line::Invited).await;
            assert!(home.is_taken());
            store.wait(INVITATION_LIFE);
            types.send("").unwrap();
            key
        };
        let invite = Invite {
            name: "First".into(),
            rights: Rights::ALL,
            starts: true,
        };
        let (done, key) = tokio::join!(let_in_with(store, invite, &someone), owner);
        assert!(done.unwrap().is_none());
        assert_eq!(home.is_taken(), taken);
        assert_eq!(store.read().unwrap().connections.len(), 1);
        let page = home.send("/step", &key).await.1;
        assert_eq!(page["step"], "over");
        assert!(page["text"].is_null());
        assert_eq!(someone.count(Line::NobodyCameIn), 1);
        assert_eq!(someone.count(Line::Invited), 1);
        assert_eq!(someone.count(Line::AgentsStillPaused), usize::from(taken));
        assert!(!someone.said().contains("pre-authorized_code="));
        let screen = result(home.server.call("iphone_screenshot", json!({}))).await;
        assert_eq!(images(&screen), usize::from(!taken));
        assert_eq!(someone.count(Line::YouHaveControl), 0);
        assert!(!someone.said().contains("ohand give"));
    }
}

#[tokio::test]
async fn replacing_an_invitation_keeps_other_agents_paused_until_the_new_one_ends() {
    for taken in [false, true] {
        let home = home().await;
        let store = &home.server.store;
        if taken {
            store.update(|s| s.take()).unwrap();
        }
        let check = async |blocked: bool| {
            let read = result(home.server.call("iphone_read_screen", json!({}))).await;
            assert_eq!(read["isError"] == true, blocked);
            let text = read["content"][0]["text"].as_str().unwrap();
            assert_eq!(text.contains("Pick"), !blocked);
        };
        check(taken).await;
        let first = home.begin();
        let old = store.read().unwrap().takes();
        assert_eq!(home.send("/invite", &first).await.1["step"], "invited");
        let next = home.begin();
        assert!(!store.update(|s| s.end_welcome_of(old)).unwrap());
        check(true).await;
        assert_eq!(home.send("/invite", &next).await.1["step"], "invited");
        check(true).await;
        store.wait(INVITATION_LIFE);
        store.update(|s| s.lapse(store.now())).unwrap();
        assert_eq!(home.step(), Step::Over);
        assert_eq!(home.is_taken(), taken);
        check(taken).await;
    }
}

#[tokio::test]
async fn a_forgotten_invitation_cannot_explain_why_agents_are_paused() {
    let home = home().await;
    let store = &home.server.store;
    store.update(|s| s.take()).unwrap();
    let (someone, types) = Someone::new(&home);
    let owner = async {
        types.send("c").unwrap();
        someone.hears(Line::Copied).await;
        store
            .update(|s| {
                s.lapse(u64::MAX);
                s.lapse(u64::MAX);
                assert!(s.welcomed().is_none());
            })
            .unwrap();
        types.send("").unwrap();
    };
    let invite = Invite {
        name: "First".into(),
        rights: Rights::ALL,
        starts: true,
    };
    let round = let_in_with(store, invite, &someone);
    assert!(tokio::join!(round, owner).0.unwrap().is_none());
    assert!(home.is_taken());
    assert_eq!(someone.count(Line::InviteUnknown), 1);
    assert_eq!(someone.count(Line::YouHaveControl), 0);
    assert_eq!(someone.count(Line::AgentsStillPaused), 0);
    assert!(!someone.said().contains("ohand give"));
}

#[tokio::test]
async fn an_early_skip_after_copy_repeats_only_the_current_instructions() {
    let home = home().await;
    let (someone, types) = Someone::new(&home);
    let owner = async {
        types.send("ㅊ").unwrap();
        someone.hears(Line::Copied).await;
        let before = home.server.store.read().unwrap().takes();
        types.send("k").unwrap();
        someone.hears(Line::MadeHere).await;
        types.send("c").unwrap();
        someone.hears(Line::OnlyOnce).await;
        assert_eq!(someone.count(Line::OtherWays), 1);
        assert_eq!(someone.count(Line::PressReturn), 1);
        assert_eq!(someone.count(Line::Copied), 1);
        assert_eq!(home.server.store.read().unwrap().takes(), before);
        let text = someone.copied.lock().unwrap().clone().unwrap();
        assert!(!someone.said().contains(&text));
        assert_eq!(home.log_in(&text).await.0, 200);
    };
    assert!(tokio::join!(someone.is_invited(), owner).0.unwrap());
}

#[tokio::test]
async fn a_new_take_does_not_prompt_the_old_terminal_to_give_control_back() {
    let home = home().await;
    let store = &home.server.store;
    let (someone, types) = Someone::new(&home);
    let owner = async {
        types.send("c").unwrap();
        someone.hears(Line::Copied).await;
        store.update(|s| s.take()).unwrap();
    };
    let invite = Invite {
        name: "First".into(),
        rights: Rights::ALL,
        starts: true,
    };
    let round = let_in_with(store, invite, &someone);
    assert!(tokio::join!(round, owner).0.unwrap().is_none());
    assert!(home.is_taken());
    assert_eq!(someone.count(Line::YouHaveControl), 0);
}

#[tokio::test]
async fn check_the_invitation_after_copy_and_before_repeating_it() {
    let home = home().await;
    for has_clipboard in [true, false] {
        let (mut someone, types) = Someone::new(&home);
        someone.has_clipboard = has_clipboard;
        someone.during_copy = Some(|home| home.server.store.wait(INVITATION_LIFE));
        types.send("c").unwrap();
        assert!(!someone.is_invited().await.unwrap());
        assert_eq!(someone.count(Line::DoNotPaste), 1);
        assert_eq!(
            someone.count(Line::Copied) + someone.count(Line::GiveText),
            0
        );
        assert!(!someone.said().contains("pre-authorized_code="));
    }

    let (someone, types) = Someone::new(&home);
    let owner = async {
        types.send("c").unwrap();
        someone.hears(Line::Copied).await;
        home.server.store.wait(INVITATION_LIFE);
        types.send("").unwrap();
    };
    assert!(!tokio::join!(someone.is_invited(), owner).0.unwrap());
    assert_eq!(someone.count(Line::MadeHere), 0);
    assert_eq!(someone.count(Line::NobodyCameIn), 1);
}

#[tokio::test]
async fn a_new_invitation_cannot_tell_us_what_happened_to_the_previous_one() {
    let home = home().await;
    let store = &home.server.store;
    let (someone, types) = Someone::new(&home);
    let owner = async {
        types.send("c").unwrap();
        someone.hears(Line::Copied).await;
        let text = someone.copied.lock().unwrap().clone().unwrap();
        let code = text
            .split_once("pre-authorized_code=")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap();
        let used = store
            .update(|s| s.accept(store.now(), code, Rights::ALL))
            .unwrap()
            .unwrap();
        let take = store.read().unwrap().takes();
        home.begin();
        assert!(store.read().unwrap().is_invited(&used.invitation));
        assert!(crate::serve::welcome::write(store, take).unwrap().is_none());
        assert_eq!(home.step(), Step::Waiting);
    };
    let invite = Invite {
        name: "First".into(),
        rights: Rights::ALL,
        starts: true,
    };
    let round = let_in_with(store, invite, &someone);
    assert!(tokio::join!(round, owner).0.unwrap().is_none());
    assert_eq!(someone.count(Line::NobodyCameIn), 0);
    assert_eq!(someone.count(Line::InviteUnknown), 1);
    assert_eq!(someone.count(Line::YouHaveControl), 0);
    assert_eq!(home.step(), Step::Waiting);
}

#[tokio::test]
async fn replacing_an_invitation_while_copying_does_not_offer_to_paste_it() {
    let home = home().await;
    let (mut someone, types) = Someone::new(&home);
    someone.during_copy = Some(|home| {
        home.begin();
    });
    types.send("c").unwrap();
    let invite = Invite {
        name: "First".into(),
        rights: Rights::ALL,
        starts: true,
    };
    let done = let_in_with(&home.server.store, invite, &someone).await;
    assert!(done.unwrap().is_none());
    assert_eq!(
        someone.count(Line::Copied) + someone.count(Line::GiveText),
        0
    );
    assert_eq!(someone.count(Line::DoNotPaste), 1);
    assert_eq!(someone.count(Line::YouHaveControl), 0);
    assert_eq!(home.step(), Step::Waiting);
}

#[tokio::test]
async fn copying_here_ends_the_wait_for_the_page() {
    let home = home().await;
    let (mut someone, types) = Someone::new(&home);
    someone.is_silent = true;
    let owner = async {
        types.send("").unwrap();
        someone.hears(Line::Opening).await;
        sleep(Duration::from_millis(250)).await;
        types.send("c").unwrap();
        someone.hears(Line::Copied).await;
        sleep(Duration::from_secs(8)).await;
        types.send("").unwrap();
        someone.hears(Line::MadeHere).await;
        assert_eq!(
            someone.count(Line::NotOpen) + someone.count(Line::PageUnconfirmed),
            0
        );
        let text = someone.copied.lock().unwrap().clone().unwrap();
        assert_eq!(home.log_in(&text).await.0, 200);
    };
    assert!(tokio::join!(someone.is_invited(), owner).0.unwrap());
}

/// The owner hears it before there is anything to paste.
#[tokio::test]
async fn only_the_setup_lets_the_agent_start_at_once_and_says_so_before() {
    const TASK: &str = "press 7";
    let home = home().await;
    for starts in [true, false] {
        let (mut someone, types) = Someone::new(&home);
        someone.starts = starts;
        let owner = async {
            someone.hears(Line::OtherWays).await;
            assert_eq!(someone.count(Line::WillTry), usize::from(starts));
            assert_eq!(someone.count(Line::TrySeven), 0);
            assert_eq!(someone.said().contains("only at zero"), starts);
            let korean = Said::from(Line::WillTry).told_in(Language::Korean, "ohand");
            assert!(korean.contains("0일 때만"));
            let page = http().get(&home.page).send().await.unwrap();
            let page = page.text().await.unwrap();
            // Before the button, and next to the text.
            assert_eq!(
                page.matches("After you paste").count(),
                if starts { 2 } else { 0 }
            );
            assert_eq!(page.contains("Ask what Calculator shows"), starts);
            assert_eq!(page.contains("only at zero"), starts);
            let korean = http().get(&home.page).header("Accept-Language", "ko");
            let korean = korean.send().await.unwrap().text().await.unwrap();
            assert_eq!(korean.contains("0일 때만"), starts);
            types.send("c").unwrap();
            someone.hears(Line::Copied).await;
            let text = someone.copied.lock().unwrap().clone().unwrap();
            assert_eq!(text.contains(TASK), starts, "{text}");
            assert_eq!(text.contains("Only once"), starts);
            if starts {
                let task = text.split_once("Only once").unwrap().1;
                assert!(task.contains("already shows 7"));
                assert!(task.contains("iphone_tap only if the display is zero, All Clear"));
                assert!(task.contains("Do not clear or retry"));
            }
            home.log_in(&text).await
        };
        let (done, login) = tokio::join!(someone.is_invited(), owner);
        assert_eq!((done.unwrap(), login.0), (true, 200));
    }

    for rights in [
        Rights {
            read: true,
            control: false,
        },
        Rights {
            read: false,
            control: true,
        },
    ] {
        let store = &home.server.store;
        let begun = handover::take_to_invite(store, "one", "Cloud".into(), rights, true).unwrap();
        let made = home.send("/invite", &begun.keys.code).await.1;
        assert!(!made["text"].as_str().unwrap().contains(TASK));
    }
    let text = crate::serve::invite::invite(&home.server.store, "Cloud", Rights::ALL);
    assert!(!text.unwrap().text.contains(TASK));
}

#[tokio::test]
async fn skipping_the_wait_leaves_the_agent_and_the_iphone_alone() {
    use crate::cli::{
        setup::end::{FirstUse, Home as _, Real},
        terminal::Terminal,
    };
    let server = start(Fake::default()).await;
    let store = &server.store;
    store
        .update(|s| s.came(&server.id, server.address.ip(), Some("one".into())))
        .unwrap();
    let open = json!({"app": "com.apple.calculator", "show": false});
    assert_eq!(server.outcome("iphone_open_app", open).await.0, "sent");
    log_ends_with(store, "iphone_open_app", "sent").await;
    let before = store.read().unwrap();
    let actions = server.phone.actions();
    let (types, lines) = mpsc::unbounded_channel();
    let (says, mut heard) = mpsc::unbounded_channel();
    let terminal = Terminal::pretend(true, Language::Korean, lines, move |text| {
        says.send(text.to_owned()).unwrap();
    });
    let home = Real::new(store.dir(), &terminal).unwrap();
    let owner = async {
        assert!(heard.recv().await.unwrap().contains("k를 넣고 Return"));
        // The same mark the server sets before sending an input.
        assert!(store.input_begins());
        types.send("ㅏ".into()).unwrap();
        assert!(heard.recv().await.unwrap().contains("계속 기다립니다"));
        assert!(handover::may_be_held(store.dir()));
        store.input_ended();
        types.send("ㅏ".into()).unwrap();
    };
    let both = async { tokio::join!(home.first_use("one", true), owner) };
    let (end, ()) = timeout(Duration::from_secs(10), both).await.unwrap();
    assert_eq!(end, FirstUse::Skipped);
    assert_eq!(server.phone.actions(), actions);
    assert_eq!(store.read().unwrap(), before);
    // A later tap still works. Setup did not need it to leave the wait.
    assert_eq!(server.tap().await.0, "sent");
}

#[tokio::test]
async fn opens_by_itself_once_the_iphone_is_unlocked() {
    let home = home().await;
    let (someone, types) = Someone::new(&home);
    let locked = [NotOpen::Locked, NotOpen::Locked];
    someone.opens.lock().unwrap().extend(locked);
    let owner = async {
        types.send("").unwrap();
        someone.hears(Line::IsOpen).await;
        assert_eq!(someone.count(Line::PageLocked), 1, "not again and again");
        handover::give(&home.server.store).unwrap();
    };
    let (done, ()) = tokio::join!(someone.is_invited(), owner);
    assert!(!done.unwrap());
}

#[tokio::test]
async fn shows_only_what_was_asked_for() {
    let home = home().await;
    let (mut someone, types) = Someone::new(&home);
    // Told, but the page never says anything.
    someone.is_silent = true;
    let owner = async {
        someone.hears(Line::OtherWays).await;
        assert!(!someone.said().contains("my-mac"));
        types.send("a").unwrap();
        someone.hears(Line::PageDigits).await;
        assert!(someone.said().contains("open my-mac:"));
        assert_eq!(home.send("/step", &someone.code()).await.0, 200);
        types.send("s").unwrap();
        someone.hears(Line::Spelled).await;
        assert!(someone.said().contains("m, y, hyphen, m, a, c, colon, "));
        types.send("q").unwrap();
        someone.hears(Line::QrBelow).await;
        types.send("ㅗ").unwrap();
        someone.hears(Line::MoreWays).await;
        types.send("x").unwrap();
        wait_while!(someone.count(Line::OtherWays) < 2);
        assert!(someone.said().contains('█'));
        // Someone else ends it.
        handover::give(&home.server.store).unwrap();
    };
    let (done, ()) = tokio::join!(someone.is_invited(), owner);
    assert!(!done.unwrap());
    assert_eq!(someone.count(Line::NobodyCameIn), 1);
}

#[tokio::test]
async fn says_when_the_iphone_did_not_load_the_page() {
    let home = home().await;
    let (mut someone, types) = Someone::new(&home);
    someone.is_silent = true;
    let owner = async {
        types.send("").unwrap();
        someone.hears(Line::PageUnconfirmed).await;
        assert_eq!(someone.count(Line::NotOpen), 0);
        handover::give(&home.server.store).unwrap();
    };
    let (done, ()) = tokio::join!(someone.is_invited(), owner);
    assert!(!done.unwrap());
}

#[tokio::test]
async fn the_terminal_says_why_it_is_over() {
    let mut home = home().await;
    {
        let (someone, types) = Someone::new(&home);
        let guesses = async {
            types.send("a").unwrap();
            someone.hears(Line::PageDigits).await;
            let wrong = if someone.code() == "123456" {
                "654321"
            } else {
                "123456"
            };
            for _ in 0..5 {
                home.send("/step", wrong).await;
            }
        };
        assert!(!tokio::join!(someone.is_invited(), guesses).0.unwrap());
        assert_eq!(someone.count(Line::GuessedOut), 1);
    }
    // The server ends meanwhile.
    let serving = home.serving.take();
    let (someone, _types) = Someone::new(&home);
    let ends = async {
        someone.hears(Line::OtherWays).await;
        drop(serving);
    };
    assert!(!tokio::join!(someone.is_invited(), ends).0.unwrap());
    assert_eq!(someone.count(Line::ServerEnded), 1);
    assert_eq!(someone.count(Line::YouHaveControl), 0);
    assert_eq!(home.step(), Step::Over);
}

/// The owner need not look at the iPhone to know who asks.
#[tokio::test]
async fn the_terminal_says_which_computer_asks() {
    let home = home().await;
    let (someone, types) = Someone::new(&home);
    let on_the_iphone = async {
        types.send("a").unwrap();
        someone.hears(Line::PageDigits).await;
        let code = someone.code();
        home.send("/step", &code).await;
        someone.hears(Line::IsOpen).await;
        let (_, first) = home.asks().await;
        someone.hears(Line::AsksWith).await;
        let number = first["number"].as_str().unwrap();
        let said = format!("Its number is {}, {}.", &number[..1], &number[1..]);
        assert!(someone.said().contains("is called laptop."));
        assert!(someone.said().contains(&said), "{}", someone.said());
        types.send("").unwrap();
        wait_while!(someone.count(Line::Asks) < 2);
        // Whoever asked went away, and asks again.
        home.server.store.wait(121);
        someone.hears(Line::AsksNoMore).await;
        let (_, asked) = home.asks().await;
        wait_while!(someone.count(Line::Asks) < 3);
        let shown = home.send("/step", &code).await.1;
        let id = &shown["asks"]["id"];
        let waits = home.hears(asked["key"].as_str().unwrap());
        let (text, _) = tokio::join!(waits, home.decides(&code, id, true));
        someone.hears(Line::Allowed).await;
        assert_eq!(home.log_in(&text.1).await.0, 200);
    };
    let (invited, ()) = tokio::join!(someone.is_invited(), on_the_iphone);
    assert!(invited.unwrap());
    assert_eq!(someone.count(Line::AsksNoMore), 1);
    assert_eq!(someone.count(Line::Invited), 0);
}

/// As with Ctrl-C, while the agent from before did not stop yet.
#[tokio::test]
async fn says_when_it_is_not_known_whether_the_agent_stopped() {
    let home = home().await;
    // Its lock stays, but it does not answer.
    home.server.stop.cancel();
    sleep(Duration::from_millis(300)).await;
    let (someone, _types) = Someone::new(&home);
    tokio::select! {
        _ = someone.is_invited() => panic!("it goes on"),
        () = sleep(Duration::from_millis(500)) => {}
    }
    assert!(!home.is_taken());
    let said = someone.said();
    assert!(said.contains("not known whether"), "{said}");
}

/// As with Ctrl-C.
#[tokio::test]
async fn stopping_the_command_ends_the_invitation() {
    let home = home().await;
    let rules = crate::cli::rules::Rules::in_folder(home.server.store.dir().into());
    let (someone, types) = Someone::new(&home);
    let going = someone.is_invited();
    let text = tokio::select! {
        _ = going => panic!("it goes on"),
        text = async {
            someone.hears(Line::OtherWays).await;
            // The optional screen and tap checks use the same command gate.
            assert_eq!(rules.arrive().unwrap_err().code, "taken_over");
            types.send("a").unwrap();
            someone.hears(Line::PageDigits).await;
            let made = home.send("/invite", &someone.code()).await.1;
            made["text"].as_str().unwrap().to_owned()
        } => text,
    };
    assert_eq!((home.step(), home.is_taken()), (Step::Over, false));
    assert!(rules.arrive().is_ok());
    assert!(!someone.said().contains("not known"), "{}", someone.said());
    assert_eq!(home.log_in(&text).await.0, 400);
}
