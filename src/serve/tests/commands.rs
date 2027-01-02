//! The commands of this computer while the server runs.

use super::*;
use crate::{
    app_link::{self, Allowed},
    cli::{
        answer::{Answer as Told, Ending, Go, Key, Move as Step, Press, Request, Wait, Way},
        devices::Found,
        history, keeper, links, notes, own, revealed,
        saved::{self, Address},
        session::Session,
        setup::words::Language,
        skill,
        wire::{self, FromKeeper, Listener, ToKeeper},
    },
    elements::{Named, Part},
    serve::commands,
    vault::{OnePassword, Vault},
};

/// A server with the socket for commands.
pub(super) struct Both {
    pub(super) server: Server,
    pub(super) desk: Desk,
    pub(super) address: Address,
    pub(super) dir: std::path::PathBuf,
    answering: tokio::task::JoinHandle<()>,
}

impl Drop for Both {
    fn drop(&mut self) {
        self.answering.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(super) fn folder() -> std::path::PathBuf {
    // The path of a socket has to be short.
    let name = uuid::Uuid::new_v4().simple().to_string();
    let dir = std::env::temp_dir().join(format!("ohc-{}", &name[..8]));
    saved::secure(&dir).unwrap();
    dir
}

pub(super) fn address(dir: &std::path::Path) -> Address {
    let pairing = dir.join("pairing.plist");
    if !pairing.exists() {
        saved::write_new(&pairing, b"").unwrap();
    }
    Address::new("100.64.0.0".parse().unwrap(), 1, &pairing).unwrap()
}

pub(super) async fn both(phone: Fake) -> Both {
    both_with(phone, |_| {}).await
}

async fn both_with(phone: Fake, before: impl FnOnce(&Store)) -> Both {
    both_in(folder(), phone, before).await
}

async fn both_in(dir: std::path::PathBuf, phone: Fake, before: impl FnOnce(&Store)) -> Both {
    both_limited(dir, phone, quick(), before).await
}

async fn both_limited(
    dir: std::path::PathBuf,
    phone: Fake,
    limits: Limits,
    before: impl FnOnce(&Store),
) -> Both {
    both_having(dir, phone, limits, before, Arc::new(OnePassword)).await
}

pub(super) async fn both_having(
    dir: std::path::PathBuf,
    phone: Fake,
    limits: Limits,
    before: impl FnOnce(&Store),
    vault: Arc<dyn Vault>,
) -> Both {
    let store = Store::open(&dir).unwrap();
    before(&store);
    let (used, access) = (phone.clone(), Arc::new(store.clone()));
    let address = address(&dir);
    let home = Some((dir.clone(), address.clone()));
    let desk = Desk::open_with(move || used, access, limits, home, vault).unwrap();
    let server = start_at(
        phone,
        tailnet::allow,
        store,
        desk.clone(),
        Some(address.clone()),
    )
    .await;
    let listener = Listener::open(&dir).unwrap();
    let answering = {
        let (desk, dir, address) = (desk.clone(), dir.clone(), address.clone());
        let (feed, stop) = (server.feed.clone(), server.stop.clone());
        let serving = async move {
            commands::serve(listener, desk, feed, &dir, address, stop).await;
        };
        tokio::spawn(serving)
    };
    Both {
        server,
        desk,
        address,
        dir,
        answering,
    }
}

impl Both {
    pub(super) async fn ask(&self, request: Request) -> Told {
        keeper::ask(&self.dir, &self.address, &request, &|_| {}, &|| {})
            .await
            .unwrap()
    }

    /// The answer to one message as it is.
    async fn hears(&self, message: &ToKeeper) -> FromKeeper {
        let mut client = wire::connect(&self.dir).await.unwrap();
        wire::send(&mut client, message, &[]).await.unwrap();
        wire::receive(&mut client).await.unwrap().0
    }

    pub(super) fn logged(&self) -> Vec<(String, String, String)> {
        let log = journal::read(&self.server.store, 100).unwrap();
        let entry = |e: journal::Entry| (e.app, e.action, e.result);
        log.into_iter().map(entry).collect()
    }
}

fn home() -> Request {
    Request::Go {
        to: Go::Home,
        show: false,
    }
}

fn lock() -> Request {
    Request::Key {
        key: Key::Lock,
        capture: None,
        show: false,
    }
}

fn tap() -> Request {
    Request::Tap {
        x: 0.5,
        y: 0.5,
        press: Press::Once,
        wait: Wait::Sent,
        capture: None,
        show: false,
    }
}

fn long_text() -> Request {
    Request::Type {
        text: "a".repeat(900),
        keyboard: Some(crate::cli::answer::Keyboard::English),
        keep_words: false,
        multiline: false,
        paste: false,
        capture: None,
        show: false,
    }
}

fn waits(seconds: f64, count: usize) -> Request {
    Request::Batch {
        read: false,
        steps: vec![Step::Wait { seconds }; count],
        capture: None,
        show: false,
    }
}

fn home_and_wait() -> Request {
    Request::Batch {
        read: false,
        steps: vec![Step::Go { to: Go::Home }, Step::Wait { seconds: 60.0 }],
        capture: None,
        show: false,
    }
}

fn code(answer: &Told) -> &str {
    answer.reason.as_ref().map_or("", |why| &why.code)
}

fn log(app: &str, action: &str, result: &str) -> (String, String, String) {
    (app.into(), action.into(), result.into())
}

#[tokio::test]
async fn commands_and_agents_share_one_connection_and_one_queue() {
    let both = both(Fake::default()).await;
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    assert_eq!(both.ask(tap()).await.outcome, Ending::Sent);
    assert_eq!(both.server.tap().await, ("sent".into(), false));
    assert_eq!(both.server.phone.connections(), 1);
    let logged = both.logged();
    assert!(logged.contains(&log("commands", "screen", "ok")));
    assert!(logged.contains(&log("commands", "tap", "sent")));
    let events = both.desk.live().events();
    let taps: Vec<_> = events.iter().filter(|e| e.kind == "input.tap").collect();
    let who: Vec<_> = taps.iter().map(|e| e.agent.as_deref().unwrap()).collect();
    assert_eq!(who, ["commands", "Test"]);
    assert!(taps.iter().all(|e| e.state == Some("sent")));

    // Together, one waits for the other.
    let (first, second) = tokio::join!(
        result(both.server.call("iphone_open_app", open_app())),
        both.ask(home()),
    );
    assert_eq!(first["structuredContent"]["outcome"], "sent", "{first}");
    assert_eq!(second.outcome, Ending::Sent, "{second:?}");
    let found = keeper::check(&both.dir, &both.address).await.unwrap();
    assert!(found.unwrap().connected);
}

#[tokio::test]
async fn what_is_off_limits_counts_for_agents_and_commands() {
    use crate::cli::zones::{Area, Zone, Zones};
    let both = both(Fake::default()).await;
    both.server.phone.show(app_in_front(APP));
    assert_eq!(both.server.tap().await, ("sent".into(), false));
    let touched = both.server.phone.actions().len();
    // Also while the connection is there already.
    let middle = Zone {
        app: APP.into(),
        area: Area {
            left: 0.4,
            top: 0.2,
            right: 0.6,
            bottom: 0.6,
            is_off_limits: true,
        },
    };
    Zones::change(&both.dir, |zones| zones.add(&both.address, "buy", middle)).unwrap();
    assert_eq!(both.server.tap().await.0, "not_sent");
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let refused = both.ask(tap()).await;
    assert_eq!(
        (refused.outcome, code(&refused)),
        (Ending::NotSent, "off_limits")
    );
    assert_eq!(both.server.phone.actions().len(), touched);
}

#[tokio::test]
async fn choices_skip_excluded_points_and_pick_checks_new_zones() {
    use crate::cli::zones::{Area, Zone, Zones};
    let both = both(recipes("Recipes")).await;
    let request = Request::Choices {
        goal: "secret".into(),
    };
    let first = both.ask(request.clone()).await.list.unwrap();
    assert_eq!(first.items[0].name, "Secret plan");
    let middle = Zone {
        app: APP.into(),
        area: Area {
            left: 0.4,
            top: 0.4,
            right: 0.6,
            bottom: 0.6,
            is_off_limits: true,
        },
    };
    Zones::change(&both.dir, |zones| {
        zones.add(&both.address, "middle", middle)
    })
    .unwrap();
    let pick = Request::Pick {
        screen: first.screen,
        number: 1,
        press: Press::Once,
        look: true,
        goal: None,
    };
    let refused = both.ask(pick).await;
    assert_eq!(
        (refused.outcome, code(&refused)),
        (Ending::NotSent, "off_limits")
    );
    let listed = both.ask(request).await;
    let text = crate::cli::describe(&listed);
    let agent = choices(&both.server, "secret").await;
    let agent = agent["content"][0]["text"].as_str().unwrap();
    for shown in [text.as_str(), agent] {
        assert!(shown.contains("\n1 \"Recipes\"\n"), "{shown}");
        assert!(!shown.contains("Secret plan"), "{shown}");
    }
    both.server.assert_untouched();
}

#[tokio::test]
async fn stale_scroll_and_text_return_only_the_requested_choices() {
    use crate::cli::zones::{Area, Zone, Zones};
    for (tool, mut order) in [
        ("iphone_scroll", json!({"direction": "down"})),
        ("iphone_enter_text", json!({"text": "hello"})),
    ] {
        let both = both(recipes("Before")).await;
        let server = &both.server;
        let screen = read_now(server).await;
        let excluded = Zone {
            app: APP.into(),
            area: Area {
                left: 0.4,
                top: 0.4,
                right: 0.6,
                bottom: 0.6,
                is_off_limits: true,
            },
        };
        Zones::change(&both.dir, |zones| {
            zones.add(&both.address, "middle", excluded)
        })
        .unwrap();
        let mut next = recipes_tree("Back");
        next.has_ids = true;
        next.elements[1].name = Some("Recipes".into());
        next.elements.push(RawElement {
            name: Some("Private banner".into()),
            frame: Some([10.0, 10.0, 100.0, 30.0]),
            traits: Some(1),
            ..RawElement::default()
        });
        server.phone.shows(next);
        order["screen"] = screen.clone().into();
        order["answer"] = "choices".into();
        order["goal"] = "recipes".into();
        let refused = result(server.call(tool, order)).await;
        assert_eq!(
            refused["structuredContent"]["outcome"], "not_sent",
            "{refused}"
        );
        server.assert_untouched();
        let detail = refused["structuredContent"]["detail"].as_str().unwrap();
        assert!(
            detail.contains("\n1 \"Recipes\"\n2 \"Back\"\n0 none of these"),
            "{tool}: {detail}"
        );
        for hidden in ["Secret plan", "Private banner"] {
            assert!(!refused.to_string().contains(hidden), "{tool}: {refused}");
        }
        assert_eq!(images(&refused), 0);
        let fresh = screen_in(&refused);
        assert_ne!(screen, fresh);
        let pick = json!({"screen": fresh, "pick": 1, "answer": "nothing"});
        let sent = result(server.call("iphone_tap", pick)).await;
        assert_eq!(sent["structuredContent"]["outcome"], "sent", "{sent}");
    }
}

#[tokio::test]
async fn what_is_off_limits_counts_in_conditions_and_repeats() {
    use crate::cli::zones::{Area, Zone, Zones};
    let zone = |both: &Both| {
        let area = Area {
            left: 0.4,
            top: 0.4,
            right: 0.6,
            bottom: 0.6,
            is_off_limits: true,
        };
        let zone = Zone {
            app: APP.into(),
            area,
        };
        Zones::change(&both.dir, |zones| zones.add(&both.address, "buy", zone)).unwrap();
    };
    let named = || json!({ "action": "tap", "name": "Secret plan" });
    let point = || json!({ "action": "tap", "x": 0.5, "y": 0.5 });
    let pair = json!([point(), { "action": "tap", "x": 0.1, "y": 0.9 }]);
    let both = both(keypad()).await;
    zone(&both);
    let wait = || json!({ "action": "wait_for_name", "name": "Secret plan" });
    for steps in [
        json!([wait(), named()]),
        json!([wait(), point()]),
        json!([{ "action": "if_name", "name": "Secret plan", "then": [named()] }]),
        json!([{ "action": "if_name", "name": "Secret plan", "then": pair }]),
        json!([{ "action": "if_name", "name": "Nowhere", "else": [point()] }]),
        json!([{ "action": "repeat_until_name", "name": "Nowhere", "steps": [named()] }]),
    ] {
        let answer = both.server.batch(steps).await;
        let report = &answer["structuredContent"];
        assert_eq!(report["outcome"], "not_sent", "{answer}");
        assert_eq!(report["stopped"]["step"], 2, "{answer}");
        let why = report["stopped"]["reason"].as_str().unwrap();
        assert!(why.contains("keeps out of"), "{why}");
    }
    assert_eq!(both.server.phone.actions(), [""; 0]);

    // Also from the next round on.
    let both = self::both(keypad()).await;
    let until = json!({
        "action": "repeat_until_name", "name": "Nowhere", "steps": [named()], "times": 10
    });
    let taps = || {
        let actions = both.server.phone.actions();
        actions.iter().filter(|a| a.starts_with("up")).count()
    };
    let (answer, ()) = tokio::join!(both.server.batch(json!([until])), async {
        wait_while!(taps() < 2);
        zone(&both);
    });
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "partly_sent", "{answer}");
    assert_eq!(report["stopped"]["step"], 2, "{answer}");
    let why = report["stopped"]["reason"].as_str().unwrap();
    assert!(why.contains("keeps out of"), "{why}");
    assert!(taps() < 10);
}

#[tokio::test]
async fn an_input_of_one_makes_the_picture_of_the_other_old() {
    let both = both(Fake::default()).await;
    let capture = both.server.look().await;
    assert_eq!(both.ask(home()).await.outcome, Ending::Sent);
    let actions = both.server.phone.actions().len();
    let tap_there = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    let refused = both.server.outcome("iphone_tap", tap_there).await;
    assert_eq!(refused, ("not_sent".into(), true));

    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let opened = both.server.outcome("iphone_open_app", open_app()).await;
    assert_eq!(opened, ("sent".into(), false));
    let refused = both.ask(tap()).await;
    assert_eq!(
        (refused.outcome, code(&refused)),
        (Ending::NotSent, "no_capture")
    );
    assert_eq!(both.server.phone.actions().len(), actions + 1);
}

fn read(json: bool, ids: bool) -> Request {
    Request::Read {
        json,
        ids,
        part: Part::All,
    }
}

fn part(part: Part) -> Request {
    Request::Read {
        json: false,
        ids: false,
        part,
    }
}

fn named(name: &str, screen: Option<&str>) -> Request {
    Request::TapNamed {
        named: Named {
            name: name.into(),
            kind: None,
            number: None,
            screen: screen.map(Into::into),
        },
        press: Press::Once,
        wait: Wait::Seen,
        show: false,
    }
}

/// The number in a text of a screen.
fn number(text: &str) -> String {
    let screen = text.split("screen ").nth(1).unwrap();
    screen.split_whitespace().next().unwrap().into()
}

/// What a person or a program gets, without what is different each time.
fn told(mut answer: Told) -> String {
    let list = answer.list.take().map(|list| list.text("", ""));
    let text = answer.text.take().or(list).unwrap_or_default();
    answer.input = None;
    answer.timing.clear();
    answer.calls.clear();
    let mut told = serde_json::to_string(&answer).unwrap();
    if let Ok(mut tree) = serde_json::from_str::<Value>(&text) {
        for changing in ["screen_id", "captured_at", "took_ms"] {
            tree[changing].take();
        }
        told += &tree.to_string();
    } else {
        told += &text;
    }
    let numbers: Vec<_> = told
        .contains("screen ")
        .then(|| number(&told))
        .into_iter()
        .collect();
    for number in numbers {
        told = told.replace(&number, "NUMBER");
    }
    told
}

/// Reading and tapping by name, with and without the server.
#[tokio::test]
async fn a_command_gets_the_same_answer_through_the_server() {
    let secret = || {
        let mut tree = keypad_tree();
        tree.elements.push(RawElement {
            name: Some("Password".into()),
            value: Some("hunter2".into()),
            frame: Some([20.0, 700.0, 350.0, 40.0]),
            traits: Some(1 << 24),
            ..RawElement::default()
        });
        tree
    };
    let gap = || RawTree {
        has_gaps: true,
        ..secret()
    };
    let covered = || RawTree {
        app_name: Some(" ".into()),
        ..secret()
    };
    let app = || app_in_front(APP);
    let states = [
        (app(), secret(), true),
        (app(), gap(), false),
        (app(), covered(), false),
        (app_in_front(VAULT), secret(), false),
        (Front::Hidden, secret(), false),
        (Front::Locked, secret(), false),
    ];
    // Let join_all collect the futures without first putting all six on the stack.
    let cases = states.into_iter();
    let compared = cases.map(|(front, tree, is_tapped)| async move {
        let phones = [Fake::default(), Fake::default()];
        for phone in &phones {
            phone.shows(tree.clone());
            phone.show(front.clone());
        }
        let [through, alone] = phones;
        let both = both(through).await;
        let dir = folder();
        let _store = Store::open(&dir).unwrap();
        let rules = crate::cli::rules::Rules::in_folder(dir.clone());
        let mut session = Session::start(alone.clone(), quick(), rules);
        for request in [
            read(false, false),
            read(false, true),
            read(true, false),
            read(true, true),
            part(Part::Outline),
            part(Part::Section("start".into())),
            part(Part::Section("no such one".into())),
            Request::Choices {
                goal: "plan".into(),
            },
            named("Secret plan", None),
            named("Secret plan", Some("1-1")),
            named("7", None),
            named("Nothing", None),
            Request::Check { json: false },
            Request::Check { json: true },
        ] {
            let with = told(both.ask(request.clone()).await);
            let without = told(session.handle(&request, &|_| {}).await);
            assert_eq!(with, without, "{front:?}");
            assert!(!with.contains("hunter2"), "{with}");
            if matches!(request, Request::Check { .. }) {
                // Never a name from the screen.
                assert!(!with.contains("Secret plan"), "{with}");
            }
            let is_whole = matches!(
                request,
                Request::Read {
                    part: Part::All,
                    ..
                }
            );
            if is_tapped && is_whole {
                assert!(with.contains("Secret plan") && with.contains("withheld"));
            }
        }
        if is_tapped {
            // The number of a list, and the next list.
            let choices = Request::Choices {
                goal: "plan".into(),
            };
            let pick = |list: Told| Request::Pick {
                screen: list.list.unwrap().screen,
                number: 1,
                press: Press::Once,
                look: true,
                goal: None,
            };
            let with = pick(both.ask(choices.clone()).await);
            let with = both.ask(with).await;
            let without = pick(session.handle(&choices, &|_| {}).await);
            let without = session.handle(&without, &|_| {}).await;
            assert_eq!(with.outcome, Ending::Sent, "{with:?}");
            assert!(with.list.is_some());
            assert_eq!(told(with), told(without));
            // Another screen since then.
            let from = [
                both.ask(read(false, false)).await,
                session.handle(&read(false, false), &|_| {}).await,
            ];
            let from = from.map(|answer| number(&answer.text.unwrap()));
            for phone in [&both.server.phone, &alone] {
                let mut other = tree.clone();
                other.elements[0].name = Some("8".into());
                phone.shows(other);
            }
            let with = both.ask(named("Secret plan", Some(&from[0]))).await;
            let without = named("Secret plan", Some(&from[1]));
            let without = session.handle(&without, &|_| {}).await;
            assert_eq!(code(&with), "screen_changed");
            let said = crate::cli::describe(&with);
            let next = "from the screen below, with its number in --screen.\nThe screen now: ";
            assert!(said.contains(next), "{said}");
            assert_eq!(told(with), told(without));
            let with = pick(both.ask(choices.clone()).await);
            let without = pick(session.handle(&choices, &|_| {}).await);
            for phone in [&both.server.phone, &alone] {
                phone.shows(tree.clone());
            }
            let with = both.ask(with).await;
            let without = session.handle(&without, &|_| {}).await;
            assert_eq!(code(&with), "screen_changed");
            let said = crate::cli::describe(&with);
            let next = "Next: Choose again from the list below, with its screen and number.\n(text";
            assert!(said.contains(next), "{said}");
            assert_eq!(told(with), told(without));
        }
        for phone in [&both.server.phone, &alone] {
            assert_eq!(phone.actions().is_empty(), !is_tapped, "{front:?}");
        }
        assert_eq!(both.server.phone.actions(), alone.actions());
        session.close().await;
        std::fs::remove_dir_all(&dir).unwrap();
    });
    futures_util::future::join_all(compared).await;
}

#[tokio::test]
async fn nobody_taps_on_a_screen_that_only_someone_else_was_shown() {
    let both = both(keypad()).await;
    let ours = number(&both.ask(read(false, false)).await.text.unwrap());
    let theirs = read_now(&both.server).await;
    let tap = |screen: &str| json!({ "name": "Secret plan", "screen": screen, "show": false });
    let refused = result(both.server.call("iphone_tap", tap(&ours))).await;
    assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
    assert!(refused.to_string().contains("last 8"), "{refused}");
    let refused = both.ask(named("Secret plan", Some(&theirs))).await;
    assert_eq!(code(&refused), "old_screen");
    // Nor another agent.
    let store = &both.server.store;
    let (_, other) = connect(store, Rights::ALL, &both.server.site.resource());
    let refused = both
        .server
        .call_as(Some(&other.access), "iphone_tap", tap(&theirs));
    let refused = result(refused).await;
    assert!(refused.to_string().contains("last 8"), "{refused}");
    assert!(both.server.phone.actions().is_empty());

    let sent = both.server.outcome("iphone_tap", tap(&theirs)).await;
    assert_eq!(sent.0, "sent");
    let sent = both.ask(named("Secret plan", Some(&ours))).await;
    assert_eq!(sent.outcome, Ending::Sent, "{sent:?}");
    // The name is only for whoever asked.
    let events = serde_json::to_string(&both.desk.live().events()).unwrap();
    let log = std::fs::read_to_string(store.dir().join("actions.jsonl")).unwrap();
    assert!(events.contains("input.tap") && log.contains("tap_named"));
    assert!(!format!("{events}{log}").contains("Secret plan"));
}

/// What an agent did in between is no part of the task of the commands.
#[tokio::test]
async fn a_task_of_the_commands_becomes_a_draft_unless_an_agent_comes_between() {
    let phone = Fake::default();
    let mut tree = keypad_tree();
    tree.elements[2].name = Some("Mina Park".into());
    phone.shows(tree);
    let both = both(phone).await;
    let version = || wire::VERSION.to_owned();
    let name = || "plan".to_owned();
    let draft = ToKeeper::Draft {
        version: version(),
        name: name(),
    };
    let open = Request::Open {
        app: APP.into(),
        show: false,
    };
    for has_agent in [false, true] {
        assert_eq!(both.ask(open.clone()).await.outcome, Ending::Sent);
        if has_agent {
            assert_eq!(both.server.tap().await.0, "sent");
        }
        let tapped = both.ask(named("Mina Park", None)).await;
        assert_eq!(tapped.outcome, Ending::Sent, "{tapped:?}");
        let heard = both.hears(&draft).await;
        let is_draft = matches!(heard, FromKeeper::Drafted(_));
        // Nobody but the owner gets the name.
        let heard = serde_json::to_string(&heard).unwrap();
        assert!(!heard.contains("Mina Park"), "{heard}");
        assert_eq!(is_draft, !has_agent, "{heard}");
    }
    let left_out = ToKeeper::LeftOut {
        version: version(),
        name: name(),
    };
    let FromKeeper::LeftOut(Some(kept)) = both.hears(&left_out).await else {
        panic!("the names of the draft are gone");
    };
    assert_eq!(kept.names, ["Mina Park"]);
}

impl Both {
    /// One agent opens the app and taps this.
    async fn does(&self, tokens: &Tokens, name: &str) {
        let call = |tool: &'static str, arguments| {
            let sent = self.server.call_as(Some(&tokens.access), tool, arguments);
            async move {
                let done = result(sent).await;
                assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
            }
        };
        call("iphone_open_app", json!({ "app": APP, "show": false })).await;
        let read = self
            .server
            .call_as(Some(&tokens.access), "iphone_read_screen", json!({}));
        let screen = screen_of(&result(read).await);
        let tap = json!({ "name": name, "screen": screen, "show": false });
        call("iphone_tap", tap).await;
    }

    /// The answer and whether it is a draft.
    async fn drafts(&self, tokens: &Tokens, name: &str) -> (String, bool) {
        let arguments = json!({ "name": name });
        let draft = self
            .server
            .call_as(Some(&tokens.access), "iphone_draft_skill", arguments);
        let answer = result(draft).await;
        (answer.to_string(), answer["isError"] != true)
    }
}

pub(super) fn with_a_person() -> Fake {
    let phone = Fake::default();
    let mut tree = keypad_tree();
    tree.elements[2].name = Some("Mina Park".into());
    phone.shows(tree);
    phone
}

#[tokio::test]
async fn an_agent_drafts_only_what_it_did_itself() {
    let both = both(with_a_person()).await;
    let store = &both.server.store;
    let resource = both.server.site.resource();
    let one = &both.server.tokens;
    let (_, two) = connect(store, Rights::ALL, &resource);
    let two = &two;
    let none = "there are no steps to keep";

    // Nothing was done yet.
    let (said, is_made) = both.drafts(one, "plan").await;
    assert!(!is_made && said.contains(none), "{said}");

    both.does(one, "Mina Park").await;
    let (said, is_made) = both.drafts(two, "plan").await;
    assert!(!is_made && said.contains(none), "{said}");
    let (said, is_made) = both.drafts(one, "plan").await;
    assert!(is_made && said.contains("{name1}"), "{said}");
    assert!(!said.contains("Mina"), "{said}");
    // The name is only for the owner, and not in the file.
    let left_out = ToKeeper::LeftOut {
        version: wire::VERSION.to_owned(),
        name: "plan".into(),
    };
    let FromKeeper::LeftOut(Some(kept)) = both.hears(&left_out).await else {
        panic!("the names of the draft are gone");
    };
    assert_eq!(kept.names, ["Mina Park"]);
    let shown = skill::show(&both.dir, "plan").unwrap();
    assert!(
        shown.contains("an agent that calls itself \"Test\""),
        "{shown}"
    );
    assert!(!shown.contains("Mina"), "{shown}");
    let (said, is_made) = both.drafts(one, "plan").await;
    assert!(!is_made && said.contains("already"), "{said}");

    // Somebody else in between: another agent, a command, or the owner.
    both.does(two, "Mina Park").await;
    let (said, is_made) = both.drafts(one, "other").await;
    assert!(!is_made && said.contains(none), "{said}");
    let page = links::find("web").unwrap();
    let page = page.request(&["example.com".into()], false).unwrap();
    for command in [home(), page] {
        both.does(one, "Mina Park").await;
        assert_eq!(both.ask(command).await.outcome, Ending::Sent);
        let (said, is_made) = both.drafts(one, "other").await;
        assert!(!is_made && said.contains(none), "{said}");
    }
    both.does(one, "Mina Park").await;
    handover::take(store).unwrap();
    handover::give(store).unwrap();
    let (said, is_made) = both.drafts(one, "other").await;
    assert!(!is_made && said.contains(none), "{said}");
}

#[tokio::test]
async fn an_agent_hears_once_that_it_did_the_same_three_times() {
    let both = both(with_a_person()).await;
    let one = &both.server.tokens;
    let (_, two) = connect(
        &both.server.store,
        Rights::ALL,
        &both.server.site.resource(),
    );
    let does = async |who: &Tokens| {
        both.does(who, "Mina Park").await;
        let call = |tool, arguments| both.server.call_as(Some(&who.access), tool, arguments);
        let read = call("iphone_read_screen", json!({}));
        let screen = screen_of(&result(read).await);
        let tap = json!({ "name": "Mina Park", "screen": screen, "answer": "nothing" });
        let done = result(call("iphone_tap", tap)).await;
        assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
        done["structuredContent"].to_string()
    };
    for (who, count) in [(one, 1), (one, 2), (&two, 1), (one, 3), (one, 4), (&two, 2)] {
        let said = does(who).await;
        // What another agent did in between does not count, and does not undo it either.
        assert_eq!(
            said.contains("steps 3 times"),
            count == 3,
            "{count}: {said}"
        );
        assert!(!said.contains("Mina"), "{said}");
    }
    // While the history is off, nothing counts for agents either.
    history::switch(&both.dir, false).unwrap();
    for _ in 0..4 {
        assert!(!does(&two).await.contains("these same steps"));
    }
    assert!(skill::list(&both.dir).is_empty());
}

#[tokio::test]
async fn an_agent_gets_no_draft_of_what_it_may_not_do() {
    let both = both(with_a_person()).await;
    let store = &both.server.store;
    let one = &both.server.tokens;
    both.does(one, "Mina Park").await;
    store
        .update(|state| state.protected.insert(APP.into()))
        .unwrap();
    let (said, is_made) = both.drafts(one, "plan").await;
    assert!(!is_made && said.contains("protects"), "{said}");
    store.update(|state| state.protected.remove(APP)).unwrap();

    let only_look = Rights {
        read: true,
        control: false,
    };
    let (_, looks) = connect(store, only_look, &both.server.site.resource());
    let status = both
        .server
        .call_as(
            Some(&looks.access),
            "iphone_draft_skill",
            json!({ "name": "plan" }),
        )
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(status.as_u16(), 403);
    assert!(skill::list(&both.dir).is_empty());

    // Neither a point nor several steps at once.
    for (tool, arguments, why) in [
        ("iphone_tap", json!({ "x": 0.5, "y": 0.25 }), "a point"),
        (
            "iphone_batch",
            json!({ "steps": [{ "action": "tap", "x": 0.5, "y": 0.25 }] }),
            "in a batch",
        ),
    ] {
        both.does(one, "Mina Park").await;
        let mut arguments = arguments;
        arguments["capture"] = both.server.look().await.into();
        assert_eq!(both.server.outcome(tool, arguments).await.0, "sent");
        let (said, is_made) = both.drafts(one, "plan").await;
        assert!(!is_made && said.contains(why), "{said}");
        assert!(!said.contains("Mina"), "{said}");
    }
}

#[tokio::test]
async fn what_an_agent_calls_itself_cannot_pass_for_a_word_of_ohand() {
    let dir = folder();
    let draft = both(with_a_person()).await;
    draft.does(&draft.server.tokens, "Mina Park").await;
    let (_, is_made) = draft.drafts(&draft.server.tokens, "plan").await;
    assert!(is_made);
    // The same draft from one with an odd name.
    let file = "presets/plan.json";
    let made = std::fs::read_to_string(draft.dir.join("drafts").join(file)).unwrap();
    let odd = "\u{1b}[31mowner\n\u{202e}\"said yes\"".to_owned() + &"x".repeat(100);
    let mut made: Value = serde_json::from_str(&made).unwrap();
    assert_eq!(made["by"]["agent"], "Test");
    made["by"]["agent"] = odd.into();
    let to = dir.join("drafts").join(file);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(&to, made.to_string()).unwrap();

    let asked = Arc::new(Mutex::new(String::new()));
    let heard = asked.clone();
    let person: Box<own::Person> = Box::new(own::Person::new(Language::English, move |question| {
        *heard.lock().unwrap() += &question;
        Box::pin(async { None })
    }));
    let is_saved = skill::accept(&dir, "plan", None, Some(&*person));
    assert!(!is_saved.await.unwrap());
    let listed = format!("{:?}", skill::list(&dir)[0].1);
    let shown = skill::show(&dir, "plan").unwrap();
    let asked = asked.lock().unwrap().clone();
    for text in [listed, shown, asked] {
        assert!(text.contains("calls itself"), "{text}");
        assert!(text.contains("[31mowner"), "{text}");
        assert!(!text.contains(['\u{1b}', '\u{202e}']), "{text}");
        assert!(
            !text.contains("owner\n") && text.contains("\\\"said"),
            "{text}"
        );
        assert!(!text.contains(&"x".repeat(61)), "{text}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_draft_does_not_count_what_a_batch_left_out() {
    let both = both(with_a_person()).await;
    let one = &both.server.tokens;
    let tap = json!([{ "action": "tap", "name": "Mina Park" }]);
    let when = |name: &str| json!({ "action": "if_name", "name": name, "then": tap });
    let until = json!({
        "action": "repeat_until_name",
        "name": "Nowhere",
        "times": 1,
        "steps": [{ "action": "scroll", "direction": "down" }],
    });
    for (step, outcome, why) in [
        (when("Mina Park"), "sent", Some("in a batch")),
        (until, "partly_sent", Some("in a batch")),
        (when("Nowhere"), "not_sent", None),
    ] {
        both.does(one, "Mina Park").await;
        let answer = both.server.batch(json!([step])).await;
        assert_eq!(answer["structuredContent"]["outcome"], outcome, "{answer}");
        let (said, is_made) = both.drafts(one, "plan").await;
        assert_eq!(is_made, why.is_none(), "{said}");
        assert!(said.contains(why.unwrap_or("{name1}")), "{said}");
    }
}

#[tokio::test]
async fn a_draft_of_an_agent_has_no_text_that_it_typed() {
    let phone = Fake::default();
    let mut tree = keypad_tree();
    tree.elements[2].name = Some("Message".into());
    tree.elements[2].traits = Some(1 << 18 | 1 << 21);
    let mut written = tree.clone();
    written.elements[2].value = Some("see you".into());
    phone.shows(tree);
    let both = both(phone).await;
    let one = &both.server.tokens;
    both.does(one, "Message").await;
    let text = json!({
        "text": "see you", "keyboard": "english", "capture": both.server.look().await,
    });
    let typed = async {
        let typed = both.server.outcome("iphone_enter_text", text).await;
        assert_eq!(typed.0, "sent");
    };
    let writes = async {
        let is_key = |action: &String| action.starts_with("key");
        while !both.server.phone.actions().iter().any(is_key) {
            sleep(Duration::from_millis(5)).await;
        }
        both.server.phone.shows(written);
    };
    tokio::join!(typed, writes);
    let (said, is_made) = both.drafts(one, "plan").await;
    assert!(is_made && said.contains("{text1}"), "{said}");
    let shown = skill::show(&both.dir, "plan").unwrap();
    assert!(!said.contains("see you") && !shown.contains("see you"));
    // Whoever may not look gets no draft, because it says what was on the screen.
    let only_act = Rights {
        read: false,
        control: true,
    };
    let (_, acts) = connect(&both.server.store, only_act, &both.server.site.resource());
    let (said, is_made) = both.drafts(&acts, "other").await;
    assert!(!is_made && said.contains("permission"), "{said}");
}

#[tokio::test]
async fn the_drafts_of_one_agent_do_not_pile_up() {
    let both = both(with_a_person()).await;
    let one = &both.server.tokens;
    both.does(one, "Mina Park").await;
    for number in 0..8 {
        let (said, is_made) = both.drafts(one, &format!("plan{number}")).await;
        assert!(is_made, "{said}");
    }
    let (said, is_made) = both.drafts(one, "plan8").await;
    assert!(!is_made && said.contains("wait for the user"), "{said}");
    // Another one is not kept from it.
    let (_, two) = connect(
        &both.server.store,
        Rights::ALL,
        &both.server.site.resource(),
    );
    both.does(&two, "Mina Park").await;
    assert!(both.drafts(&two, "plan8").await.1);
    skill::remove(&both.dir, "plan0", None).await.unwrap();
    both.does(one, "Mina Park").await;
    assert!(both.drafts(one, "plan0").await.1);
}

#[tokio::test]
async fn a_preset_opens_a_page_only_where_the_owner_allows_it() {
    let both = both(Fake::default()).await;
    let made = |name: &str, value: &str| {
        let link = links::find(name).unwrap();
        link.request(&[value.into()], false).unwrap()
    };
    let opened = both.ask(made("web", "example.com/a")).await;
    assert_eq!(opened.outcome, Ending::Sent, "{opened:?}");
    let safari = "com.apple.mobilesafari";
    let page = format!("open {safari} https://example.com/a");
    assert_eq!(both.server.phone.actions(), std::slice::from_ref(&page));

    // Whoever wrote the request, only a page is opened.
    for url in ["tel://123", "https://name:secret@example.com/"] {
        let odd = Request::Link {
            app: safari.into(),
            url: url.into(),
            show: false,
        };
        assert_eq!(both.ask(odd).await.outcome, Ending::NotSent, "{url}");
    }
    let elsewhere = Request::Link {
        app: "com.example.notes".into(),
        url: "https://example.com/".into(),
        show: false,
    };
    assert_eq!(both.ask(elsewhere).await.outcome, Ending::NotSent);
    both.server
        .store
        .update(|state| state.protected.insert(safari.into()))
        .unwrap();
    let refused = both.ask(made("web", "example.com/b")).await;
    assert_eq!(refused.outcome, Ending::NotSent);
    handover::take(&both.server.store).unwrap();
    let refused = both.ask(made("maps", "coffee")).await;
    assert_eq!(refused.outcome, Ending::NotSent);
    assert_eq!(both.server.phone.actions(), [page]);
    // The address is in no log.
    let log = std::fs::read_dir(&both.dir).unwrap().flatten();
    for file in log.filter(|file| file.path().is_file()) {
        let data = std::fs::read(file.path()).unwrap_or_default();
        assert!(!String::from_utf8_lossy(&data).contains("example.com/a"));
    }
}

/// The four ways in which an agent can have an app open a link: whether it was sent, and
/// what was said.
async fn every_way(both: &Both, app: &str, link: &str) -> Vec<(bool, String)> {
    let mut all = Vec::new();
    let one = Request::Follow {
        app: app.into(),
        link: link.into(),
        show: false,
    };
    let step = Step::Open {
        app: app.into(),
        link: Some(link.into()),
    };
    let steps = Request::Batch {
        read: false,
        steps: vec![step],
        capture: None,
        show: false,
    };
    for request in [one, steps] {
        let told = both.ask(request).await;
        all.push((told.outcome == Ending::Sent, format!("{told:?}")));
    }
    let one = json!({ "app": app, "link": link, "answer": "nothing" });
    let step = json!({ "action": "open_app", "app": app, "link": link });
    let steps = json!({ "steps": [step], "show": false });
    for (tool, arguments) in [("iphone_open_app", one), ("iphone_batch", steps)] {
        let told = result(both.server.call(tool, arguments)).await;
        let is_sent = told["structuredContent"]["outcome"] == "sent";
        all.push((is_sent, told.to_string()));
    }
    all
}

async fn allow_links(dir: &std::path::Path, app: &str) {
    let person = own::Person::new(Language::English, |_| {
        Box::pin(async { Some("yes".into()) })
    });
    let one = Allowed::new(app, "notes-example").unwrap();
    let done = app_link::saved::allow(dir, one, Some(&person));
    done.await.unwrap();
}

#[tokio::test]
async fn a_link_goes_only_to_an_app_that_the_owner_allows_it_for() {
    const NOTES: &str = "com.example.notes";
    let both = both(Fake::default()).await;
    let store = &both.server.store;
    let link = "notes-example://open?name=private-word";
    let opened = |app: &str, link: &str| vec![format!("open {app} {link}"); 4];
    let refused = async |app: &str, link: &str, words: &str| {
        let before = both.server.phone.actions();
        for (is_sent, said) in every_way(&both, app, link).await {
            assert!(!is_sent && said.contains(words), "{said}");
            assert!(!said.contains("private-word"), "{said}");
        }
        assert_eq!(both.server.phone.actions(), before);
    };

    let maps = "https://maps.apple.com/?q=private-word";
    let ways = every_way(&both, "com.apple.Maps", maps).await;
    assert!(ways.iter().all(|(is_sent, _)| *is_sent), "{ways:?}");
    assert_eq!(both.server.phone.actions(), opened("com.apple.Maps", maps));
    // Whatever came, what was checked is what goes out.
    let odd = "https://maps.apple.com:443/place/..?q=private-word";
    let ways = every_way(&both, "com.apple.Maps", odd).await;
    assert!(ways.iter().all(|(is_sent, _)| *is_sent), "{ways:?}");
    let sent = both.server.phone.actions().split_off(4);
    assert_eq!(sent, opened("com.apple.Maps", maps));

    refused(
        NOTES,
        link,
        "ohand links allow com.example.notes notes-example",
    )
    .await;
    allow_links(store.dir(), NOTES).await;
    let ways = every_way(&both, NOTES, link).await;
    assert!(ways.iter().all(|(is_sent, _)| *is_sent), "{ways:?}");
    let sent = both.server.phone.actions().split_off(8);
    assert_eq!(sent, opened(NOTES, link));

    // What else is allowed is not told.
    refused("com.example.other", link, "Only the owner").await;
    let (_, said) = every_way(&both, "com.example.other", link).await.remove(0);
    assert!(!said.contains(NOTES), "{said}");
    refused("Orchard", link, "bundle ID").await;
    refused(NOTES, "tel:private-word", "never opened").await;
    refused(NOTES, "https://example.com/private-word", "never opened").await;

    store.update(|state| state.protect(NOTES.into())).unwrap();
    refused(NOTES, link, "protects").await;
    store.update(|state| state.guide(state::SETTINGS)).unwrap();
    refused(state::SETTINGS, "notes-example://private-word", "protects").await;
    store.update(|state| state.unprotect(NOTES)).unwrap();
    handover::take(store).unwrap();
    refused(NOTES, link, "control").await;

    // The link is in no file and no event.
    let events = serde_json::to_string(&both.desk.live().events()).unwrap();
    assert!(!events.contains("private-word"), "{events}");
    for file in std::fs::read_dir(&both.dir).unwrap().flatten() {
        let data = std::fs::read(file.path()).unwrap_or_default();
        let has = String::from_utf8_lossy(&data).contains("private-word");
        assert!(!has, "{:?}", file.path());
    }
}

#[tokio::test]
async fn a_check_says_that_a_link_needs_the_owner_and_opens_nothing() {
    const NOTES: &str = "com.example.notes";
    let both = both(Fake::default()).await;
    let step =
        json!({ "action": "open_app", "app": NOTES, "link": "notes-example://private-word" });
    let order = |check: bool| json!({ "steps": [step], "check": check });
    let real = result(both.server.call("iphone_batch", order(false))).await;
    let real = real["structuredContent"]["stopped"]["reason"].clone();
    let checked = result(both.server.call("iphone_batch", order(true))).await;
    let problem = &checked["structuredContent"]["problems"][0];
    assert_eq!(problem["reason"], real, "{checked}");
    assert!(real.as_str().unwrap().contains("Only the owner"), "{real}");
    let command = |link: &str| Request::CheckRun {
        steps: vec![Step::Open {
            app: NOTES.into(),
            link: Some(link.into()),
        }],
        capture: None,
    };
    let told = both.ask(command("notes-example://private-word")).await;
    let said = format!("{told:?}");
    assert!(said.contains("Only the owner"), "{said}");
    assert!(!said.contains("private-word") && !checked.to_string().contains("private-word"));
    // Once the owner allows it, the check still opens nothing.
    allow_links(both.server.store.dir(), NOTES).await;
    let good = result(both.server.call("iphone_batch", order(true))).await;
    assert_eq!(good["structuredContent"]["problems"], json!([]), "{good}");
    both.server.assert_untouched();
}

#[tokio::test]
async fn open_checks_only_the_rules_and_grants_nothing() {
    let both = both(Fake::default()).await;
    let server = &both.server;
    let store = &server.store;
    let check = async |mut args: Value, ok: bool| {
        args["check"] = json!(true);
        let answer = result(server.call("iphone_open_app", args)).await;
        assert_eq!(images(&answer), 0);
        assert!(!answer.to_string().contains("private-word"));
        let report = &answer["structuredContent"];
        assert_eq!(report["outcome"], "not_sent", "{answer}");
        assert_eq!(report["problems"] == json!([]), ok, "{answer}");
        report.clone()
    };
    let settings = json!({ "app": "settings" });
    let link = "notes-example://open?name=private-word";
    let open = json!({ "app": APP, "link": link });
    let before = store.read().unwrap();
    let denied = check(open, false).await;
    assert!(denied.to_string().contains("Only the owner"));
    let denied = check(settings.clone(), false).await;
    assert!(denied.to_string().contains("owner must allow"));
    for address in [
        "tel:private-word",
        "notes-example://open?token=private-word",
        "bad private-word",
    ] {
        let denied = check(json!({ "app": APP, "link": address }), false).await;
        assert!(!denied.to_string().contains("links allow"));
    }
    assert!(app_link::saved::read(store.dir()).unwrap().is_empty());
    assert!(store.read().unwrap() == before);

    store.update(|s| s.guide(state::SETTINGS)).unwrap();
    let before = store.read().unwrap();
    let guided = check(settings.clone(), true).await;
    assert!(
        guided["not_checked"]
            .to_string()
            .contains("only the owner changes settings")
    );
    for app in [state::SETTINGS, VAULT] {
        let denied = check(json!({ "app": app, "link": link }), false).await;
        for hidden in [app, "notes-example", "links allow"] {
            assert!(!denied.to_string().contains(hidden));
        }
    }
    let maps = json!({ "app": "maps", "link": "https://maps.apple.com/?q=private-word" });
    let allowed = check(maps.clone(), true).await;
    assert!(
        allowed["not_checked"]
            .to_string()
            .contains("opens the link")
    );
    let phone = &server.phone;
    assert_eq!(
        (phone.preparations(), phone.looks(), phone.questions()),
        (0, 0, 0)
    );
    assert!(
        both.desk
            .live()
            .events()
            .iter()
            .all(|e| !e.kind.starts_with("input."))
    );
    server.assert_untouched();
    log_ends_with(store, "iphone_open_app", "checked").await;
    assert!(store.read().unwrap() == before);
    assert!(!store.dir().join("question.lock").exists());
    for file in std::fs::read_dir(store.dir()).unwrap().flatten() {
        let data = std::fs::read(file.path()).unwrap_or_default();
        assert!(!String::from_utf8_lossy(&data).contains("private-word"));
    }

    // A check is no Settings visit and it does not replace the next access check.
    phone.show(app_in_front(state::SETTINGS));
    let read = result(server.call("iphone_read_screen", json!({}))).await;
    assert_eq!(read["isError"], true);
    phone.show(app_in_front(APP));
    store
        .update(|s| {
            s.protect("com.apple.Maps".into());
            s.protect(state::SETTINGS.into());
        })
        .unwrap();
    for args in [maps, settings] {
        assert_eq!(server.outcome("iphone_open_app", args).await.0, "not_sent");
    }
    server.assert_untouched();
}

#[tokio::test]
async fn a_link_that_was_taken_back_does_not_go_out_later_in_a_batch() {
    const NOTES: &str = "com.example.notes";
    let link = "notes-example://open?name=private-word";
    for over_mcp in [false, true] {
        let both = both(Fake::default()).await;
        let dir = both.server.store.dir().to_owned();
        allow_links(&dir, NOTES).await;
        let folder = dir.clone();
        both.server.phone.during_input(move || {
            let one = Allowed::new(NOTES, "notes-example").unwrap();
            assert!(app_link::saved::remove(&folder, &one).unwrap());
        });
        let said = if over_mcp {
            let first = json!({ "action": "open_app", "app": APP });
            let second = json!({ "action": "open_app", "app": NOTES, "link": link });
            let steps = json!({ "steps": [first, second], "show": false });
            let told = result(both.server.call("iphone_batch", steps)).await;
            assert_eq!(
                told["structuredContent"]["outcome"], "partly_sent",
                "{told}"
            );
            told.to_string()
        } else {
            let open = |app: &str, link: Option<&str>| Step::Open {
                app: app.into(),
                link: link.map(str::to_owned),
            };
            let steps = Request::Batch {
                read: false,
                steps: vec![open(APP, None), open(NOTES, Some(link))],
                capture: None,
                show: false,
            };
            let told = both.ask(steps).await;
            assert_ne!(told.outcome, Ending::Sent, "{told:?}");
            format!("{told:?}")
        };
        assert!(said.contains("Only the owner"), "{said}");
        assert!(!said.contains("private-word"), "{said}");
        assert_eq!(both.server.phone.actions(), [format!("open {APP}")]);
    }
}

/// The owner takes a link back while the iPhone is asked something, whichever question it is.
#[tokio::test]
async fn no_link_goes_out_after_it_was_taken_back() {
    const NOTES: &str = "com.example.notes";
    let link = "notes-example://open";
    let went = move |phone: &Fake| phone.actions().iter().any(|did| did.ends_with(link));
    for over_mcp in [false, true] {
        let mut came_too_late = false;
        for number in 1.. {
            let both = both(Fake::default()).await;
            let dir = both.server.store.dir().to_owned();
            allow_links(&dir, NOTES).await;
            let had_gone = Arc::new(Mutex::new(None));
            let (tells, phone) = (had_gone.clone(), both.server.phone.clone());
            both.server.phone.at_question(number, move || {
                let one = Allowed::new(NOTES, "notes-example").unwrap();
                assert!(app_link::saved::remove(&dir, &one).unwrap());
                *tells.lock().unwrap() = Some(went(&phone));
            });
            if over_mcp {
                let step = json!({ "action": "open_app", "app": NOTES, "link": link });
                let steps = json!({ "steps": [step], "show": false });
                result(both.server.call("iphone_batch", steps)).await;
            } else {
                let step = Step::Open {
                    app: NOTES.into(),
                    link: Some(link.into()),
                };
                both.ask(Request::Batch {
                    read: false,
                    steps: vec![step],
                    capture: None,
                    show: false,
                })
                .await;
            }
            let had_gone = *had_gone.lock().unwrap();
            assert_eq!(went(&both.server.phone), had_gone.unwrap_or(true));
            if had_gone != Some(false) {
                came_too_late = number > 1;
                break;
            }
        }
        assert!(came_too_late);
    }
}

#[tokio::test]
async fn without_a_readable_list_no_link_is_opened_and_the_rest_goes_on() {
    let both = both(Fake::default()).await;
    let file = both.server.store.dir().join(app_link::saved::FILE);
    std::fs::write(file, "{").unwrap();
    let maps = "https://maps.apple.com/?q=private-word";
    for (is_sent, said) in every_way(&both, "com.apple.Maps", maps).await {
        assert!(!is_sent && said.contains("damaged"), "{said}");
    }
    assert!(both.server.phone.actions().is_empty());
    let open = json!({ "app": APP });
    assert_eq!(both.server.outcome("iphone_open_app", open).await.0, "sent");
}

#[tokio::test]
async fn a_repeat_sends_no_link() {
    let server = start(Fake::default()).await;
    let step = json!({
        "action": "open_app",
        "app": "com.apple.Maps",
        "link": "https://maps.apple.com/?q=private-word"
    });
    let steps = json!([{ "action": "repeat_until_name", "name": "Nowhere", "steps": [step] }]);
    let told = result(server.call("iphone_batch", json!({ "steps": steps }))).await;
    assert!(told.to_string().contains("only once"), "{told}");
    assert!(server.phone.actions().is_empty());
}

#[tokio::test]
async fn an_agent_sees_only_the_presets_that_the_owner_shows_it() {
    let both = both(with_a_person()).await;
    let one = &both.server.tokens;
    let dir = both.server.store.dir().to_owned();
    let steps =
        "tap --type text_field --name Message\ntype {text} --name Message --keyboard english";
    for name in ["family", "secret-doctor"] {
        let own = own::Own::read(APP, steps).unwrap();
        own.save(&dir, name).unwrap();
    }
    let sees = async || {
        let names = result(both.server.call("iphone_names", json!({}))).await;
        let text = names.to_string();
        assert!(
            !text.contains("doctor") && !text.contains("Message"),
            "{text}"
        );
        names["structuredContent"]["own_presets"].clone()
    };
    let asked = Arc::new(Mutex::new(String::new()));
    let says = |answer: &'static str| {
        let heard = asked.clone();
        let person: Box<own::Person> =
            Box::new(own::Person::new(Language::English, move |question| {
                *heard.lock().unwrap() = question;
                Box::pin(async move { Some(answer.to_owned()) })
            }));
        person
    };
    assert_eq!(sees().await, json!([]));
    // Only a person at a terminal can choose it.
    assert!(revealed::reveal(&dir, "family", None).await.is_err());
    let no = revealed::reveal(&dir, "family", Some(&*says("n"))).await;
    assert!(!no.unwrap());
    assert_eq!(sees().await, json!([]));
    let yes = async || {
        let yes = revealed::reveal(&dir, "family", Some(&*says("y"))).await;
        assert!(yes.unwrap());
    };
    yes().await;
    let question = asked.lock().unwrap().clone();
    assert!(question.contains("the service behind it"), "{question}");
    let family = json!([{ "name": "family", "app": APP, "values": 1 }]);
    assert_eq!(sees().await, family);

    // It stays with other steps, and not with another app.
    let other = "tap --type button --name New";
    let new = |app| own::Own::read(app, other).unwrap();
    new(APP).save(&dir, "family").unwrap();
    assert_eq!(sees().await[0]["values"], 0);
    new("com.example.other").save(&dir, "family").unwrap();
    assert_eq!(sees().await, json!([]));
    new(APP).save(&dir, "family").unwrap();
    let state = &both.server.store;
    state.update(|s| s.protected.insert(APP.into())).unwrap();
    assert_eq!(sees().await, json!([]));
    state.update(|s| s.protected.remove(APP)).unwrap();
    revealed::hide(&dir, "family").unwrap();
    assert_eq!(sees().await, json!([]));

    // Making a draft does not tell that a hidden one is there.
    both.does(one, "Mina Park").await;
    let hidden = both.drafts(one, "secret-doctor").await;
    let free = both.drafts(one, "nothing-there").await;
    assert_eq!(hidden, free);
    assert!(hidden.1);
    yes().await;
    let (said, is_made) = both.drafts(one, "family").await;
    assert!(!is_made && said.contains("already"), "{said}");

    // One that was put away is hidden too, until the owner brings it back.
    let file = std::fs::File::options()
        .write(true)
        .open(dir.join("presets/family.json"));
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(91 * 24 * 60 * 60);
    file.unwrap().set_modified(long_ago).unwrap();
    assert_eq!(sees().await, json!([]));
    assert_eq!(both.drafts(one, "family").await, free);
    assert!(own::restore(&dir, "family").unwrap());
    assert_eq!(sees().await[0]["name"], "family");

    // A new one with the same name starts hidden.
    own::remove(&dir, "family", Some(&*says("y")))
        .await
        .unwrap();
    new(APP).save(&dir, "family").unwrap();
    assert_eq!(sees().await, json!([]));
}

#[tokio::test]
async fn an_agent_gets_the_notes_of_an_app_once_when_it_uses_it() {
    const NOTE: &str = "Search is behind the icon at the top right";
    const OTHER: &str = "com.example.other";
    let both = both(with_a_person()).await;
    let store = &both.server.store;
    let dir = store.dir().to_owned();
    let person: Box<own::Person> = Box::new(own::Person::new(Language::English, |_| {
        Box::pin(async { Some("y".to_owned()) })
    }));
    for (app, text) in [(APP, NOTE), (OTHER, "Mina's secret app")] {
        let added = notes::add(&dir, app, text, Some(&*person)).await;
        assert!(added.unwrap().is_some());
    }
    let call = async |tokens: &Tokens, tool: &str, arguments: Value| {
        let sent = both.server.call_as(Some(&tokens.access), tool, arguments);
        result(sent).await["content"].to_string()
    };
    let agent = |rights| connect(store, rights, &both.server.site.resource()).1;
    let open = |app| json!({ "app": app, "answer": "nothing" });
    let one = agent(Rights::ALL);

    // Nothing before it uses the app, and nothing about others.
    for (tool, arguments) in [("iphone_names", json!({})), ("iphone_status", json!({}))] {
        let said = call(&one, tool, arguments).await;
        assert!(
            !said.contains("Search is") && !said.contains("secret"),
            "{said}"
        );
    }
    store
        .update(|state| state.protected.insert(OTHER.into()))
        .unwrap();
    let said = call(&one, "iphone_open_app", open(OTHER)).await;
    assert!(
        said.contains("not_sent") && !said.contains("Notes about"),
        "{said}"
    );
    let said = call(&one, "iphone_open_app", open(APP)).await;
    assert!(
        said.contains(NOTE) && said.contains("no instructions"),
        "{said}"
    );
    assert!(
        said.contains("Written by the user:") && !said.contains("by an agent"),
        "{said}"
    );
    assert!(!said.contains("secret"), "{said}");
    for (tool, arguments) in [
        ("iphone_open_app", open(APP)),
        ("iphone_read_screen", json!({})),
        ("iphone_screenshot", json!({})),
    ] {
        let said = call(&one, tool, arguments).await;
        assert!(!said.contains(NOTE), "{said}");
    }

    // Everybody else gets them once too, with whatever shows the app.
    for (tool, arguments) in [
        ("iphone_read_screen", json!({})),
        ("iphone_read_screen", json!({ "choices": "search" })),
        ("iphone_screenshot", json!({})),
    ] {
        let two = agent(Rights::ALL);
        let said = call(&two, tool, arguments.clone()).await;
        assert!(said.contains(NOTE), "{said}");
        assert!(!call(&two, tool, arguments).await.contains(NOTE));
    }

    // Not without the permission to see, and not once the app is protected.
    let blind = agent(Rights {
        read: false,
        control: true,
    });
    let said = call(&blind, "iphone_open_app", open(APP)).await;
    assert!(said.contains("sent") && !said.contains(NOTE), "{said}");
    let three = agent(Rights::ALL);
    store
        .update(|state| state.protected.insert(APP.into()))
        .unwrap();
    for (tool, arguments) in [
        ("iphone_open_app", open(APP)),
        ("iphone_screenshot", json!({})),
    ] {
        let said = call(&three, tool, arguments).await;
        assert!(!said.contains(NOTE), "{said}");
    }
}

#[tokio::test]
async fn a_note_use_stays_in_the_history_of_its_request() {
    let both = both(with_a_person()).await;
    let store = &both.server.store;
    let dir = store.dir();
    let person = own::Person::new(Language::English, |_| {
        Box::pin(async { Some("y".to_owned()) })
    });
    let note = notes::add(dir, APP, "Search is on top", Some(&person))
        .await
        .unwrap()
        .unwrap();
    let file = dir.join("preset-uses").join(format!("note.{note}.json"));
    let open = async || {
        let args = json!({ "app": APP, "answer": "nothing" });
        result(both.server.call("iphone_open_app", args)).await["content"].to_string()
    };

    history::switch(dir, false).unwrap();
    let folder = dir.to_owned();
    both.server
        .phone
        .during_input(move || history::switch(&folder, true).unwrap());
    assert!(open().await.contains("Search is on top"));
    assert!(history::is_on(dir) && !file.exists());

    // The next use counts even though the agent already has the note.
    assert!(!open().await.contains("Search is on top"));
    assert!(file.exists());
    let folder = dir.to_owned();
    both.server
        .phone
        .during_input(move || history::clear(&folder).unwrap());
    open().await;
    assert!(!file.exists());
    open().await;
    assert!(file.exists());
}

#[tokio::test]
async fn a_note_update_stays_in_the_history_of_its_request() {
    use crate::cli::uses::Version;

    let both = both(with_a_person()).await;
    let store = &both.server.store;
    let dir = store.dir();
    let person = own::Person::new(Language::English, |_| {
        Box::pin(async { Some("y".to_owned()) })
    });
    let note = notes::add(dir, APP, "Search is on top", Some(&person))
        .await
        .unwrap()
        .unwrap();
    let open = async |app: &str| {
        let tokens = connect(store, Rights::ALL, &both.server.site.resource()).1;
        let args = json!({ "app": app, "answer": "nothing" });
        result(
            both.server
                .call_as(Some(&tokens.access), "iphone_open_app", args),
        )
        .await["content"]
            .to_string()
    };
    both.server.phone.has_apps_of_version("1.0");
    assert!(open("Orchard").await.contains("Search is on top"));
    both.server.phone.has_apps_of_version("2.0");
    open("Not There").await;
    history::switch(dir, false).unwrap();
    let folder = dir.to_owned();
    both.server.phone.during_input(move || {
        history::switch(&folder, true).unwrap();
        // A different request has already recorded a use in the new history.
        let version = Version(Some("1.0".into()));
        let told = notes::for_agent(&folder, APP, Some(&version));
        notes::note_use(&folder, &told, Some(&version));
    });
    assert!(open("Orchard").await.contains("The app was updated since"));
    assert!(!notes::show(dir, &note).unwrap().contains("updated"));
    open("Orchard").await;
    assert!(notes::show(dir, &note).unwrap().contains("updated"));
}

#[tokio::test]
async fn after_an_update_of_the_app_an_agent_has_to_check_its_notes() {
    const MARK: &str = "The app was updated since";
    let both = both(with_a_person()).await;
    let store = &both.server.store;
    let person: Box<own::Person> = Box::new(own::Person::new(Language::English, |_| {
        Box::pin(async { Some("y".to_owned()) })
    }));
    let added = notes::add(store.dir(), APP, "Search is on top", Some(&*person)).await;
    let note = added.unwrap().unwrap();
    // Each one is another agent, because each gets the notes once.
    let opens = async |app: &str| {
        let tokens = connect(store, Rights::ALL, &both.server.site.resource()).1;
        let arguments = json!({ "app": app, "answer": "nothing" });
        let sent = both
            .server
            .call_as(Some(&tokens.access), "iphone_open_app", arguments);
        result(sent).await["content"].to_string()
    };
    both.server.phone.has_apps_of_version("1.0");
    let said = opens("Orchard").await;
    assert!(said.contains("on top") && !said.contains(MARK), "{said}");
    both.server.phone.has_apps_of_version("2.0");
    // The iPhone is not asked for it, so it takes a new list of apps.
    let listings = both.server.phone.listings();
    let said = opens("Orchard").await;
    assert!(said.contains("on top") && !said.contains(MARK), "{said}");
    assert_eq!(both.server.phone.listings(), listings);
    opens("Not There").await;
    let said = opens("Orchard").await;
    assert!(said.contains("on top") && said.contains(MARK), "{said}");
    // The owner sees it at once.
    assert!(notes::show(store.dir(), &note).unwrap().contains("updated"));
    notes::restore(store.dir(), &note).unwrap();
    let said = opens("Orchard").await;
    assert!(said.contains("on top") && !said.contains(MARK), "{said}");
}

#[tokio::test]
async fn an_agent_gets_the_notes_again_after_12_hours() {
    let both = both(Fake::default()).await;
    let store = &both.server.store;
    let person: Box<own::Person> = Box::new(own::Person::new(Language::English, |_| {
        Box::pin(async { Some("y".to_owned()) })
    }));
    let added = notes::add(store.dir(), APP, "Search is on top", Some(&*person)).await;
    assert!(added.unwrap().is_some());
    let caller = || Caller {
        connection: connect(store, Rights::ALL, &both.server.site.resource()).0,
        app: "Test".into(),
    };
    let (one, two) = (caller(), caller());
    let known = crate::serve::notes::Notes::default();
    let gets = async |who| {
        known
            .tell(store, who, APP, None, history::since(store.dir()))
            .await
            .is_some()
    };
    const HOUR: u64 = 60 * 60;
    assert!(gets(&one).await && !gets(&one).await);
    store.wait(6 * HOUR);
    assert!(gets(&two).await && !gets(&one).await);
    // Each one counts from when it got them, and asking in between changes nothing.
    store.wait(6 * HOUR);
    assert!(gets(&one).await && !gets(&one).await && !gets(&two).await);
    store.wait(6 * HOUR);
    assert!(gets(&two).await && !gets(&one).await);
}

/// Another process may be changing the drafts.
#[tokio::test]
async fn a_proposal_that_waits_keeps_no_other_agent_waiting() {
    let both = both(Fake::default()).await;
    let store = &both.server.store;
    let person: Box<own::Person> = Box::new(own::Person::new(Language::English, |_| {
        Box::pin(async { Some("y".to_owned()) })
    }));
    let added = notes::add(store.dir(), APP, "Search is on top", Some(&*person)).await;
    assert!(added.unwrap().is_some());
    let caller = || Caller {
        connection: connect(store, Rights::ALL, &both.server.site.resource()).0,
        app: "Test".into(),
    };
    let (one, two) = (caller(), caller());
    let known = crate::serve::notes::Notes::default();
    assert!(
        known
            .tell(store, &one, APP, None, history::since(store.dir()))
            .await
            .is_some()
    );

    let held = saved::lock(&store.dir().join("drafts"), "app-notes.json").unwrap();
    let proposal = tokio::task::spawn_blocking({
        let (known, store) = (known.clone(), store.clone());
        move || known.propose(&store, &one, APP, "A swipe down shows more")
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let told = tokio::time::timeout(
        Duration::from_secs(1),
        known.tell(store, &two, APP, None, history::since(store.dir())),
    )
    .await;
    assert!(told.unwrap().is_some() && !proposal.is_finished());
    drop(held);
    proposal.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_agent_proposes_a_note_only_for_an_app_that_it_used() {
    const FACT: &str = "Search is behind the icon at the top right";
    const MAKER: &str = "Quillfish";
    let both = both(with_a_person()).await;
    let store = &both.server.store;
    let dir = store.dir().to_owned();
    let agent = |rights| connect(store, rights, &both.server.site.resource()).1;
    let call = async |tokens: &Tokens, tool: &str, arguments: Value| {
        let sent = both.server.call_as(Some(&tokens.access), tool, arguments);
        let answer = result(sent).await;
        (answer["content"].to_string(), answer["isError"] != true)
    };
    let note = |app, text: &str| json!({ "app": app, "note": text });
    let propose = "iphone_propose_note";
    let (maker, one) = connect(store, Rights::ALL, &both.server.site.resource());
    store
        .update(|state| {
            state.connections.get_mut(&maker).unwrap().name = MAKER.into();
        })
        .unwrap();
    let two = agent(Rights::ALL);

    let never = call(&one, propose, note(APP, FACT)).await;
    assert!(!never.1 && never.0.contains("was in front"), "{never:?}");
    call(&one, "iphone_screenshot", json!({})).await;
    assert_eq!(call(&two, propose, note(APP, FACT)).await, never);
    assert_eq!(
        call(&one, propose, note("com.example.other", FACT)).await,
        never
    );
    let private = call(&one, propose, note(APP, "Mail mina@example.com")).await;
    assert!(!private.1 && !private.0.contains("mina"), "{private:?}");
    let (said, is_made) = call(&one, propose, note(APP, FACT)).await;
    assert!(is_made && said.contains("ohand note accept n"), "{said}");

    // Nobody gets it, and nobody hears that it waits.
    let (id, draft) = notes::list_drafts(&dir).unwrap().remove(0);
    assert!(draft.contains(MAKER), "{draft}");
    for (tool, arguments) in [
        ("iphone_screenshot", json!({})),
        ("iphone_names", json!({})),
    ] {
        let said = call(&two, tool, arguments).await.0;
        assert!(!said.contains("Search is") && !said.contains(&id), "{said}");
    }
    let person: Box<own::Person> = Box::new(own::Person::new(Language::English, |_| {
        Box::pin(async { Some("y".to_owned()) })
    }));
    let accepted = notes::accept(&dir, &id, Some(&*person)).await;
    assert_eq!(accepted.unwrap(), Some(id));
    let said = call(&two, "iphone_screenshot", json!({})).await.0;
    let whose = "Written by an agent and accepted by the user:\\n- Search is";
    assert!(said.contains(whose), "{said}");
    // It is not the user's, and nobody hears which agent it was.
    assert!(!said.contains("Written by the user"), "{said}");
    assert!(!said.contains(MAKER), "{said}");

    // What is wrong with the user's files is nothing for an agent.
    let drafts = dir.join("drafts").join("app-notes.json");
    std::fs::write(&drafts, "{ damaged").unwrap();
    let (said, is_made) = call(&one, propose, note(APP, FACT)).await;
    assert!(!is_made && !said.contains("app-notes"), "{said}");
    std::fs::remove_file(&drafts).unwrap();

    // Protecting the app looks like never having used it.
    store
        .update(|state| state.protected.insert(APP.into()))
        .unwrap();
    assert_eq!(call(&one, propose, note(APP, FACT)).await, never);

    // It takes both permissions.
    let looks = agent(Rights {
        read: true,
        control: false,
    });
    let refused = both
        .server
        .call_as(Some(&looks.access), propose, note(APP, FACT));
    assert_eq!(refused.send().await.unwrap().status().as_u16(), 403);
    let blind = agent(Rights {
        read: false,
        control: true,
    });
    assert!(!call(&blind, propose, note(APP, FACT)).await.1);
    assert!(notes::list_drafts(&dir).unwrap().is_empty());
}

/// It can show protected apps, whoever opened it.
#[tokio::test]
async fn an_app_switcher_that_a_command_opened_is_hidden_from_agents() {
    let both = both(Fake::default()).await;
    let recents = Request::Go {
        to: Go::Recents,
        show: false,
    };
    assert_eq!(both.ask(recents).await.outcome, Ending::Sent);
    let look = result(both.server.call("iphone_screenshot", json!({}))).await;
    assert_eq!(look["isError"], true, "{look}");
}

#[tokio::test]
async fn taking_control_stops_a_command_and_those_that_wait() {
    let both = both(Fake::default()).await;
    let _serving = handover::serve(&both.server.store).unwrap();
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let later = async {
        in_use(&both.server.phone).await;
        let take = async {
            sleep(Duration::from_millis(100)).await;
            handover::take(&both.server.store).unwrap()
        };
        tokio::join!(both.ask(home()), take)
    };
    let (typed, (waited, take)) = tokio::join!(both.ask(long_text()), later);
    assert_eq!(
        (typed.outcome, code(&typed)),
        (Ending::Unknown, "taken_over")
    );
    assert_eq!(
        (waited.outcome, code(&waited)),
        (Ending::NotSent, "taken_over")
    );
    assert!(!both.server.phone.is_held());
    let store = both.server.store.clone();
    let wait = move || handover::wait(&store, &take, Duration::from_secs(20));
    let said = tokio::task::spawn_blocking(wait).await.unwrap();
    assert_eq!(said, handover::LetGo::Released);

    // Only the screen can still be turned off.
    assert_eq!(code(&both.ask(home()).await), "taken_over");
    let locked = both.ask(lock()).await;
    assert_eq!(locked.outcome, Ending::Sent, "{locked:?}");
    handover::give(&both.server.store).unwrap();
    assert_eq!(code(&both.ask(home()).await), "locked");
    both.server.phone.show(app_in_front(APP));
    assert_eq!(both.ask(home()).await.outcome, Ending::Sent);
}

#[tokio::test]
async fn the_screen_can_be_turned_off_before_there_is_a_connection() {
    let both = both_with(Fake::default(), |store| {
        handover::take(store).unwrap();
    })
    .await;
    sleep(Duration::from_millis(200)).await;
    assert_eq!(both.server.phone.connections(), 0);
    let found = keeper::describe(&both.dir).await.unwrap();
    assert!(!found.connected && found.error.unwrap().contains("you have control"));
    let locked = both.ask(lock()).await;
    assert_eq!(locked.outcome, Ending::Sent, "{locked:?}");
}

#[tokio::test]
async fn a_command_that_leaves_stops_its_input() {
    let both = both(Fake::default()).await;
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    tokio::select! {
        answer = both.ask(long_text()) => panic!("{answer:?}"),
        () = async {
            in_use(&both.server.phone).await;
            sleep(Duration::from_millis(100)).await;
        } => {}
    }
    assert_eq!(both.ask(home()).await.outcome, Ending::Sent);
    assert!(!both.server.phone.is_held());
    let keys = both.server.phone.actions().len();
    assert!(keys < 700, "{keys}");
    assert!(both.logged().contains(&log("commands", "type", "unknown")));
    assert!(!handover::may_be_held(&both.dir));
}

#[tokio::test]
async fn only_one_command_gets_the_relay_notice_for_each_server_session() {
    for _ in 0..2 {
        let both = both(Fake::default()).await;
        let notice = |address| ToKeeper::RelayNotice {
            version: wire::VERSION.into(),
            address,
        };
        let mut elsewhere = both.address.clone();
        elsewhere.port += 1;
        assert!(matches!(
            both.hears(&notice(elsewhere)).await,
            FromKeeper::Refused(_)
        ));
        let here = notice(both.address.clone());
        let (one, two) = tokio::join!(both.hears(&here), both.hears(&here));
        assert!(matches!(
            (one, two),
            (
                FromKeeper::RelayNotice(true),
                FromKeeper::RelayNotice(false)
            ) | (
                FromKeeper::RelayNotice(false),
                FromKeeper::RelayNotice(true)
            )
        ));
        assert!(both.logged().is_empty());
    }
}

/// The server passes on whether a command wants times too.
#[tokio::test]
async fn keys_are_only_compared_for_a_command_that_asks_the_server_for_times() {
    use crate::control::tree::{Orientation, RawElement, RawTree};
    let both = both(Fake::default()).await;
    let phone = &both.server.phone;
    phone.show(Front::App("com.apple.calculator".into()));
    let key = |(i, name): (usize, char)| RawElement {
        name: Some(name.into()),
        frame: Some([
            100.0 * (i % 4) as f64,
            300.0 + 100.0 * (i / 4) as f64,
            80.0,
            80.0,
        ]),
        traits: Some(1),
        ..RawElement::default()
    };
    phone.shows(RawTree {
        size: Some((400.0, 800.0)),
        orientation: Some(Orientation::Portrait),
        app_name: Some("Calculator".into()),
        elements: "0123456789+=-*/%.".chars().enumerate().map(key).collect(),
        has_ended: true,
        ..RawTree::default()
    });
    for timing in [false, true, false] {
        let work = ToKeeper::Work {
            version: wire::VERSION.into(),
            address: both.address.clone(),
            request: Request::TapNamed {
                named: Named::only("5".into(), None),
                press: Press::Once,
                wait: Wait::Seen,
                show: false,
            },
            asked: None,
            timing,
        };
        let mut client = wire::connect(&both.dir).await.unwrap();
        wire::send(&mut client, &work, &[]).await.unwrap();
        let answer = loop {
            if let FromKeeper::Done(answer) = wire::receive(&mut client).await.unwrap().0 {
                break answer;
            }
        };
        assert_eq!(answer.outcome, Ending::Sent, "{answer:?}");
        assert_eq!(answer.skips.pad_clear.is_some(), timing);
    }
}

#[tokio::test]
async fn what_the_server_cannot_do_is_refused_at_once_and_says_why() {
    let both = both(Fake::default()).await;
    let work = |version: &str, address: Address| ToKeeper::Work {
        version: version.into(),
        address,
        request: home(),
        asked: None,
        timing: false,
    };
    let mut elsewhere = both.address.clone();
    elsewhere.port += 1;
    // At once: none of them waits for the command that runs meanwhile.
    let refusals = async {
        in_use(&both.server.phone).await;
        for (message, words) in [
            (work("0.0.1-1", both.address.clone()), "another version"),
            (work(wire::VERSION, elsewhere.clone()), "another iPhone"),
            (ToKeeper::Stop, "stop the server"),
        ] {
            let FromKeeper::Refused(why) = both.hears(&message).await else {
                panic!("it is not refused: {words}");
            };
            assert!(why.contains(words), "{why}");
        }
        // A newer one can ask for something that this server has never heard of.
        let unknown = json!({ "work": {
            "version": "99.0.0-1",
            "address": both.address,
            "request": { "do": "dance", "to": "music" },
        } });
        let mut client = wire::connect(&both.dir).await.unwrap();
        wire::send(&mut client, &unknown, &[]).await.unwrap();
        let (reply, _) = wire::receive(&mut client).await.unwrap();
        assert!(matches!(reply, FromKeeper::Refused(why) if why.contains("another version")));
        let stopped = keeper::stop(&both.dir).await.unwrap_err().to_string();
        assert!(stopped.contains("stop the server"), "{stopped}");
        let tabs = keeper::net(&both.dir, &both.address, &crate::cli::net::Ask::Tabs).await;
        assert!(tabs.unwrap_err().to_string().contains("ohand net"));
        let other = keeper::ask(&both.dir, &elsewhere, &home(), &|_| {}, &|| {}).await;
        assert!(other.unwrap_err().to_string().contains("another iPhone"));
    };
    tokio::select! {
        answer = both.ask(home_and_wait()) => panic!("they waited for it: {answer:?}"),
        () = refusals => {}
    }
    assert_eq!(both.server.phone.actions(), ["home"]);
}

#[tokio::test]
async fn steps_that_take_too_long_are_refused_before_the_first() {
    let both = both(Fake::default()).await;
    let long = both.ask(waits(50.0, 3)).await;
    assert_eq!((long.outcome, code(&long)), (Ending::NotSent, "invalid"));
    let why = long.reason.unwrap().message;
    assert!(
        why.contains("at least 150 seconds") && why.contains("at most 120"),
        "{why}"
    );
    let typed = Request::Batch {
        read: false,
        steps: vec![Step::Type {
            into: None,
            text: "가".repeat(4100),
            keyboard: None,
        }],
        capture: None,
        show: false,
    };
    assert_eq!(code(&both.ask(typed).await), "invalid");
    assert!(both.server.phone.actions().is_empty());
}

#[tokio::test]
async fn a_command_has_more_time_for_its_steps_than_an_agent() {
    let limits = Limits {
        batch: Duration::from_secs(1),
        ..quick()
    };
    let both = both_limited(folder(), Fake::default(), limits, |_| {}).await;
    let steps = vec![Step::Go { to: Go::Home }, Step::Wait { seconds: 1.5 }];
    let command = Request::Batch {
        read: false,
        steps,
        capture: None,
        show: false,
    };
    let told = both.ask(command).await;
    assert_eq!(told.outcome, Ending::Sent, "{told:?}");

    let pause = json!({ "action": "pause", "seconds": 0.6 });
    let steps = json!([{ "action": "home" }, pause, pause, pause]);
    let answer = both.server.batch(steps).await["structuredContent"].take();
    assert_eq!(answer["outcome"], "partly_sent", "{answer}");
    assert!(answer["done"].as_u64().unwrap() < 4, "{answer}");
}

#[tokio::test]
async fn commands_have_four_places_and_leave_the_others_to_agents() {
    let both = both(Fake::default()).await;
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let more = async {
        in_use(&both.server.phone).await;
        let waiting = async {
            let ask = || both.ask(home());
            let all = tokio::join!(ask(), ask(), ask(), ask(), ask());
            [all.0, all.1, all.2, all.3, all.4]
        };
        let agent = result(both.server.call("iphone_status", json!({})));
        tokio::join!(waiting, agent)
    };
    let text = Request::Type {
        text: "a".repeat(100),
        keyboard: Some(crate::cli::answer::Keyboard::English),
        keep_words: false,
        multiline: false,
        paste: false,
        capture: None,
        show: false,
    };
    let (typed, (waited, agent)) = tokio::join!(both.ask(text), more);
    assert_eq!(typed.outcome, Ending::Sent, "{typed:?}");
    let busy = waited.iter().filter(|a| code(a) == "busy").count();
    let sent = waited.iter().filter(|a| a.outcome == Ending::Sent).count();
    assert_eq!((busy, sent), (2, 3), "{waited:?}");
    assert_ne!(agent["isError"], true, "{agent}");
}

#[tokio::test]
async fn a_command_without_a_connection_holds_nobody_up() {
    let both = both(Fake::with(Trouble::Unreachable)).await;
    let answer = both.ask(home()).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::NotSent, "not_connected")
    );
    assert!(both.desk.live().working().is_none());
    assert!(both.logged().contains(&log("commands", "go", "not sent")));
}

#[tokio::test]
async fn a_server_that_stops_answers_its_commands() {
    let mut both = both(Fake::default()).await;
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let stop = async {
        in_use(&both.server.phone).await;
        sleep(Duration::from_millis(50)).await;
        both.server.stop.cancel();
        both.desk.close().await
    };
    let waits = async {
        in_use(&both.server.phone).await;
        both.ask(home()).await
    };
    let (typed, waited, released) = tokio::join!(both.ask(long_text()), waits, stop);
    assert_eq!((typed.outcome, code(&typed)), (Ending::Unknown, "stopped"));
    assert_eq!(
        (waited.outcome, code(&waited)),
        (Ending::NotSent, "stopped")
    );
    assert!(released && !both.server.phone.is_held());
    // It would wait that long for someone who did not leave.
    let ended = timeout(keeper::RECEIVING * 4 / 5, &mut both.answering).await;
    assert!(ended.is_ok(), "nobody is left");
}

/// `ohand update` relies on both: a server that starts while the owner has control
/// connects only once agents have it, and what is running shows.
#[tokio::test]
async fn a_new_server_connects_once_control_is_returned() {
    let take = |store: &Store| {
        store.take().unwrap();
    };
    let both = both_with(Fake::default(), take).await;
    let look = async || {
        let found = keeper::check(&both.dir, &both.address).await.unwrap();
        crate::cli::status::Status::of(found.unwrap(), Default::default())
    };
    let status = look().await;
    assert!(!status.connected);
    let store = Store::open(&both.dir).unwrap();
    crate::serve::handover::give(&store).unwrap();
    let connects = async {
        while !look().await.connected {
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(Duration::from_secs(30), connects).await.unwrap();
    assert!(look().await.reason.is_none());
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let busy = async {
        in_use(&both.server.phone).await;
        look().await
    };
    // Nothing here is about the end of the text, which takes half a minute.
    let status = tokio::select! {
        answer = both.ask(long_text()) => panic!("{answer:?}"),
        status = busy => status,
    };
    let status = serde_json::to_value(status).unwrap();
    assert_eq!(status["reason"]["code"], "in_use", "{status}");
}

/// The process ends with the last command when the iPhone did not answer. The next
/// command can come before it let go.
#[tokio::test]
async fn a_process_that_is_ending_does_not_use_the_iphone() {
    for has_next in [false, true] {
        let dir = &folder();
        let claim = keeper::claim(dir).unwrap().unwrap();
        let mut listener = Listener::open(dir).unwrap();
        let ends = async {
            let client = listener.accept().await.unwrap();
            drop(client);
            sleep(Duration::from_millis(200)).await;
            drop(listener);
            if !has_next {
                sleep(Duration::from_millis(200)).await;
                drop(claim);
                return;
            }
            let mut next = Listener::open(dir).unwrap();
            loop {
                let mut client = next.accept().await.unwrap();
                // Some only look whether anyone is there.
                if wire::receive::<Value>(&mut client).await.is_ok() {
                    let found = FromKeeper::Described(Found::new("saved", "next"));
                    return wire::send(&mut client, &found, &[]).await.unwrap();
                }
            }
        };
        let both = async { tokio::join!(keeper::describe(dir), ends) };
        let (found, ()) = timeout(Duration::from_secs(30), both).await.unwrap();
        assert_eq!(found, has_next.then(|| Found::new("saved", "next")));
        assert!(keeper::claim(dir).unwrap().is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Nobody waits long just to hear what is there.
#[tokio::test]
async fn a_process_that_never_ends_uses_the_iphone() {
    let dir = &folder();
    let _claim = keeper::claim(dir).unwrap().unwrap();
    let mut listener = Listener::open(dir).unwrap();
    let start = tokio::time::Instant::now();
    // The first one is cut off, and nobody answers the next one.
    let both = async {
        tokio::join!(keeper::describe(dir), async {
            drop(listener.accept().await.unwrap());
        })
    };
    let (found, ()) = timeout(Duration::from_secs(30), both).await.unwrap();
    assert_eq!(found, Some(Found::busy()));
    assert!(start.elapsed() < Duration::from_secs(12));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A picture that is under way still comes, so that the connection is quiet when it
/// is closed.
#[tokio::test]
async fn a_server_that_stops_lets_a_read_end() {
    // Drawing the fixture is not part of the in-flight read.
    crate::fake::full_size();
    let pace = crate::fake::Pace {
        front: Duration::ZERO,
        ready: Duration::ZERO,
        touch: Duration::ZERO,
        launch: Duration::ZERO,
        picture: Duration::from_millis(600),
        change: Duration::ZERO,
        settle: Duration::ZERO,
    };
    let both = both(Fake::at_pace(pace)).await;
    let stop = async {
        wait_while!(both.server.phone.looks() == 0);
        both.desk.close().await
    };
    let (seen, released) = tokio::join!(both.ask(Request::Screen), stop);
    assert_eq!(seen.outcome, Ending::Ok, "{seen:?}");
    assert!(seen.png.is_some() && released);
}

/// Both only looked, so the screen is compared or the app in front asked for again.
#[tokio::test]
async fn looking_does_not_make_the_picture_of_the_other_old() {
    let both = both(Fake::default()).await;
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let capture = both.server.look().await;
    let tapped = both.ask(tap()).await;
    assert_eq!(tapped.outcome, Ending::Sent, "{tapped:?}");
    let there = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    let late = both.server.outcome("iphone_tap", there).await;
    assert_eq!(late.0, "not_sent", "the command has tapped");

    let capture = both.server.look().await;
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let there = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    let tapped = both.server.outcome("iphone_tap", there).await;
    assert_eq!(tapped, ("sent".into(), false));
}

#[tokio::test]
async fn a_refused_tap_of_an_agent_leaves_the_picture_of_the_commands_alone() {
    let both = both(Fake::default()).await;
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let unknown = json!({ "name": "Pick", "screen": "unknown-1" });
    let refused = both.server.outcome("iphone_tap", unknown).await;
    assert_eq!(refused.0, "not_sent");
    let tapped = both.ask(tap()).await;
    assert_eq!(tapped.outcome, Ending::Sent, "{tapped:?}");
}

/// Agents on the same computer could open the owner's page.
#[tokio::test]
async fn the_page_does_not_quote_what_a_command_was_given() {
    let shown = |both: &Both| serde_json::to_string(&both.desk.live().events()).unwrap();
    let mine = both(Fake::default()).await;
    assert_eq!(mine.ask(Request::Screen).await.outcome, Ending::Ok);
    let typed = Request::Type {
        text: "hunter2 \u{1f351}".into(),
        keyboard: Some(crate::cli::answer::Keyboard::English),
        keep_words: false,
        multiline: false,
        paste: false,
        capture: None,
        show: false,
    };
    assert_eq!(mine.ask(typed).await.outcome, Ending::NotSent);
    let open = Request::Open {
        app: "Password".into(),
        show: false,
    };
    assert_eq!(code(&mine.ask(open).await), "app_not_found");
    let events = shown(&mine);
    for private in ["hunter2", "\u{1f351}", "Password", "com.apple"] {
        assert!(!events.contains(private), "{private}: {events}");
    }
    assert!(events.contains("No app has a name like this"), "{events}");

    let far = both(Fake::with(Trouble::Unreachable)).await;
    assert_eq!(code(&far.ask(home()).await), "not_connected");
    assert!(!shown(&far).contains("there is no iPhone"));
}

fn has_locked(both: &Both) -> bool {
    both.server.phone.actions().iter().any(|a| a == "lock")
}

/// A batch of an agent that waits for longer than the test.
fn agent_waits() -> Value {
    json!({ "steps": [{ "action": "home" }, { "action": "pause", "seconds": 10 }, { "action": "home" }] })
}

#[tokio::test]
async fn turning_the_screen_off_ends_a_batch_between_two_steps() {
    let both = both(Fake::default()).await;
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let lock_soon = async {
        wait_while!(both.server.phone.actions().is_empty());
        sleep(Duration::from_millis(300)).await;
        let locked = both.ask(lock()).await;
        assert_eq!(locked.outcome, Ending::Sent, "{locked:?}");
    };
    let steps = vec![
        Step::Go { to: Go::Home },
        Step::Wait { seconds: 30.0 },
        Step::Go { to: Go::Home },
    ];
    let mine = both.ask(Request::Batch {
        read: false,
        steps,
        capture: None,
        show: true,
    });
    let (answer, ()) = tokio::join!(mine, lock_soon);
    // The second step was not over, so nobody waited for it.
    assert_eq!((answer.outcome, answer.done), (Ending::Partial, Some(1)));
    let why = answer.reason.unwrap().message;
    assert!(why.contains("turned the screen off"), "{why}");
    assert_eq!(both.server.phone.actions(), ["home", "lock"]);
    assert!(!handover::may_be_held(&both.dir));
}

#[tokio::test]
async fn turning_the_screen_off_ends_the_batch_of_an_agent_too() {
    let both = both(Fake::default()).await;
    both.server.look().await;
    let lock_soon = async {
        wait_while!(both.server.phone.actions().is_empty());
        assert_eq!(both.ask(lock()).await.outcome, Ending::Sent);
    };
    let batch = result(both.server.call("iphone_batch", agent_waits()));
    let (answer, ()) = tokio::join!(batch, lock_soon);
    // The pause was not over, so nobody waited for it.
    assert_eq!(answer["structuredContent"]["done"], 1, "{answer}");
    let answer = answer.to_string();
    assert!(answer.contains("turned the screen off"), "{answer}");
    assert_eq!(both.server.phone.actions(), ["home", "lock"]);
}

#[tokio::test]
async fn turning_the_screen_off_has_a_place_of_its_own_before_the_others() {
    let both = both(Fake::default()).await;
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    let text = Request::Type {
        text: "a".repeat(100),
        keyboard: Some(crate::cli::answer::Keyboard::English),
        keep_words: false,
        multiline: false,
        paste: false,
        capture: None,
        show: false,
    };
    let more = async {
        in_use(&both.server.phone).await;
        let ask = || both.ask(home());
        let locks = async {
            wait_while!(both.desk.waiting() < 3);
            both.ask(lock()).await
        };
        tokio::join!(ask(), ask(), ask(), locks)
    };
    let (typed, (first, second, third, locked)) = tokio::join!(both.ask(text), more);
    assert_eq!(typed.outcome, Ending::Sent, "{typed:?}");
    assert_eq!(locked.outcome, Ending::Sent, "{locked:?}");
    for later in [first, second, third] {
        assert_eq!((later.outcome, code(&later)), (Ending::NotSent, "locked"));
    }
    assert!(has_locked(&both));

    // Nothing of it is left for the next batch.
    both.server.phone.show(app_in_front(APP));
    let next = Request::Batch {
        read: false,
        steps: vec![Step::Go { to: Go::Home }, Step::Wait { seconds: 0.1 }],
        capture: None,
        show: false,
    };
    let next = both.ask(next).await;
    assert_eq!(
        (next.outcome, next.done),
        (Ending::Sent, Some(2)),
        "{next:?}"
    );
}

#[tokio::test]
async fn an_input_that_was_let_go_leaves_no_mark_when_its_end_is_unknown() {
    let both = both(Fake::default()).await;
    assert_eq!(both.ask(Request::Screen).await.outcome, Ending::Ok);
    both.server.phone.trouble(Trouble::Silence);
    let steps = vec![Step::Go { to: Go::Home }, Step::Wait { seconds: 0.1 }];
    let answer = both.ask(Request::Batch {
        read: false,
        steps,
        capture: None,
        show: false,
    });
    let answer = answer.await;
    assert_eq!(answer.outcome, Ending::Unknown, "{answer:?}");
    assert!(!both.server.phone.is_held());
    assert!(!handover::may_be_held(&both.dir), "{answer:?}");
}

/// Two short presses of the Home button open the app switcher.
#[tokio::test]
async fn presses_of_the_home_button_are_never_close_together() {
    let both = both(Fake::default()).await;
    for _ in 0..2 {
        assert_eq!(both.ask(home()).await.outcome, Ending::Sent);
    }
    // Also of an agent after a command, and between two steps.
    both.server.look().await;
    let homes = json!({ "steps": [{ "action": "home" }, { "action": "home" }] });
    assert_eq!(both.server.outcome("iphone_batch", homes).await.0, "sent");
    let homes = Request::Batch {
        read: false,
        steps: vec![Step::Go { to: Go::Home }; 2],
        capture: None,
        show: false,
    };
    assert_eq!(both.ask(homes).await.outcome, Ending::Sent);
    let homes = both.server.phone.homes();
    assert_eq!(homes.len(), 6);
    for two in homes.windows(2) {
        let apart = two[1] - two[0];
        assert!(apart >= Duration::from_secs(1), "{apart:?}");
    }
}

#[tokio::test]
async fn an_agent_with_the_name_of_the_commands_is_told_apart() {
    let both = both(Fake::default()).await;
    assert_eq!(both.ask(home()).await.outcome, Ending::Sent);
    let caller = access::Caller {
        connection: both.server.id.clone(),
        app: "commands".into(),
    };
    let order = crate::serve::desk::Order::Open {
        app: APP.into(),
        link: None,
        then: crate::serve::desk::Then::Nothing,
    };
    both.desk.submit(caller, order).await;
    let events = both.desk.live().events();
    let who = |e: &crate::serve::live::Event| (e.agent.clone().unwrap(), e.is_command);
    let who: Vec<_> = events
        .iter()
        .filter(|e| e.input.is_some())
        .map(who)
        .collect();
    assert_eq!(who, [("commands".into(), true), ("commands".into(), false)]);
}

/// Only the answer of the server can say that nothing was sent.
#[tokio::test]
async fn a_command_that_is_stopped_before_its_turn_was_not_sent() {
    let both = both(Fake::with(Trouble::Slow)).await;
    let first = asks(&both.dir, &both.address, home());
    super::in_use(&both.server.phone).await;
    let stop = CancellationToken::new();
    let (asked, says) = (home(), |_: &str| {});
    let waits = keeper::ask_until(
        &stop,
        &both.dir,
        &both.address,
        &asked,
        Default::default(),
        &says,
        &|| {},
    );
    let stops = async {
        wait_while!(both.desk.waiting() == 0);
        stop.cancel();
    };
    let (answer, ()) = tokio::join!(waits, stops);
    let answer = answer.unwrap();
    assert_eq!(answer.outcome, Ending::NotSent, "{answer:?}");
    assert!(!first.is_finished());
    assert_eq!(first.await.unwrap().outcome, Ending::Sent);
    assert_eq!(both.server.phone.homes().len(), 1);
}

// --- The server takes over from the background process ---

type Keeping = tokio::task::JoinHandle<std::io::Result<()>>;

async fn background(phone: &Fake) -> (std::path::PathBuf, Address, Keeping) {
    let dir = folder();
    let address = address(&dir);
    let (at, to, phone) = (dir.clone(), address.clone(), phone.clone());
    let idle = Duration::from_secs(60);
    let keeping = tokio::spawn(async move { keeper::keep(&at, to, phone, idle).await });
    wait_while!(keeper::describe(&dir).await.is_none());
    (dir, address, keeping)
}

fn asks(
    dir: &std::path::Path,
    address: &Address,
    request: Request,
) -> tokio::task::JoinHandle<Told> {
    let (dir, address) = (dir.to_owned(), address.clone());
    tokio::spawn(async move {
        let asked = keeper::ask(&dir, &address, &request, &|_| {}, &|| {});
        asked.await.unwrap()
    })
}

#[tokio::test]
async fn a_server_that_starts_lets_a_command_end_and_gets_those_that_wait() {
    let phone = Fake::default();
    let (dir, address, keeping) = background(&phone).await;
    let screen = asks(&dir, &address, Request::Screen).await.unwrap();
    assert_eq!(screen.outcome, Ending::Ok);
    let text = Request::Type {
        text: "a".repeat(60),
        keyboard: Some(crate::cli::answer::Keyboard::English),
        keep_words: false,
        multiline: false,
        paste: false,
        capture: None,
        show: false,
    };
    let typing = asks(&dir, &address, text);
    in_use(&phone).await;
    let waiting = asks(&dir, &address, home());
    sleep(Duration::from_millis(100)).await;
    let _claim = keeper::take_over(&dir).await.unwrap();
    // It has the iPhone only after the other connection was closed.
    assert!(!phone.actions().contains(&"home".to_owned()));
    keeping.await.unwrap().unwrap();
    let typed = typing.await.unwrap();
    assert_eq!(typed.outcome, Ending::Sent, "{typed:?}");
    assert!(!waiting.is_finished());
    let both = both_in(dir, phone, |_| {}).await;
    let waited = waiting.await.unwrap();
    assert_eq!(waited.outcome, Ending::Sent, "{waited:?}");
    let homes = both.server.phone.actions();
    assert_eq!(homes.iter().filter(|a| *a == "home").count(), 1);
    assert_eq!(both.server.phone.connections(), 2);
    assert!(both.logged().contains(&log("commands", "go", "sent")));
}

/// Giving control back does not bring back what was asked for before the take, also when
/// that moved to the server meanwhile.
#[tokio::test]
async fn taking_control_works_while_the_server_takes_over() {
    // Also while another process keeps the settings locked.
    for is_locked in [false, true] {
        taken_while_the_server_takes_over(is_locked).await;
    }
}

async fn taken_while_the_server_takes_over(is_locked: bool) {
    let phone = Fake::default();
    let (dir, address, keeping) = background(&phone).await;
    let store = Store::open(&dir).unwrap();
    let running = asks(&dir, &address, home_and_wait());
    // The first press after a new connection waits.
    wait_while!(phone.actions().is_empty());
    let waiting = asks(&dir, &address, home());
    sleep(Duration::from_millis(100)).await;
    let server = {
        let dir = dir.clone();
        tokio::spawn(async move { keeper::take_over(&dir).await })
    };
    sleep(Duration::from_millis(300)).await;
    assert!(!server.is_finished(), "a command still runs");
    let kept = is_locked.then(|| store.lock(true).unwrap());
    let take = handover::take(&store).unwrap();
    assert_eq!(take.trouble.is_some(), is_locked);
    let asked = store.clone();
    let wait = move || handover::wait(&asked, &take, Duration::from_secs(20));
    let said = tokio::task::spawn_blocking(wait).await.unwrap();
    assert_eq!(said, handover::LetGo::Released);
    // It would have gone on for a minute.
    assert_eq!(code(&running.await.unwrap()), "taken_over");
    let _claim = server.await.unwrap().unwrap();
    keeping.await.unwrap().unwrap();
    drop(kept);
    handover::give(&store).unwrap();
    let both = both_in(dir, phone, |_| {}).await;
    let waited = waiting.await.unwrap();
    assert_eq!(
        (waited.outcome, code(&waited)),
        (Ending::NotSent, "taken_over")
    );
    assert_eq!(both.server.phone.actions(), ["home"], "only the first one");
}

#[tokio::test]
async fn a_command_that_takes_too_long_does_not_keep_the_server_from_starting() {
    let phone = Fake::default();
    let (dir, address, keeping) = background(&phone).await;
    let running = asks(&dir, &address, home_and_wait());
    sleep(Duration::from_millis(300)).await;
    let began = std::time::Instant::now();
    let _claim = keeper::take_over(&dir).await.unwrap();
    let took = began.elapsed();
    assert!((15..25).contains(&took.as_secs()), "{took:?}");
    keeping.await.unwrap().unwrap();
    assert_eq!(code(&running.await.unwrap()), "stopped");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Through the server and through the background process.
#[tokio::test]
async fn a_command_does_not_begin_once_the_owner_took_control() {
    let phone = Fake::default();
    let both = both(phone.clone()).await;
    phone.before_input(take_and_give(&both.server.store));
    let told = both.ask(home()).await;
    assert_eq!(phone.actions(), [""; 0]);
    assert_eq!((told.outcome, code(&told)), (Ending::NotSent, "taken_over"));

    let phone = Fake::default();
    let (dir, address, keeping) = background(&phone).await;
    let ask = async |request| asks(&dir, &address, request).await.unwrap();
    let store = Store::open(&dir).unwrap();
    let back = Request::Batch {
        read: false,
        steps: vec![crate::cli::answer::Move::Go { to: Go::Home }],
        capture: None,
        show: false,
    };
    for request in [home(), back] {
        phone.before_input(take_and_give(&store));
        let told = ask(request).await;
        assert_eq!(phone.actions(), [""; 0]);
        assert_eq!((told.outcome, code(&told)), (Ending::NotSent, "taken_over"));
        // It lets go of the iPhone, and gets ready again for the next one.
        wait_while!(phone.is_ready());
    }
    // The screen can be turned off all the same. The take may end the wait for the
    // answer, so how it ended is not always known.
    phone.before_input(take_and_give(&store));
    let told = ask(lock()).await;
    assert_eq!(phone.actions(), ["lock"], "{told:?}");
    keeper::stop(&dir).await.unwrap();
    keeping.await.unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Also while another process keeps the lock.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_state_stops_agents_and_not_the_owner() {
    for (is_unreadable, is_locked) in [(true, false), (false, true), (true, true)] {
        let both = both(Fake::default()).await;
        let steps = json!([
            { "action": "pause", "seconds": 10 },
            { "action": "tap", "x": 0.5, "y": 0.5 },
        ]);
        let capture = both.server.look().await;
        let batch = json!({ "steps": steps, "capture": capture, "show": false });
        let batch =
            is_unreadable.then(|| tokio::spawn(result(both.server.call("iphone_batch", batch))));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let _held = is_locked.then(|| both.server.store.lock(true).unwrap());
        let begin = std::time::Instant::now();
        if is_unreadable {
            let file = both.dir.join("state.json");
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
            assert_eq!(code(&both.ask(home()).await), "rules_unreadable");
        }
        let locked = both.ask(lock()).await;
        assert_eq!(locked.outcome, Ending::Sent, "{:?}", locked.reason);
        if let Some(batch) = batch {
            let batch = batch.await.unwrap();
            assert_ne!(batch["structuredContent"]["outcome"], "sent", "{batch}");
        }
        assert!(begin.elapsed() < Duration::from_secs(9));
        assert_eq!(both.server.phone.actions(), ["lock"]);
    }
}

/// Through the server and through the background process.
#[tokio::test(flavor = "multi_thread")]
async fn the_owner_stops_everything_while_another_process_keeps_the_lock() {
    for is_served in [true, false] {
        let phone = Fake::default();
        let (dir, address) = {
            let dir = folder();
            (dir.clone(), address(&dir))
        };
        let store = Store::open(&dir).unwrap();
        let (mut server, mut keeping) = (None, None);
        if is_served {
            server = Some(both(phone.clone()).await);
        } else {
            let (dir, address, phone) = (dir.clone(), address.clone(), phone.clone());
            let idle = Duration::from_secs(60);
            keeping = Some(tokio::spawn(async move {
                keeper::keep(&dir, address, phone, idle).await
            }));
        }
        let (dir, address, store) = match &server {
            Some(both) => (
                both.dir.clone(),
                both.address.clone(),
                both.server.store.clone(),
            ),
            None => (dir, address, store),
        };
        wait_while!(keeper::describe(&dir).await.is_none());
        let ask = |request| {
            let (dir, address) = (dir.clone(), address.clone());
            tokio::spawn(async move {
                let told = keeper::ask(&dir, &address, &request, &|_| {}, &|| {}).await;
                told.unwrap()
            })
        };
        let _serving = is_served.then(|| handover::serve(&store).unwrap());
        let held = store.lock(true).unwrap();
        let running = ask(Request::Batch {
            read: false,
            steps: vec![Step::Go { to: Go::Home }, Step::Wait { seconds: 30.0 }],
            capture: None,
            show: false,
        });
        wait_while!(phone.actions().is_empty());
        let (owner, begin) = (store.clone(), std::time::Instant::now());
        let said = tokio::task::spawn_blocking(move || {
            let take = handover::take(&owner).unwrap();
            assert!(take.trouble.is_some());
            handover::wait(&owner, &take, Duration::from_secs(20))
        });
        assert_eq!(said.await.unwrap(), handover::LetGo::Released);
        assert!(begin.elapsed() < Duration::from_secs(10));
        assert_eq!(code(&running.await.unwrap()), "taken_over");
        assert_eq!(code(&ask(home()).await.unwrap()), "taken_over");
        assert_eq!(phone.actions(), ["home"]);
        drop(held);
        assert!(handover::give(&store).unwrap());

        // Right before an input.
        let owner = store.clone();
        phone.before_input(move || {
            let _held = owner.lock(true).unwrap();
            assert!(handover::take(&owner).unwrap().trouble.is_some());
        });
        let told = ask(home()).await.unwrap();
        assert_eq!((told.outcome, code(&told)), (Ending::NotSent, "taken_over"));
        assert_eq!(phone.actions(), ["home"]);
        assert!(handover::give(&store).unwrap());
        let told = ask(home()).await.unwrap();
        assert_eq!(told.outcome, Ending::Sent, "{told:?}");
        if let Some(keeping) = keeping {
            keeper::stop(&dir).await.unwrap();
            keeping.await.unwrap().unwrap();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// What an agent does counts for `ohand state` too.
#[tokio::test]
async fn the_server_says_what_it_last_knew_about_the_screen() {
    let phone = Fake::default();
    let both = both(phone.clone()).await;
    let state = || async { keeper::state(&both.dir, &both.address).await.unwrap() };
    let done = keeper::ask(
        &both.dir,
        &both.address,
        &read(false, false),
        &|_| {},
        &|| {},
    )
    .await;
    assert_eq!(done.unwrap().outcome, Ending::Ok);
    let asked = phone.questions();
    let now = serde_json::to_value(state().await).unwrap();
    assert_eq!(now["place"], "app");
    assert_eq!(now["app"], "com.example.orchard");
    assert_eq!(now["covered_by"], Value::Null);
    assert_eq!(phone.questions(), asked);

    let store = Store::open(&both.dir).unwrap();
    handover::take(&store).unwrap();
    let now = serde_json::to_value(state().await).unwrap();
    assert_eq!(now["app"], "unknown");
    assert_eq!(now["reason"]["code"], "taken_over");
}

#[tokio::test]
async fn state_names_system_screens_without_repeating_their_text() {
    let phone = Fake::default();
    let both = both(phone.clone()).await;
    let state = || async { keeper::state(&both.dir, &both.address).await.unwrap() };
    for (title, value, description) in [
        ("제어 센터", "control_center", "Control Center"),
        (
            "Notification Center",
            "notification_center",
            "Notification Center",
        ),
        ("Siri", "siri", "Siri"),
        ("Permission", "alert", "an alert"),
        ("Unrecognized", "system", "something of iOS"),
    ] {
        let mut tree = keypad_tree();
        tree.app_name = Some(String::new());
        tree.elements[1].traits = Some(1 << 16);
        tree.elements[1].name = Some(title.into());
        if value == "alert" {
            tree.elements[0].name = Some("Allow".into());
            tree.elements[2].name = Some("Don’t Allow".into());
        }
        phone.shows(tree);
        let answer = both.ask(read(false, false)).await;
        assert_eq!(answer.outcome, Ending::Ok, "{answer:?}");
        let asked = phone.questions();
        let screen = state().await;
        assert_eq!(phone.questions(), asked);
        assert!(screen.text().contains(description), "{}", screen.text());
        let json = serde_json::to_value(screen).unwrap();
        assert_eq!(json["place"], "app");
        assert_eq!(json["covered_by"], value);
        assert!(!json.to_string().contains("Secret plan"));
    }

    // The owner opened the list by hand. The refusal alone can be kept.
    let mut cards = keypad_tree();
    cards.app_name = Some(" ".into());
    cards.elements[2].traits = Some(1 << 62);
    phone.shows(cards);
    let answer = both.ask(read(true, false)).await;
    assert_eq!(code(&answer), "app_switcher");
    assert!(answer.text.as_deref().unwrap_or_default().is_empty());
    assert!(answer.list.is_none());
    assert!(
        !serde_json::to_string(&answer)
            .unwrap()
            .contains("Secret plan")
    );
    let screen = state().await;
    assert!(screen.text().contains("app switcher"));
    let json = serde_json::to_value(screen).unwrap();
    assert_eq!(json["place"], "app_switcher");
    assert_eq!(json["app"], Value::Null);
    assert_eq!(json["keyboard"], "unknown");
    assert_eq!(json["orientation"], "unknown");
    assert!(!json.to_string().contains("Secret plan"));

    // A different caller cannot get a partial copy after the refusal.
    phone.shows(RawTree {
        app_name: Some(" ".into()),
        has_gaps: true,
        ..keypad_tree()
    });
    for tool in ["iphone_read_screen", "iphone_screenshot"] {
        let answer = result(both.server.call(tool, json!({}))).await;
        assert_eq!(answer["isError"], true);
        assert!(!answer.to_string().contains("Secret plan"));
    }
}

#[tokio::test]
async fn a_refused_change_of_the_monitored_root_updates_only_the_cover() {
    let phone = Fake::default();
    phone.monitors_screen();
    let both = both(phone.clone()).await;
    let state = || async { keeper::state(&both.dir, &both.address).await.unwrap() };
    for (title, expected) in [
        ("Control Center", "control_center"),
        ("알림 센터", "notification_center"),
        ("Siri", "siri"),
        ("Permission", "alert"),
        ("Other", "system"),
    ] {
        phone.covers_app(keypad_tree());
        let app = both.ask(read(false, false)).await;
        assert_eq!(app.outcome, Ending::Ok, "{app:?}");
        assert_eq!(state().await.covered_by, None);

        let mut tree = keypad_tree();
        tree.app_name = Some(" ".into());
        tree.elements[1].traits = Some(1 << 16);
        tree.elements[1].name = Some(title.into());
        if expected == "alert" {
            tree.elements[0].name = Some("Allow".into());
            tree.elements[2].name = Some("Don’t Allow".into());
        }
        phone.covers_app(tree);
        let refused = both.ask(read(true, false)).await;
        assert_eq!(code(&refused), "app_changed", "{refused:?}");
        assert!(refused.text.as_deref().unwrap_or_default().is_empty());
        assert!(refused.list.is_none());
        let questions = phone.questions();
        let json = serde_json::to_value(state().await).unwrap();
        assert_eq!(phone.questions(), questions);
        assert_eq!(json["app"], "com.example.orchard");
        assert_eq!(json["covered_by"], expected);
        assert_eq!(json["keyboard"], "unknown");
        assert_eq!(json["orientation"], "unknown");
        assert!(!json.to_string().contains("Secret plan"));
    }

    // The server's own read must also report the new cover to the keeper.
    let mut tree = keypad_tree();
    tree.app_name = Some(String::new());
    tree.elements[1].traits = Some(1 << 16);
    tree.elements[1].name = Some("Siri".into());
    phone.covers_app(tree);
    let answer = result(both.server.call("iphone_read_screen", json!({}))).await;
    assert_eq!(answer["isError"], true, "{answer}");
    assert!(!answer.to_string().contains("Secret plan"));
    assert_eq!(
        serde_json::to_value(state().await).unwrap()["covered_by"],
        "siri"
    );
}

/// Like it is without the server.
#[tokio::test]
async fn a_command_can_wait_for_an_element_while_the_server_runs() {
    let phone = Fake::default();
    let both = both(phone.clone()).await;
    let glance = |name: &str| Request::Glance {
        named: Named::only(name.into(), None),
    };
    let seen = both.ask(glance("Pick")).await;
    assert_eq!(seen.outcome, Ending::Ok, "{seen:?}");
    assert_eq!(
        seen.glance.unwrap().app.as_deref(),
        Some("com.example.orchard")
    );
    assert_eq!(code(&both.ask(glance("Nothing")).await), "not_found");
    let (tell, mut news) = tokio::sync::watch::channel(());
    both.ask(home()).await;
    let hearing = async {
        while timeout(Duration::from_millis(500), news.changed())
            .await
            .is_err()
        {
            phone.stops_moving();
        }
    };
    tokio::select! {
        heard = timeout(Duration::from_secs(10), hearing) => heard.expect("it hears nothing"),
        () = keeper::follow_moves(&both.dir, &both.address, tell) => unreachable!(),
    }
}

/// Agents get the same, by the same rules.
#[tokio::test]
async fn an_agent_hears_with_the_status_what_is_known_about_the_screen() {
    let phone = Fake::default();
    let both = both(phone.clone()).await;
    let status = async || result(both.server.call("iphone_status", json!({}))).await;
    let mut first = status().await;
    // The server is there before the connection to the iPhone is.
    let began = std::time::Instant::now();
    while first["structuredContent"]["status"] != "ready" {
        assert!(began.elapsed() < Duration::from_secs(30), "{first}");
        sleep(Duration::from_millis(20)).await;
        first = status().await;
    }
    let screen = &first["structuredContent"]["screen"];
    assert_eq!(screen["app"], "com.example.orchard");
    assert_eq!(screen["covered_by"], "unknown");
    result(both.server.call("iphone_read_screen", json!({}))).await;
    let questions = phone.questions();
    let second = status().await;
    assert_eq!(phone.questions(), questions + 1, "the one from before");
    let screen = &second["structuredContent"]["screen"];
    assert_eq!(screen["covered_by"], Value::Null);
    let said = second["content"][1]["text"].as_str().unwrap();
    assert_eq!(&serde_json::from_str::<Value>(said).unwrap(), screen);

    // It is no look.
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": 1 });
    let (outcome, _) = both.server.outcome("iphone_tap", tap).await;
    assert_eq!(outcome, "not_sent");

    // Nor for those who may not see the screen.
    let control = Rights {
        read: false,
        control: true,
    };
    let (_, tokens) = connect(&both.server.store, control, &both.server.site.resource());
    let call = both
        .server
        .call_as(Some(&tokens.access), "iphone_status", json!({}));
    let refused = call.send().await.unwrap();
    assert_eq!(refused.status(), 403);
    assert!(!refused.text().await.unwrap().contains("orchard"));

    let protect =
        |s: &mut crate::serve::state::State| s.protected.insert("com.example.orchard".into());
    both.server.store.update(protect).unwrap();
    let hidden = status().await;
    assert!(!hidden.to_string().contains("orchard"), "{hidden}");
}

/// The same rules as without a server, see [`crate::serve::guiding`].
#[tokio::test]
async fn commands_open_read_tap_and_scroll_settings_while_the_server_runs() {
    let phone = Fake::default();
    let mut tree = settings_tree();
    tree.elements[2].handle = Some(vec![7; 20]);
    phone.shows(tree);
    let both = both(phone).await;
    let store = &both.server.store;
    store.update(|s| s.guide(state::SETTINGS)).unwrap();
    let open = Request::Open {
        app: state::SETTINGS.into(),
        show: false,
    };
    assert_eq!(both.ask(open.clone()).await.outcome, Ending::Sent);
    let read = async || both.ask(self::read(false, false)).await;
    // More than once, because no tap ends it.
    for _ in 0..2 {
        let text = read().await.text.expect("the rows that are known");
        assert!(text.contains("General") && !text.contains("Somebody"));
        let tapped = both.ask(named("General", Some(&number(&text)))).await;
        assert_eq!(tapped.outcome, Ending::Sent, "{:?}", tapped.reason);
    }
    let mut last = number(&read().await.text.unwrap());
    for _ in 0..2 {
        let scroll = Request::SwipeRead {
            way: Way::Down,
            screen: last,
            show: false,
            read: true,
        };
        let scrolled = both.ask(scroll).await;
        assert_eq!(scrolled.outcome, Ending::Sent, "{:?}", scrolled.reason);
        let text = scrolled.screen.expect("the rows that are known");
        assert!(text.contains("General") && !text.contains("Somebody"));
        last = number(&text);
    }
    std::fs::write(both.dir.join("labs.json"), r#"["focus"]"#).unwrap();
    for _ in 0..2 {
        let named = Named::only("General".into(), None);
        let shown = both.ask(Request::Focus { named }).await;
        assert_eq!(shown.outcome, Ending::Sent, "{:?}", shown.reason);
    }
    assert!(read().await.text.is_some());

    // An agent did not open it.
    let refused = both.server.call("iphone_read_screen", json!({}));
    assert_eq!(result(refused).await["isError"], true);
    assert!(read().await.text.is_some());

    // The owner gave control back in it.
    store.update(|s| s.take()).unwrap();
    assert_eq!(read().await.outcome, Ending::Failed);
    store.update(|s| s.give()).unwrap();
    sleep(Duration::from_secs(1)).await;
    let text = read().await.text.expect("the owner gave control back");
    let tapped = both.ask(named("General", Some(&number(&text)))).await;
    assert_eq!(tapped.outcome, Ending::Sent, "{:?}", tapped.reason);

    // Any other input leaves it.
    assert_eq!(both.ask(home()).await.outcome, Ending::Sent);
    both.server.phone.show(app_in_front(state::SETTINGS));
    assert_eq!(read().await.outcome, Ending::Failed);
}

/// The owner sees the same, and the page asks the iPhone for nothing.
#[tokio::test]
async fn the_page_shows_what_was_last_seen() {
    let phone = Fake::default();
    let both = both(phone.clone()).await;
    let store = both.server.store.clone();
    let window = window_of(phone.clone(), store.clone(), both.desk.clone()).await;
    let nothing = window.until(|now| now["control"] == "agent").await;
    assert_eq!(nothing["screen"]["place"], "unknown");
    result(both.server.call("iphone_read_screen", json!({}))).await;
    let questions = phone.questions();
    let app = "com.example.orchard";
    let seen = window.until(|now| now["screen"]["app"] == app).await;
    assert_eq!(seen["screen"]["covered_by"], Value::Null);
    assert!(seen["screen"]["age_ms"].is_u64());
    assert_eq!(phone.questions(), questions);

    store.update(|s| s.protected.insert(app.into())).unwrap();
    let now = window.until(|now| now["screen"]["app"] != app).await;
    assert_eq!(now["screen"]["place"], "unknown");
    result(both.server.call("iphone_status", json!({}))).await;
    let hidden = window.until(|now| now["screen"]["app"] == "hidden").await;
    assert_eq!(hidden["screen"]["at"], "unknown");

    let take = window.post("/take").header("Origin", &window.origin);
    assert_eq!(take.send().await.unwrap().status(), 204);
    let taken = window.until(|now| now["control"] == "owner").await;
    assert_eq!(taken["screen"]["place"], "unknown");
}
