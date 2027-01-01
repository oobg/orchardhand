//! The whole server on a loopback address, which only tests can use, with a
//! fake iPhone behind it.

use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use url::Url;

use super::{
    access::{Access, Caller, Need},
    desk::{Answer, Hidden, Move, Order, Then, about_the_one_in_use},
    live::Live,
    state::{ACCESS_TOKEN_LIFE, APPROVAL_LIFE, Tokens, temporary},
    *,
};
use crate::{
    cli::{saved::Address, setup::words::Language},
    control::{
        App, Asks, Direction, Front, Outcome, Power, Press,
        keys::Layout,
        tree::{Orientation, RawElement, RawTree},
        watching::{Film, VideoFrame},
    },
    elements::{Named, Part},
    fake::{Fake, SLOW, Trouble},
    phone::Point,
};

mod batch;
mod commands;
mod fixed_check;
mod gates;
pub(crate) mod invite;
mod logins;
mod presets;
mod receipt;
mod speed;
mod times;
mod typing;
mod voice;
mod welcome;

const NAME: &str = "orchard.example.ts.net";
const APP: &str = "com.example.orchard";
const VAULT: &str = "com.apple.Passwords";

fn quick() -> Limits {
    Limits {
        queue: Duration::from_secs(10),
        event: Duration::from_secs(1),
        ..Limits::default()
    }
}

fn app_in_front(bundle_id: &str) -> Front {
    Front::App(bundle_id.into())
}

struct Server {
    site: Site,
    address: SocketAddr,
    phone: Fake,
    store: Store,
    feed: Feed,
    voice: Voice,
    /// A connection with all permissions.
    id: String,
    tokens: Tokens,
    stop: CancellationToken,
    done: tokio::task::JoinHandle<()>,
}

async fn start(phone: Fake) -> Server {
    start_with(phone, tailnet::allow).await
}

async fn start_with(phone: Fake, allow: fn(IpAddr, IpAddr) -> bool) -> Server {
    let store = temporary();
    let desk = desk_for(&phone, store.clone());
    start_at(phone, allow, store, desk, None).await
}

async fn start_at(
    phone: Fake,
    allow: fn(IpAddr, IpAddr) -> bool,
    store: Store,
    desk: Desk,
    address_of: Option<Address>,
) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let sites = sites(address, &[NAME.into()], Trust::Nothing).unwrap();
    let site = sites[0].clone();
    let (id, tokens) = connect(&store, Rights::ALL, &site.resource());
    let stop = CancellationToken::new();
    let feed = Feed::new(store.dir(), stop.clone()).that_knows_all();
    let voice = Voice::new(store.clone(), address_of, feed.clone(), stop.clone());
    let (runs, asked) = (store.dir().into(), voice.clone());
    let app = app(sites, desk, store.clone(), feed.clone(), runs, asked);
    let listener = TailnetOnly {
        listener,
        allow,
        only: None,
    };
    let done = tokio::spawn(connections::serve(listener, None, app, stop.clone()));
    Server {
        site,
        address,
        phone,
        store,
        feed,
        voice,
        id,
        tokens,
        stop,
        done,
    }
}

fn desk_for(phone: &Fake, access: impl Access) -> Desk {
    let phone = phone.clone();
    Desk::open(move || phone.clone(), Arc::new(access), quick(), None).unwrap()
}

pub(super) fn connect(store: &Store, rights: Rights, resource: &str) -> (String, Tokens) {
    let (now, resource) = (store.now(), resource.to_owned());
    store
        .update(|s| s.connect(now, "Test".into(), "test".into(), rights, resource))
        .unwrap()
}

/// Shared, because making one is slow. Every request gets a new connection: a kept
/// one would belong to the test that opened it.
fn http() -> reqwest::Client {
    static CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .pool_max_idle_per_host(0)
            .build()
            .unwrap()
    });
    CLIENT.clone()
}

impl Server {
    /// A tool call the way MCP 2026-07-28 sends it.
    fn call(&self, tool: &str, arguments: Value) -> reqwest::RequestBuilder {
        self.call_as(Some(&self.tokens.access), tool, arguments)
    }

    fn call_as(
        &self,
        token: Option<&str>,
        tool: &str,
        arguments: Value,
    ) -> reqwest::RequestBuilder {
        let params = json!({ "name": tool, "arguments": arguments });
        self.modern(token, "tools/call", params)
            .header("Mcp-Name", tool)
    }

    fn modern(
        &self,
        token: Option<&str>,
        method: &str,
        mut params: Value,
    ) -> reqwest::RequestBuilder {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        let request = self
            .post(method, params)
            .header("MCP-Protocol-Version", "2026-07-28")
            .header("Mcp-Method", method);
        match token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    fn post(&self, method: &str, params: Value) -> reqwest::RequestBuilder {
        http()
            .post(self.site.resource())
            .header("Accept", "application/json, text/event-stream")
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
    }

    async fn outcome(&self, tool: &str, arguments: Value) -> (String, bool) {
        let result = result(self.call(tool, arguments)).await;
        let outcome = result["structuredContent"]["outcome"].as_str();
        let outcome = outcome.unwrap_or_else(|| panic!("{result}")).to_owned();
        (outcome, result["isError"] == true)
    }

    /// The HTTP status and login challenge of a tool call.
    async fn refusal(&self, token: Option<&str>, tool: &str) -> (u16, String) {
        let arguments = json!({ "x": 0.5, "y": 0.5, "capture": 1 });
        let response = self.call_as(token, tool, arguments).send().await.unwrap();
        let challenge = response.headers().get("WWW-Authenticate");
        let challenge = challenge.map_or("", |c| c.to_str().unwrap()).to_owned();
        (response.status().as_u16(), challenge)
    }

    /// Takes a screenshot and returns its number.
    async fn look(&self) -> u64 {
        let look = result(self.call("iphone_screenshot", json!({}))).await;
        let about = look["content"][1]["text"].as_str();
        let about = about.unwrap_or_else(|| panic!("{look}"));
        let number = about.strip_prefix("Capture ").unwrap();
        number.split('.').next().unwrap().parse().unwrap()
    }

    /// Looks first and then taps.
    async fn tap(&self) -> (String, bool) {
        let capture = self.look().await;
        let tap = json!({ "x": 0.5, "y": 0.25, "capture": capture, "show": false });
        self.outcome("iphone_tap", tap).await
    }

    fn assert_untouched(&self) {
        assert!(self.phone.actions().is_empty());
    }
}

/// The JSON-RPC result, from a JSON or an event stream answer.
async fn result(request: reqwest::RequestBuilder) -> Value {
    let response = request.send().await.unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert!(status.is_success(), "{status}: {body}");
    let mut message = rpc_message(&body).unwrap_or_else(|| panic!("no message in {body:?}"));
    assert!(message["error"].is_null(), "{message}");
    message["result"].take()
}

fn rpc_message(body: &str) -> Option<Value> {
    let message = body
        .lines()
        .map(|line| line.strip_prefix("data:").unwrap_or(line).trim())
        .find(|line| line.starts_with('{'))?;
    serde_json::from_str(message).ok()
}

const TOOLS: [&str; 14] = [
    "iphone_answer_request",
    "iphone_batch",
    "iphone_draft_skill",
    "iphone_enter_text",
    "iphone_names",
    "iphone_next_request",
    "iphone_open_app",
    "iphone_propose_note",
    "iphone_read_screen",
    "iphone_screenshot",
    "iphone_scroll",
    "iphone_status",
    "iphone_tap",
    "iphone_wait_event",
];

fn images(answer: &Value) -> usize {
    let content = answer["content"].as_array().unwrap();
    content.iter().filter(|c| c["type"] == "image").count()
}

/// Arguments for opening an app, which needs no screenshot.
fn open_app() -> Value {
    json!({ "app": APP })
}

fn names(list: &Value) -> Vec<&str> {
    let tools = list["tools"].as_array().unwrap();
    let mut names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    names
}

/// In characters. There is a little room for one or two more tools.
const TOOLS_AT_MOST: usize = 22_500;

/// Every agent reads all of this before it does anything, in each new chat.
#[tokio::test]
async fn an_agent_does_not_have_to_read_much_before_it_begins() {
    const INSTRUCTIONS_AT_MOST: usize = 2_200;
    let server = start(Fake::default()).await;
    let ask = |method| result(server.modern(Some(&server.tokens.access), method, json!({})));
    let found = ask("server/discover").await;
    let instructions = found["instructions"].as_str().unwrap().chars().count();
    let list = ask("tools/list").await;
    let tools = list["tools"].as_array().unwrap();
    let size = |tool: &Value| tool.to_string().chars().count();
    let all: usize = tools.iter().map(size).sum();
    println!("{all} characters of tools and {instructions} of instructions");
    let mut sizes: Vec<_> = tools
        .iter()
        .map(|t| (size(t), t["name"].as_str().unwrap()))
        .collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    assert!(
        all <= TOOLS_AT_MOST && instructions <= INSTRUCTIONS_AT_MOST,
        "Agents have to read {all} characters of tools (at most {TOOLS_AT_MOST}) and {instructions} \
         of instructions (at most {INSTRUCTIONS_AT_MOST}). Say it shorter: leave out what the \
         answer says anyway, say what several tools have in common once in INSTRUCTIONS, and \
         move what is only for people to docs/serve.md. Never shorten a safety rule. If a new tool \
         needs the room, raise the number here and say so in the PR. The largest: {:?}",
        &sizes[..5]
    );
    for tool in tools {
        assert!(tool["outputSchema"].is_null(), "{tool}");
        let input = tool["inputSchema"].to_string();
        let is_there = |what: &str| input.contains(what);
        assert!(
            !is_there("$schema") && !is_there("\"format\":\""),
            "{input}"
        );
        assert_eq!(tool["inputSchema"]["type"], "object");
    }

    // Only what ohand notices. Another one still gets an answer that says why.
    let is_waiting = |tool: &&Value| tool["name"] == "iphone_wait_event";
    let wait = tools.iter().find(is_waiting).unwrap();
    let event = &wait["inputSchema"]["properties"]["event"];
    let kinds = event["enum"].as_array().unwrap();
    let kinds: Vec<_> = kinds.iter().map(|kind| kind.as_str().unwrap()).collect();
    let about = event["description"].as_str().unwrap();
    assert!(kinds.iter().all(|kind| about.contains(kind)), "{about}");
    let known = crate::notices::Kind::ALL.into_iter();
    let known = known.filter(|kind| !kind.is_for_hooks());
    assert_eq!(kinds, known.map(|kind| kind.name()).collect::<Vec<_>>());
}

#[tokio::test]
async fn works_with_the_current_protocol() {
    let server = start(Fake::default()).await;
    let found =
        result(server.modern(Some(&server.tokens.access), "server/discover", json!({}))).await;
    assert!(found["instructions"].as_str().unwrap().contains("unknown"));
    assert_eq!(
        names(&result(server.modern(Some(&server.tokens.access), "tools/list", json!({}))).await),
        TOOLS
    );

    let picture = result(server.call("iphone_screenshot", json!({}))).await;
    assert_eq!(picture["content"][0]["mimeType"], "image/png");
    let about = picture["content"][1]["text"].as_str().unwrap();
    assert_eq!(about, format!("Capture 1. App in front: {APP}"));
    let status = result(server.call("iphone_status", json!({}))).await;
    assert_eq!(status["content"][0]["text"], "ready");
    assert!(server.phone.actions().is_empty(), "looking changes nothing");

    // Each answer brings the capture for the next action.
    let mut capture = 1;
    for (tool, mut arguments) in [
        ("iphone_tap", json!({ "x": 0.5, "y": 0.25 })),
        ("iphone_scroll", json!({ "direction": "down" })),
        (
            "iphone_enter_text",
            json!({ "text": "hi", "keyboard": "english" }),
        ),
        ("iphone_open_app", json!({ "app": "com.example.other" })),
    ] {
        arguments["capture"] = capture.into();
        let done = result(server.call(tool, arguments)).await;
        assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
        assert_eq!(done["content"][1]["type"], "image", "{tool}");
        capture += 1;
        assert_eq!(done["structuredContent"]["capture"], capture, "{tool}");
    }
    assert_eq!(
        server.phone.actions(),
        [
            "down 0.5 0.25",
            "up 0.5 0.25",
            "down 0.5 0.7",
            "up 0.5 0.35",
            "key 11",
            "key 12",
            "open com.example.other"
        ]
    );
    assert_eq!(server.phone.connections(), 1, "one connection for all");
}

#[tokio::test]
async fn works_with_older_clients_without_a_session() {
    let server = start(Fake::default()).await;
    let token = &server.tokens.access;
    let hello = json!({
        "protocolVersion": "2025-06-18",
        "capabilities": {},
        "clientInfo": { "name": "old", "version": "1" },
    });
    let response = server
        .post("initialize", hello.clone())
        .send()
        .await
        .unwrap();
    assert!(response.headers().get("mcp-session-id").is_none());
    let hello = result(server.post("initialize", hello).bearer_auth(token)).await;
    assert_eq!(hello["protocolVersion"], "2025-06-18");
    let old = |method, params| {
        server
            .post(method, params)
            .bearer_auth(token)
            .header("MCP-Protocol-Version", "2025-06-18")
    };
    assert_eq!(names(&result(old("tools/list", json!({}))).await), TOOLS);
    let open = json!({ "name": "iphone_open_app", "arguments": open_app() });
    let open = result(old("tools/call", open)).await;
    assert_eq!(open["structuredContent"]["outcome"], "sent");
    assert_eq!(server.phone.actions(), [format!("open {APP}")]);
}

#[tokio::test]
async fn only_accepts_its_own_host_and_origin() {
    let server = start(Fake::default()).await;
    let port = server.address.port();
    let tap = || server.call("iphone_tap", json!({ "x": 0.5, "y": 0.5, "capture": 1 }));
    let status = async |name: &str, value: String| {
        let response = tap().header(name, value).send().await.unwrap();
        response.status().as_u16()
    };
    for host in [
        "evil.example".to_owned(),
        format!("evil.example:{port}"),
        format!("localhost:{port}"),
        format!("192.168.0.2:{port}"),
        format!("{NAME}.evil.example:{port}"),
        "127.0.0.1".into(),
        format!("127.0.0.1:{}", port ^ 1),
        NAME.into(),
    ] {
        assert_eq!(status("Host", host.clone()).await, 403, "{host}");
    }
    for origin in [
        "null".to_owned(),
        "http://evil.example".into(),
        format!("http://evil.example:{port}"),
        format!("https://127.0.0.1:{port}"),
        "http://127.0.0.1".into(),
        format!("http://127.0.0.1:{}", port ^ 1),
        format!("http://localhost:{port}"),
        "nonsense".into(),
    ] {
        assert_eq!(status("Origin", origin.clone()).await, 403, "{origin}");
    }
    server.assert_untouched();

    assert_eq!(status("Origin", server.site.0.clone()).await, 200);
    // Its other name is fine too, but this token is not for it.
    assert_eq!(status("Host", format!("{NAME}:{port}")).await, 401);
}

#[test]
fn extra_names_cannot_widen_the_host_check() {
    let address = SocketAddr::from(([100, 64, 0, 1], 7717));
    for bad in ["", "*", "http://a", "a:80", "a/b", "a b", "user@a"] {
        assert!(
            sites(address, &[bad.into()], Trust::Nothing).is_err(),
            "{bad:?}"
        );
    }
    let names = ["Orchard".to_owned()];
    let site = |s: &str| Site(s.into());
    assert_eq!(
        sites(address, &names, Trust::Nothing).unwrap(),
        [site("http://100.64.0.1:7717"), site("http://orchard:7717")]
    );
    assert_eq!(
        sites(address, &names, Trust::Public).unwrap(),
        [site("https://orchard:7717")]
    );
}

#[tokio::test]
async fn hangs_up_on_anyone_outside_the_tailnet() {
    // Loopback stands in for a LAN computer that reached the Tailscale address.
    let server = start_with(Fake::default(), |peer, _| tailnet::in_range(peer)).await;
    let tap = server.call("iphone_tap", json!({ "x": 0.5, "y": 0.5 }));
    assert!(tap.send().await.is_err());
    server.assert_untouched();
}

#[tokio::test]
async fn does_not_answer_on_other_addresses_of_this_computer() {
    let server = start(Fake::default()).await;
    let others: Vec<IpAddr> = tailnet::local_addresses()
        .unwrap()
        .into_iter()
        .map(|l| l.ip)
        .filter(|ip| ip.is_ipv4() && !ip.is_loopback())
        .collect();
    // A laptop can be offline. The CI machines never are.
    assert!(!others.is_empty() || std::env::var_os("CI").is_none());
    for ip in others {
        let connection = TcpStream::connect((ip, server.address.port()));
        let connection = timeout(Duration::from_secs(3), connection).await;
        assert!(!matches!(connection, Ok(Ok(_))), "a LAN address answered");
    }
}

#[tokio::test]
async fn says_whether_an_action_was_sent_and_never_repeats_it() {
    let taps = async |trouble, outcome: &str, touched: bool| {
        let server = start(Fake::default()).await;
        let capture = server.look().await;
        server.phone.trouble(trouble);
        let tap = json!({ "x": 0.5, "y": 0.25, "capture": capture, "show": false });
        let got = server.outcome("iphone_tap", tap).await;
        assert_eq!(got, (outcome.to_owned(), true));
        // Time for a retry that must not come.
        sleep(Duration::from_millis(200)).await;
        let downs = |a: &String| a.starts_with("down");
        let downs = server.phone.actions().iter().filter(|a| downs(a)).count();
        assert_eq!(downs, usize::from(touched), "{trouble:?}");
        if trouble != Trouble::AfterAction {
            assert!(!server.phone.is_held(), "{trouble:?}");
        }
    };
    tokio::join!(
        taps(Trouble::BeforeAction, "not_sent", false),
        taps(Trouble::AfterAction, "unknown", true),
        taps(Trouble::Silence, "unknown", true),
        async {
            let server = start(Fake::with(Trouble::Unreachable)).await;
            let got = server.outcome("iphone_open_app", open_app()).await;
            assert_eq!(got, ("not_sent".to_owned(), true));
            server.assert_untouched();
        }
    );
}

#[tokio::test]
async fn says_that_only_apps_get_no_answer() {
    let phone = Fake::with(Trouble::Apps);
    let store = temporary();
    let limits = Limits {
        open: Duration::from_millis(300),
        ..quick()
    };
    let from = phone.clone();
    let desk = Desk::open(move || from.clone(), Arc::new(store.clone()), limits, None).unwrap();
    let server = start_at(phone, tailnet::allow, store, desk, None).await;
    let capture = server.look().await;
    let open = json!({ "app": "com.example.other", "capture": capture });
    let opened = result(server.call("iphone_open_app", open)).await;
    assert_eq!(opened["structuredContent"]["outcome"], "unknown");
    assert!(opened.to_string().contains("Restarting"), "{opened}");
    let status = result(server.call("iphone_status", json!({}))).await;
    let said = status["content"][0]["text"].as_str().unwrap();
    assert!(
        said.contains("not when it is asked to open an app"),
        "{said}"
    );
    server.phone.trouble(Trouble::None);
    server.look().await;
    let open = json!({ "app": "com.example.other" });
    result(server.call("iphone_open_app", open)).await;
    let status = result(server.call("iphone_status", json!({}))).await;
    assert_eq!(status["content"][0]["text"], "ready");
}

/// The first status that does not say that it still connects, which a slow computer can
/// do for a while.
async fn status_after_connecting(server: &Server) -> Value {
    let status = async {
        loop {
            let status = result(server.call("iphone_status", json!({}))).await;
            if status["structuredContent"]["iphone"]["cause"]["code"] != "connecting" {
                return status;
            }
            sleep(Duration::from_millis(20)).await;
        }
    };
    let status = timeout(Duration::from_secs(30), status).await;
    status.expect("it still connects after 30 seconds")
}

#[tokio::test]
async fn the_status_says_what_would_stop_a_task_and_touches_nothing() {
    let server = start(Fake::default()).await;
    let iphone = async || {
        let status = result(server.call("iphone_status", json!({}))).await;
        status["structuredContent"]["iphone"].clone()
    };
    let unknown = status_after_connecting(&server).await;
    let unknown = &unknown["structuredContent"]["iphone"];
    assert_eq!(
        (&unknown["connected"], &unknown["locked"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(
        (&unknown["battery"], &unknown["way"]),
        (&json!("unknown"), &json!("unknown"))
    );
    assert_eq!(unknown["stops"], json!([]));
    assert!(
        unknown["answered_ms_ago"].as_u64().unwrap() < 5000,
        "{unknown}"
    );

    server.phone.power(Power {
        percent: Some(12),
        charging: Some(false),
    });
    server.phone.show(Front::Locked);
    let looks = server.phone.looks();
    let bad = iphone().await;
    assert_eq!(
        (&bad["battery"], &bad["charging"]),
        (&json!(12), &json!(false))
    );
    assert_eq!(bad["stops"], json!(["locked", "low_battery"]));
    assert_eq!(bad["cause"]["code"], "locked");
    assert!(server.phone.actions().is_empty());
    assert_eq!(
        (server.phone.looks(), server.phone.preparations()),
        (looks, 0)
    );

    // Which protected app is in front is not said, only that it is one.
    server.store.update(|s| s.protect(VAULT.into())).unwrap();
    server.phone.show(app_in_front(VAULT));
    let status = result(server.call("iphone_status", json!({}))).await;
    assert!(!status.to_string().contains(VAULT), "{status}");
}

#[tokio::test]
async fn a_screenshot_waits_for_the_user_to_unlock_the_iphone() {
    let server = start(Fake::default()).await;
    server.phone.show(Front::Locked);
    let looks = server.phone.looks();
    let reply = result(server.call("iphone_screenshot", json!({}))).await;
    assert_eq!(reply["isError"], true, "{reply}");
    assert!(reply.to_string().contains("is locked"), "{reply}");
    assert_eq!(images(&reply), 0);
    assert_eq!(server.phone.looks(), looks);
    server.phone.show(Front::Home);
    server.look().await;
}

#[tokio::test]
async fn the_status_of_an_iphone_that_is_not_there_says_why_without_the_message() {
    let (phone, store) = (Fake::with(Trouble::Unreachable), temporary());
    let limits = Limits {
        queue: Duration::from_secs(1),
        ..quick()
    };
    let (used, access) = (phone.clone(), Arc::new(store.clone()));
    let desk = Desk::open(move || used.clone(), access, limits, None).unwrap();
    let server = start_at(phone, tailnet::allow, store, desk, None).await;
    let status = status_after_connecting(&server).await;
    let iphone = &status["structuredContent"]["iphone"];
    assert_eq!(iphone["stops"], json!(["unreachable"]));
    assert_eq!(iphone["answered_ms_ago"], "unknown");
    assert_eq!(iphone["cause"]["code"], "unknown");
    assert!(iphone["cause"]["next"].is_string(), "{iphone}");
    assert!(
        !status.to_string().contains("there is no iPhone"),
        "{status}"
    );
    // An agent can pass this on. It never gets the message itself.
    for (tool, arguments) in [
        ("iphone_screenshot", json!({})),
        ("iphone_open_app", open_app()),
    ] {
        let refused = result(server.call(tool, arguments)).await;
        assert_eq!(refused["isError"], true);
        let said = refused.to_string();
        assert!(said.contains("Tell the user: "), "{said}");
        assert!(said.contains("the computer that runs ohand"), "{said}");
        assert!(!said.contains("there is no iPhone"), "{said}");
    }
}

#[tokio::test]
async fn an_unknown_result_needs_a_new_look() {
    let server = start(Fake::with(Trouble::Silence)).await;
    let capture = server.look().await;
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    assert_eq!(server.outcome("iphone_tap", tap.clone()).await.0, "unknown");
    let before = server.phone.actions();
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "not_sent");
    assert_eq!(server.phone.actions(), before);
}

#[tokio::test]
async fn a_point_off_the_screen_is_not_sent() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    let tap = json!({ "x": 200, "y": 300, "capture": capture });
    let got = server.outcome("iphone_tap", tap).await;
    assert_eq!(got, ("not_sent".to_owned(), true));
    server.assert_untouched();
}

#[tokio::test]
async fn an_action_needs_the_newest_capture_of_the_same_agent_and_app() {
    let server = start(Fake::default()).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    let refused = async |token: &str, capture: u64| {
        let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
        let result = result(server.call_as(Some(token), "iphone_tap", tap)).await;
        assert_eq!(result["structuredContent"]["outcome"], "not_sent");
        server.assert_untouched();
    };
    let mine = &server.tokens.access;
    refused(mine, 0).await;
    refused(mine, 1).await;
    let old = server.look().await;
    let new = server.look().await;
    refused(mine, old).await;
    refused(&other.access, new).await;
    server.phone.show(app_in_front("com.example.other"));
    refused(mine, new).await;
    server.phone.show(Front::Locked);
    refused(mine, new).await;
    // Each capture is good for one input, also without a picture of the result.
    server.phone.show(app_in_front(APP));
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": new, "show": false });
    assert_eq!(server.outcome("iphone_tap", tap.clone()).await.0, "sent");
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "not_sent");
    assert_eq!(server.phone.actions().len(), 2);
}

#[tokio::test]
async fn rejects_huge_requests() {
    let server = start(Fake::default()).await;
    let text = "a".repeat(MAX_BODY + 1);
    let request = server.call("iphone_enter_text", json!({ "text": text }));
    // The server may hang up before everything is sent.
    if let Ok(response) = request.send().await {
        assert_eq!(response.status(), 413);
    }
    server.assert_untouched();
}

/// No accounts, only who has control.
#[derive(Clone, Default)]
pub(super) struct Switch {
    taken: Arc<AtomicBool>,
    takes: Arc<AtomicU64>,
    /// What the desk said after each take.
    let_go: Arc<Mutex<Vec<(u64, bool)>>>,
    /// The owner takes control when that many more apps were checked.
    take_after: Arc<AtomicU64>,
    /// That many checks later, whether an app is protected cannot be read once.
    unreadable_after: Arc<AtomicU64>,
    log: Arc<Mutex<Vec<String>>>,
    /// The next entry of the log waits for this.
    before_log: Arc<Mutex<Option<std::sync::mpsc::Receiver<()>>>>,
}

impl Switch {
    pub(super) fn take_after(&self, checks: u64) {
        self.take_after.store(checks, Ordering::SeqCst);
    }

    pub(super) fn take(&self) {
        self.taken.store(true, Ordering::SeqCst);
        self.takes.fetch_add(1, Ordering::SeqCst);
    }

    pub(super) fn give(&self) {
        self.taken.store(false, Ordering::SeqCst);
    }

    /// Waits until the desk has stopped everything from before this take.
    async fn answer(&self, take: u64) -> bool {
        let last = || {
            let last = self.let_go.lock().unwrap().last().copied();
            last.filter(|(of, _)| *of >= take)
        };
        wait_while!(last().is_none());
        last().unwrap().1
    }
}

impl Access for Switch {
    fn permit(&self, _: &Caller, _: Need) -> std::result::Result<(), String> {
        if self.taken.load(Ordering::SeqCst) {
            return Err("taken".into());
        }
        Ok(())
    }

    fn may_begin(
        &self,
        caller: &Caller,
        _: &[Need],
        takes: u64,
        _: Option<&[String]>,
    ) -> std::result::Result<(), String> {
        if self.takes()?.0 != takes {
            return Err("taken".into());
        }
        self.permit(caller, Need::Act)
    }

    fn is_protected(&self, _: &str) -> std::result::Result<bool, String> {
        let left = self.take_after.load(Ordering::SeqCst);
        if left > 0 && self.take_after.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.take();
        }
        let left = self.unreadable_after.load(Ordering::SeqCst);
        if left > 0 && self.unreadable_after.fetch_sub(1, Ordering::SeqCst) == 1 {
            return Err("unreadable".into());
        }
        Ok(false)
    }

    fn protected(&self) -> std::result::Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    fn takes(&self) -> std::result::Result<(u64, bool), String> {
        let taken = self.taken.load(Ordering::SeqCst);
        Ok((self.takes.load(Ordering::SeqCst), taken))
    }

    fn let_go(&self, take: u64, released: bool) {
        self.let_go.lock().unwrap().push((take, released));
    }

    fn record(&self, _: &Caller, action: &str, result: &str) {
        let before = self.before_log.lock().unwrap().take();
        if let Some(before) = before {
            let _ = before.recv_timeout(Duration::from_secs(60));
        }
        self.log.lock().unwrap().push(format!("{action} {result}"));
    }
}

/// The owner has control only for a moment, too short for anything to notice by itself.
pub(super) fn take_and_give(store: &Store) -> impl FnOnce() + Send + 'static {
    let store = store.clone();
    move || {
        store.update(|s| (s.take(), s.give())).unwrap();
    }
}

#[tokio::test]
async fn a_request_that_waits_too_long_is_given_up() {
    let phone = Fake::with(Trouble::Silence);
    let limits = Limits {
        queue: Duration::from_secs(1),
        // The one that gets no answer is given up only after the others.
        open: Duration::from_secs(8),
        ..quick()
    };
    let desk = {
        let phone = phone.clone();
        Desk::open(move || phone, Arc::new(Switch::default()), limits, None).unwrap()
    };
    let first = tokio::spawn({
        let desk = desk.clone();
        async move { desk.submit(caller(), open("com.example.first")).await }
    });
    in_use(&phone).await;
    let began = std::time::Instant::now();
    let late = desk.submit(caller(), open("com.example.late")).await;
    // Twice as long as the control module's own queue.
    assert!(began.elapsed() >= Duration::from_secs(2));
    let Answer::Acted(late) = late else { panic!() };
    assert_eq!(late.outcome, Outcome::NotSent, "{late:?}");
    let why = late.detail.unwrap();
    assert!(why.contains("safe to try again"), "{why}");
    assert!(!first.is_finished(), "it gave up only the one that waited");
    phone.trouble(Trouble::None);
    first.await.unwrap();
    // The other one does not run now either.
    assert!(is_view(&desk.submit(caller(), Order::Screenshot).await));
    let actions = phone.actions().join(" ");
    assert!(!actions.contains("late"), "{actions}");
    desk.close().await;
}

/// The answer says that it is safe to try again, so there has to be room for that.
#[tokio::test]
async fn requests_that_were_given_up_leave_their_place() {
    let phone = Fake::with(Trouble::Silence);
    let limits = Limits {
        queue: Duration::from_secs(1),
        // The one that gets no answer is given up only after the others.
        open: Duration::from_secs(8),
        ..quick()
    };
    let desk = {
        let phone = phone.clone();
        Desk::open(move || phone, Arc::new(Switch::default()), limits, None).unwrap()
    };
    let first = tokio::spawn({
        let desk = desk.clone();
        async move { desk.submit(caller(), open("com.example.first")).await }
    });
    in_use(&phone).await;
    let ask = || desk.submit(caller(), open("com.example.late"));
    let why = |answer| match answer {
        Answer::Acted(acted) => acted.detail.unwrap(),
        other => panic!("{other:?}"),
    };
    // With the one that runs, these are as many as one agent may have.
    let (one, two, three) = tokio::join!(ask(), ask(), ask());
    for late in [one, two, three] {
        assert!(why(late).contains("safe to try again"));
    }
    assert!(!first.is_finished());
    assert_eq!(desk.waiting(), 0, "nobody waits for them any more");
    assert!(why(ask().await).contains("safe to try again"));
    phone.trouble(Trouble::None);
    first.await.unwrap();
    desk.close().await;
}

/// Waits until the iPhone received something. With [`Trouble::Slow`] it is then
/// busy for [`SLOW`].
pub(super) async fn in_use(phone: &Fake) {
    wait_while!(phone.actions().is_empty());
}

pub(super) fn open(app: &str) -> Order {
    Order::Open {
        app: app.into(),
        link: None,
        then: crate::serve::desk::Then::Picture,
    }
}

pub(super) fn caller() -> Caller {
    Caller {
        connection: "test".into(),
        app: "Test".into(),
    }
}

fn outcome(answer: &Answer) -> Outcome {
    match answer {
        Answer::Acted(acted) => acted.outcome,
        other => panic!("{other:?}"),
    }
}

/// Looks and returns the number of the capture.
async fn look(desk: &Desk) -> u64 {
    match desk.submit(caller(), Order::Screenshot).await {
        Answer::View(view) => view.capture,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn an_answer_does_not_wait_for_the_log() {
    let (write, before) = std::sync::mpsc::channel();
    let access = Switch::default();
    *access.before_log.lock().unwrap() = Some(before);
    let desk = desk_for(&Fake::default(), access.clone());
    look(&desk).await;
    let log = || access.log.lock().unwrap().clone();
    assert!(log().is_empty());
    write.send(()).unwrap();
    wait_while!(log().is_empty());
    assert_eq!(log(), ["iphone_screenshot ok"]);
}

#[tokio::test]
async fn an_agent_that_leaves_stops_waiting_work_but_not_started_work() {
    let phone = Fake::with(Trouble::Slow);
    let desk = desk_for(&phone, Switch::default());
    let submit = |app| {
        let desk = desk.clone();
        tokio::spawn(async move { desk.submit(caller(), open(app)).await })
    };
    let started = submit("com.example.first");
    in_use(&phone).await;
    let waiting = submit("com.example.second");
    sleep(SLOW / 3).await;
    started.abort();
    waiting.abort();
    // Handled after both, so nothing is still on its way.
    let other = Caller {
        connection: "other".into(),
        app: "Other".into(),
    };
    desk.submit(other, open("com.example.third")).await;
    assert_eq!(
        phone.actions(),
        ["open com.example.first", "open com.example.third"]
    );
}

impl Server {
    /// A tool call as it goes over the wire.
    fn raw(&self, tool: &str, arguments: Value) -> Vec<u8> {
        let request = self.call(tool, arguments).build().unwrap();
        let mut raw = format!("POST {PATH} HTTP/1.1\r\nHost: {}\r\n", self.address).into_bytes();
        for (name, value) in request.headers() {
            raw.extend([name.as_str().as_bytes(), b": ", value.as_bytes(), b"\r\n"].concat());
        }
        let body = request.body().unwrap().as_bytes().unwrap();
        raw.extend(format!("Content-Length: {}\r\n\r\n", body.len()).bytes());
        raw.extend(body);
        raw
    }

    /// Dropping the connection hangs up.
    async fn send(&self, raw: &[u8]) -> TcpStream {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        stream.write_all(raw).await.unwrap();
        stream
    }
}

#[tokio::test]
async fn a_waiting_request_ends_with_its_http_connection() {
    let server = start(Fake::with(Trouble::Slow)).await;
    // Making them is slow, compared to the pretend iPhone.
    let first = server.raw("iphone_open_app", json!({ "app": "com.example.first" }));
    let second = server.raw("iphone_open_app", json!({ "app": "com.example.second" }));
    let started = server.send(&first).await;
    in_use(&server.phone).await;
    let waiting = server.send(&second).await;
    sleep(SLOW / 3).await;
    drop((started, waiting));
    sleep(SLOW).await;
    // Handled after both, so nothing is still on its way.
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    result(server.call_as(Some(&other.access), "iphone_open_app", open_app())).await;
    let opened = ["open com.example.first".to_owned(), format!("open {APP}")];
    assert_eq!(server.phone.actions(), opened);
}

#[tokio::test]
async fn silent_connections_do_not_keep_others_out() {
    let server = start(Fake::default()).await;
    let mut silent = Vec::new();
    for n in 0..100 {
        let mut stream = TcpStream::connect(server.address).await.unwrap();
        if n % 2 == 0 {
            // It may have been closed to make room.
            let _ = stream.write_all(b"POST /mcp HTTP/1.1\r\nHost: x").await;
        }
        silent.push(stream);
    }
    let open = server.outcome("iphone_open_app", open_app());
    let open = timeout(Duration::from_secs(20), open).await.unwrap();
    assert_eq!(open.0, "sent");
    server.stop.cancel();
    drop(silent);
    server.done.await.unwrap();
}

#[tokio::test]
async fn a_busy_agent_leaves_room_for_others_on_its_device() {
    let server = start(Fake::default()).await;
    let (_, busy) = connect(&server.store, Rights::ALL, &server.site.resource());
    let stop = CancellationToken::new();
    let mut calls = tokio::task::JoinSet::new();
    for _ in 0..40 {
        let call = server.call_as(Some(&busy.access), "iphone_screenshot", json!({}));
        let (call, stop) = (call.build().unwrap(), stop.clone());
        // Each keeps its connection, unlike `http()`.
        let client = reqwest::Client::builder()
            .no_proxy()
            .tls_built_in_root_certs(false)
            .build()
            .unwrap();
        calls.spawn(async move {
            let mut worked = 0;
            while !stop.is_cancelled() {
                if let Ok(answer) = client.execute(call.try_clone().unwrap()).await {
                    worked += usize::from(answer.status().is_success());
                    let _ = answer.bytes().await;
                }
                sleep(Duration::from_millis(20)).await;
            }
            worked
        });
    }
    sleep(Duration::from_millis(300)).await;
    for n in 0..40 {
        let status = server.call("iphone_status", json!({})).send().await;
        assert_eq!(status.unwrap().status(), 200, "call {n}");
        sleep(Duration::from_millis(10)).await;
    }
    stop.cancel();
    assert!(calls.join_all().await.iter().sum::<usize>() > 0);
}

#[tokio::test]
async fn an_unfinished_request_times_out() {
    let server = start(Fake::default()).await;
    let open = server.raw("iphone_open_app", open_app());
    let ends = async |part: &[u8]| {
        let mut answer = String::new();
        let mut stream = server.send(part).await;
        let read = stream.read_to_string(&mut answer);
        let _ = timeout(Duration::from_secs(10), read).await.unwrap();
        answer
    };
    let (silent, headers, body) = tokio::join!(
        ends(b""),
        ends(&open[..30]),
        ends(&open[..open.len() - 1]) // all but the end of the body
    );
    assert!(silent.is_empty(), "{silent}");
    assert!(headers.is_empty(), "{headers}");
    assert!(body.starts_with("HTTP/1.1 408"), "{body}");
    server.assert_untouched();
}

#[tokio::test]
async fn one_agent_cannot_fill_the_queue() {
    let phone = Fake::with(Trouble::Slow);
    let desk = desk_for(&phone, Switch::default());
    let submit = |connection: &str| {
        let caller = Caller {
            connection: connection.into(),
            app: "Test".into(),
        };
        let desk = desk.clone();
        tokio::spawn(async move { desk.submit(caller, open(APP)).await })
    };
    let busy: Vec<_> = (0..10).map(|_| submit("busy")).collect();
    in_use(&phone).await;
    let other = submit("other");
    let mut refused = 0;
    for waiting in busy {
        refused += usize::from(outcome(&waiting.await.unwrap()) == Outcome::NotSent);
    }
    assert_eq!(refused, 6);
    assert_eq!(outcome(&other.await.unwrap()), Outcome::Sent);
    // Its places are free again.
    assert_eq!(outcome(&submit("busy").await.unwrap()), Outcome::Sent);
}

#[tokio::test]
async fn finishes_open_requests_before_it_stops() {
    let server = start(Fake::with(Trouble::Slow)).await;
    let open = tokio::spawn(server.call("iphone_open_app", open_app()).send());
    in_use(&server.phone).await;
    server.stop.cancel();
    let body = open.await.unwrap().unwrap().text().await.unwrap();
    assert!(body.contains(r#""outcome":"sent""#), "{body}");
    server.done.await.unwrap();
    // A program that another test starts has our open files for a moment.
    let closed = async {
        while TcpStream::connect(server.address).await.is_ok() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(Duration::from_secs(5), closed)
        .await
        .expect("it still listens");
}

/// The two ways to hold something down for long.
async fn long_input(desk: &Desk, typing: bool) -> Order {
    let capture = look(desk).await;
    if typing {
        Order::Type {
            text: "long text ".repeat(20),
            keyboard: Layout::English,
            keep_words: false,
            capture,
            then: crate::serve::desk::Then::Picture,
        }
    } else {
        Order::Tap {
            at: Point::new(0.5, 0.5).unwrap(),
            press: Press::Long(Duration::from_secs(8)),
            capture,
            then: crate::serve::desk::Then::Picture,
        }
    }
}

#[tokio::test]
async fn taking_control_lets_go_of_what_is_held_down() {
    let take = async |typing: bool| {
        let phone = Fake::default();
        let access = Switch::default();
        let desk = desk_for(&phone, access.clone());
        let order = long_input(&desk, typing).await;
        let again = order.clone();
        let (running, waiting, ()) = tokio::join!(
            desk.submit(caller(), order),
            desk.submit(caller(), open(APP)),
            async {
                in_use(&phone).await;
                assert!(phone.is_ready());
                access.take();
                assert!(access.answer(1).await);
                assert!(!phone.is_held(), "typing: {typing}");
                assert!(!phone.is_ready(), "the owner needs the keyboard");
            }
        );
        assert_eq!(outcome(&running), Outcome::Unknown);
        assert_eq!(outcome(&waiting), Outcome::NotSent);
        sleep(Duration::from_millis(500)).await;
        assert!(!phone.is_held(), "typing: {typing}");
        let actions = phone.actions();
        sleep(Duration::from_millis(500)).await;
        assert_eq!(phone.actions(), actions, "nothing comes later");
        // What was seen before does not count any more, not even for opening an app.
        access.give();
        let blind = desk.submit(caller(), again).await;
        assert_eq!(outcome(&blind), Outcome::NotSent, "{blind:?}");
        let blind = desk.submit(caller(), open(APP)).await;
        assert_eq!(outcome(&blind), Outcome::NotSent, "{blind:?}");
        assert_eq!(phone.actions(), actions);
        look(&desk).await;
        let opened = desk.submit(caller(), open(APP)).await;
        assert_eq!(outcome(&opened), Outcome::Sent, "{opened:?}");
    };
    tokio::join!(take(false), take(true));
}

#[tokio::test]
async fn stopping_the_server_lets_go_of_what_is_held_down() {
    let stop = async |typing: bool| {
        let phone = Fake::default();
        let desk = desk_for(&phone, Switch::default());
        let order = long_input(&desk, typing).await;
        let (running, waiting, ()) = tokio::join!(
            desk.submit(caller(), order),
            desk.submit(caller(), open(APP)),
            async {
                in_use(&phone).await;
                assert!(desk.close().await);
                assert!(!phone.is_held(), "typing: {typing}");
            }
        );
        assert_eq!(outcome(&running), Outcome::Unknown);
        assert_eq!(outcome(&waiting), Outcome::NotSent);
        let late = desk.submit(caller(), open(APP)).await;
        assert_eq!(outcome(&late), Outcome::NotSent);
    };
    tokio::join!(stop(false), stop(true));
}

#[test]
fn the_server_ends_with_a_warning_when_a_finger_may_still_be_down() {
    let lost = || Err(Error::Invalid("lost its address".into()));
    assert!(ended(Ok(()), true).is_ok());
    assert_eq!(
        ended(lost(), true).unwrap_err().to_string(),
        "lost its address"
    );
    let warned = |result| ended(result, false).unwrap_err().to_string();
    assert!(warned(Ok(())).contains("may still be pressed"));
    let both = warned(lost());
    assert!(both.contains("lost its address") && both.contains("may still be pressed"));
}

#[tokio::test]
async fn stopping_the_server_says_when_a_finger_may_still_be_down() {
    let phone = Fake::with(Trouble::Lift);
    let desk = desk_for(&phone, Switch::default());
    let order = long_input(&desk, false).await;
    let (running, released) = tokio::join!(desk.submit(caller(), order), async {
        in_use(&phone).await;
        desk.close().await
    });
    assert_eq!(outcome(&running), Outcome::Unknown);
    assert!(!released);
}

#[tokio::test]
async fn an_app_needs_its_id_or_the_exact_name_of_an_installed_one() {
    let phone = Fake::default();
    let desk = desk_for(&phone, Switch::default());
    for name in ["orchard", "Orch", "", "com.example.a b", "com.example/은행"] {
        let answer = desk.submit(caller(), open(name)).await;
        assert_eq!(outcome(&answer), Outcome::NotSent, "{name}");
    }
    assert!(phone.actions().is_empty());
    let answer = desk.submit(caller(), open("Orchard")).await;
    assert_eq!(outcome(&answer), Outcome::Sent);
    assert_eq!(phone.actions(), [format!("open {APP}")]);
}

/// Asks for all of them, in this order.
fn submit_all(desk: &Desk, orders: Vec<Order>) -> Vec<tokio::task::JoinHandle<Answer>> {
    let submit = |order| {
        let desk = desk.clone();
        tokio::spawn(async move { desk.submit(caller(), order).await })
    };
    orders.into_iter().map(submit).collect()
}

fn acted(answer: Answer) -> (Outcome, bool) {
    match answer {
        Answer::Acted(acted) => (acted.outcome, acted.taken_over),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn what_waited_never_runs_even_if_control_returns_at_once() {
    let phone = Fake::with(Trouble::Slow);
    let access = Switch::default();
    let desk = desk_for(&phone, access.clone());
    let orders = ["first", "second", "third"].map(|n| open(&format!("com.example.{n}")));
    let mut all = submit_all(&desk, orders.into()).into_iter();
    in_use(&phone).await;
    access.take();
    access.give();
    let running = acted(all.next().unwrap().await.unwrap());
    assert_eq!(running, (Outcome::Unknown, true));
    for waiting in all {
        assert_eq!(acted(waiting.await.unwrap()), (Outcome::NotSent, true));
    }
    sleep(2 * SLOW).await;
    assert_eq!(phone.actions(), ["open com.example.first"]);
    // The agent has to look before it goes on.
    let blind = desk.submit(caller(), open(APP)).await;
    assert_eq!(acted(blind), (Outcome::NotSent, false));
    look(&desk).await;
    let seen = desk.submit(caller(), open(APP)).await;
    assert_eq!(acted(seen), (Outcome::Sent, false));
}

#[tokio::test]
async fn what_waits_is_dropped_before_the_finger_is_lifted() {
    let phone = Fake::with(Trouble::Lift);
    let access = Switch::default();
    let desk = desk_for(&phone, access.clone());
    let mut all = submit_all(&desk, vec![long_input(&desk, false).await]);
    in_use(&phone).await;
    all.extend(submit_all(&desk, vec![open(APP)]));
    sleep(Duration::from_millis(50)).await;
    access.take();
    let waiting = acted(all.pop().unwrap().await.unwrap());
    assert_eq!(waiting, (Outcome::NotSent, true));
    let late = desk.submit(caller(), open(APP)).await;
    assert_eq!(acted(late), (Outcome::NotSent, true));
    let running = &all[0];
    assert!(!running.is_finished(), "the iPhone does not answer");
    assert!(!access.answer(1).await, "it never confirmed that");
    let running = acted(all.pop().unwrap().await.unwrap());
    assert_eq!(running, (Outcome::Unknown, true));
}

#[tokio::test]
async fn an_input_that_had_not_begun_is_reported_as_not_sent() {
    let phone = Fake::with(Trouble::SlowStart);
    let access = Switch::default();
    let desk = desk_for(&phone, access.clone());
    let mut all = submit_all(&desk, vec![long_input(&desk, false).await]);
    sleep(SLOW / 2).await;
    access.take();
    let running = acted(all.pop().unwrap().await.unwrap());
    assert_eq!(running, (Outcome::NotSent, true));
    assert!(access.answer(1).await);
    assert!(phone.actions().is_empty());
}

#[tokio::test]
async fn taking_control_is_answered_while_nothing_runs() {
    let access = Switch::default();
    let _desk = desk_for(&Fake::default(), access.clone());
    for take in 1..=2 {
        access.take();
        assert!(access.answer(take).await);
    }
}

// --- Login -------------------------------------------------------------------

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
const BACK: &str = "http://127.0.0.1:50123/back";

impl Server {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.site.0)
    }

    async fn register(&self, name: &str) -> String {
        let body = json!({ "client_name": name, "redirect_uris": ["http://127.0.0.1/back"] });
        let response = http().post(self.url("/register")).json(&body).send();
        let response = response.await.unwrap();
        assert_eq!(response.status(), 201);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["token_endpoint_auth_method"], "none");
        body["client_id"].as_str().unwrap().to_owned()
    }

    fn authorize(&self, client: &str, changes: &[(&str, Option<&str>)]) -> reqwest::RequestBuilder {
        let resource = self.site.resource();
        let mut query = vec![
            ("response_type", "code"),
            ("client_id", client),
            ("redirect_uri", BACK),
            ("state", "st&te"),
            ("code_challenge", CHALLENGE),
            ("code_challenge_method", "S256"),
            ("resource", &resource),
        ];
        for (name, value) in changes {
            query.retain(|(n, _)| n != name);
            query.extend(value.map(|v| (*name, v)));
        }
        http().get(self.url("/authorize")).query(&query)
    }

    /// Opens the approval page and returns its secret name and its number.
    async fn page(&self, client: &str, changes: &[(&str, Option<&str>)]) -> (String, String) {
        let response = self.authorize(client, changes).send().await.unwrap();
        assert_eq!(response.status(), 200);
        let page = response.text().await.unwrap();
        let after = |start: &str| page.split(start).nth(1).unwrap().to_owned();
        let id = after("name=\"page\" value=\"");
        let id = id.split('"').next().unwrap().to_owned();
        let number = after("ohand approve ")[..6].to_owned();
        (id, number)
    }

    async fn cancel(&self, page: &str) -> reqwest::Response {
        let request = http().post(self.url("/authorize"));
        let request = request.form(&[("page", page)]);
        request.header("Origin", &self.site.0).send().await.unwrap()
    }

    /// What the page does on its own every few seconds.
    async fn wait(&self, page: &str) -> reqwest::Response {
        let request = http().get(self.url("/authorize/wait"));
        request.query(&[("page", page)]).send().await.unwrap()
    }

    /// What `ohand approve` does.
    fn answer(&self, number: &str, given: Rights) {
        let now = self.store.now();
        let answer = |s: &mut state::State| {
            let seen = s.asking(now, number).unwrap().clone();
            s.answer(now, number, &seen, given)
        };
        assert!(self.store.update(answer).unwrap());
    }

    /// The whole approval: returns the authorization code.
    async fn approve(&self, client: &str) -> String {
        let (page, number) = self.page(client, &[]).await;
        self.answer(&number, Rights::ALL);
        let back = returned(&self.wait(&page).await);
        assert_eq!(back["state"], "st&te");
        assert_eq!(back["iss"], self.site.0);
        back["code"].clone()
    }

    async fn token(&self, fields: &[(&str, &str)]) -> (u16, Value) {
        let response = http().post(self.url("/token")).form(fields).send();
        let response = response.await.unwrap();
        assert_eq!(response.headers()["Cache-Control"], "no-store");
        (response.status().as_u16(), response.json().await.unwrap())
    }

    async fn token_error(&self, fields: &[(&str, &str)]) -> String {
        let (status, body) = self.token(fields).await;
        assert!(body["access_token"].is_null());
        assert!(matches!(status, 400 | 401), "{status}");
        body["error"].as_str().unwrap().to_owned()
    }
}

/// What the app gets back in its address.
fn returned(response: &reqwest::Response) -> std::collections::HashMap<String, String> {
    assert_eq!(response.status(), 303);
    let to = response.headers()["Location"].to_str().unwrap();
    assert!(to.starts_with(BACK), "{to}");
    Url::parse(to).unwrap().query_pairs().into_owned().collect()
}

fn exchange<'a>(client: &'a str, code: &'a str) -> Vec<(&'static str, &'a str)> {
    vec![
        ("grant_type", "authorization_code"),
        ("client_id", client),
        ("code", code),
        ("code_verifier", VERIFIER),
        ("redirect_uri", BACK),
    ]
}

fn with<'a>(
    fields: &[(&'static str, &'a str)],
    name: &'static str,
    value: Option<&'a str>,
) -> Vec<(&'static str, &'a str)> {
    let mut fields = fields.to_vec();
    fields.retain(|(n, _)| *n != name);
    fields.extend(value.map(|v| (name, v)));
    fields
}

#[tokio::test]
async fn an_agent_finds_the_login_gets_approved_and_refreshes() {
    let server = start(Fake::default()).await;
    let (status, challenge) = server.refusal(None, "iphone_tap").await;
    assert_eq!(status, 401);
    let metadata = challenge.split("resource_metadata=\"").nth(1).unwrap();
    let metadata = metadata.split('"').next().unwrap();
    let get =
        async |url: &str| -> Value { http().get(url).send().await.unwrap().json().await.unwrap() };
    let resource = get(metadata).await;
    assert_eq!(resource["resource"], server.site.resource());
    let issuer = resource["authorization_servers"][0].as_str().unwrap();
    let found = get(&format!("{issuer}/.well-known/oauth-authorization-server")).await;
    assert_eq!(found["issuer"], issuer);
    assert_eq!(found["code_challenge_methods_supported"], json!(["S256"]));

    let client = server.register("Agent").await;
    let code = server.approve(&client).await;
    let (status, tokens) = server.token(&exchange(&client, &code)).await;
    assert_eq!(status, 200, "{tokens}");
    assert_eq!(tokens["scope"], "iphone.read iphone.control");
    let access = tokens["access_token"].as_str().unwrap();
    result(server.call_as(Some(access), "iphone_open_app", open_app())).await;

    let refresh = [
        ("grant_type", "refresh_token"),
        ("client_id", client.as_str()),
        ("refresh_token", tokens["refresh_token"].as_str().unwrap()),
    ];
    let (status, next) = server.token(&refresh).await;
    assert_eq!(status, 200, "{next}");
    assert_eq!(server.refusal(Some(access), "iphone_tap").await.0, 401);
    let access = next["access_token"].as_str().unwrap();
    result(server.call_as(Some(access), "iphone_open_app", open_app())).await;
    let opened = format!("open {APP}");
    assert_eq!(server.phone.actions(), [opened.clone(), opened]);

    // Someone uses the old refresh token again: the connection ends.
    assert_eq!(server.token_error(&refresh).await, "invalid_grant");
    assert_eq!(server.refusal(Some(access), "iphone_tap").await.0, 401);
    let next = next["refresh_token"].as_str().unwrap();
    let refresh = with(&refresh, "refresh_token", Some(next));
    assert_eq!(server.token_error(&refresh).await, "invalid_grant");
    assert_eq!(server.phone.actions().len(), 2);
}

#[tokio::test]
async fn refuses_wrong_login_requests() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    // The app is told, on this device.
    for (name, value, error) in [
        ("code_challenge", None, "invalid_request"),
        ("code_challenge", Some("short"), "invalid_request"),
        ("code_challenge_method", None, "invalid_request"),
        ("code_challenge_method", Some("plain"), "invalid_request"),
        ("response_type", Some("token"), "unsupported_response_type"),
        ("scope", Some("iphone.admin"), "invalid_scope"),
        (
            "resource",
            Some("http://other.example/mcp"),
            "invalid_target",
        ),
    ] {
        let response = server.authorize(&client, &[(name, value)]).send().await;
        let back = returned(&response.unwrap());
        assert_eq!(back["error"], error, "{name} {value:?}");
        assert!(!back.contains_key("code"));
    }
    // Nobody is sent anywhere.
    for (name, value) in [
        ("redirect_uri", None),
        ("redirect_uri", Some("http://127.0.0.1:50123/other")),
        ("redirect_uri", Some("https://evil.example/back")),
        ("client_id", None),
        ("client_id", Some("unknown")),
        ("client_id", Some("https://localhost/client.json")),
    ] {
        let response = server.authorize(&client, &[(name, value)]).send().await;
        let response = response.unwrap();
        assert_eq!(response.status(), 400, "{name} {value:?}");
        assert!(!response.headers().contains_key("Location"));
    }
    let twice = server.authorize(&client, &[]).query(&[("state", "x")]);
    assert_eq!(twice.send().await.unwrap().status(), 400);
}

#[tokio::test]
async fn refuses_wrong_code_exchanges() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    let other = server.register("Other").await;
    let code = server.approve(&client).await;
    let good = exchange(&client, &code);
    let long = "x".repeat(43);
    for (name, value, error) in [
        ("code_verifier", None, "invalid_grant"),
        ("code_verifier", Some(CHALLENGE), "invalid_grant"),
        ("code_verifier", Some(&*long), "invalid_grant"),
        ("client_id", Some(&*other), "invalid_grant"),
        ("client_id", None, "invalid_request"),
        (
            "redirect_uri",
            Some("http://127.0.0.1:1/back"),
            "invalid_grant",
        ),
        ("code", Some("guess"), "invalid_grant"),
        (
            "resource",
            Some("http://other.example/mcp"),
            "invalid_target",
        ),
        ("grant_type", Some("password"), "unsupported_grant_type"),
        ("client_secret", Some("x"), "invalid_client"),
    ] {
        let got = server.token_error(&with(&good, name, value)).await;
        assert_eq!(got, error, "{name} {value:?}");
    }
    let (status, tokens) = server.token(&good).await;
    assert_eq!(status, 200);
    let access = tokens["access_token"].as_str().unwrap();
    // A wrong replay changes nothing. A right one means the code was stolen.
    let wrong = with(&good, "code_verifier", Some(&long));
    assert_eq!(server.token_error(&wrong).await, "invalid_grant");
    let status = server.call_as(Some(access), "iphone_status", json!({}));
    assert_eq!(status.send().await.unwrap().status(), 200);
    assert_eq!(server.token_error(&good).await, "invalid_grant");
    assert_eq!(server.refusal(Some(access), "iphone_tap").await.0, 401);

    let code = server.approve(&client).await;
    server.store.wait(61);
    let late = server.token_error(&exchange(&client, &code)).await;
    assert_eq!(late, "invalid_grant");
    assert!(server.phone.actions().is_empty());
}

#[tokio::test]
async fn a_login_waits_for_the_owner_and_continues_on_its_own_page() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    let (page, number) = server.page(&client, &[]).await;
    let (other, other_number) = server.page(&client, &[]).await;
    assert_ne!(number, other_number);
    let waiting = server.wait(&page).await;
    assert_eq!(waiting.status(), 200);
    assert!(waiting.text().await.unwrap().contains(&number));

    server.answer(&number, Rights::ALL);
    // The number alone is worth nothing, and other pages keep waiting.
    for wrong in [number.as_str(), "guess", ""] {
        assert_eq!(server.wait(wrong).await.status(), 400, "{wrong}");
    }
    assert_eq!(server.wait(&other).await.status(), 200);
    assert!(returned(&server.wait(&page).await).contains_key("code"));
    assert_eq!(server.wait(&page).await.status(), 400, "twice");
    // Nobody is connected before the app has its tokens.
    assert_eq!(server.store.read().unwrap().connections.len(), 1);
}

#[tokio::test]
async fn a_login_can_be_refused_cancelled_or_too_late() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    let (page, number) = server.page(&client, &[]).await;
    server.answer(&number, Rights::default());
    let back = returned(&server.wait(&page).await);
    assert_eq!(back["error"], "access_denied");

    let (page, number) = server.page(&client, &[]).await;
    let back = returned(&server.cancel(&page).await);
    assert_eq!(back["error"], "access_denied");
    assert_eq!(server.cancel(&page).await.status(), 400);
    let state = server.store.read().unwrap();
    assert!(state.asking(server.store.now(), &number).is_none());

    let (page, number) = server.page(&client, &[]).await;
    server.answer(&number, Rights::ALL);
    server.store.wait(APPROVAL_LIFE);
    assert_eq!(server.wait(&page).await.status(), 400);
    assert_eq!(server.cancel(&page).await.status(), 400);
}

#[tokio::test]
async fn disconnecting_everyone_ends_logins_that_are_going_on() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    let code = server.approve(&client).await;
    let (approved, number) = server.page(&client, &[]).await;
    server.answer(&number, Rights::ALL);
    let (open, _) = server.page(&client, &[]).await;
    let gone = server.store.update(state::State::disconnect_all).unwrap();
    assert_eq!(gone, 1);

    let late = server.token_error(&exchange(&client, &code)).await;
    assert_eq!(late, "invalid_grant");
    for page in [approved, open] {
        assert_eq!(server.wait(&page).await.status(), 400);
    }
    assert!(server.store.read().unwrap().connections.is_empty());
    // A new login works.
    let code = server.approve(&client).await;
    assert_eq!(server.token(&exchange(&client, &code)).await.0, 200);
}

#[tokio::test]
async fn one_device_opens_and_registers_only_so_much() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    let (first, number) = server.page(&client, &[]).await;
    let mut opened = 1;
    let refused = loop {
        let response = server.authorize(&client, &[]).send().await.unwrap();
        if response.status() != 200 {
            break response.status();
        }
        opened += 1;
    };
    assert_eq!((opened, refused.as_u16()), (10, 429));
    // Those that were open stay.
    server.answer(&number, Rights::ALL);
    assert!(returned(&server.wait(&first).await).contains_key("code"));

    let register = || {
        let body = json!({ "redirect_uris": ["http://127.0.0.1/back"] });
        http().post(server.url("/register")).json(&body).send()
    };
    let mut registered = 1;
    while register().await.unwrap().status() == 201 {
        registered += 1;
    }
    assert!((10..=11).contains(&registered), "{registered}");
    assert_eq!(register().await.unwrap().status(), 429);
    assert!(server.store.read().unwrap().clients.contains_key(&client));
    server.store.wait(APPROVAL_LIFE);
    assert_eq!(register().await.unwrap().status(), 201);
    server.page(&client, &[]).await;
}

#[tokio::test]
async fn only_a_visible_page_starts_a_login() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    let image = server
        .authorize(&client, &[])
        .header("Sec-Fetch-Site", "cross-site")
        .header("Sec-Fetch-Mode", "no-cors")
        .header("Sec-Fetch-Dest", "image");
    assert_eq!(image.send().await.unwrap().status(), 403);
    let visit = server
        .authorize(&client, &[])
        .header("Sec-Fetch-Site", "cross-site")
        .header("Sec-Fetch-Mode", "navigate")
        .header("Sec-Fetch-Dest", "document");
    assert_eq!(visit.send().await.unwrap().status(), 200);
}

#[tokio::test]
async fn the_approval_page_shows_who_asks_and_is_safe() {
    let server = start(Fake::default()).await;
    let client = server.register("<script>alert(1)</script>").await;
    let response = server.authorize(&client, &[]).send().await.unwrap();
    let headers = response.headers().clone();
    assert_eq!(headers["X-Frame-Options"], "DENY");
    assert_eq!(headers["Cache-Control"], "no-store");
    let policy = headers["Content-Security-Policy"].to_str().unwrap();
    assert!(policy.contains("default-src 'none'") && policy.contains("frame-ancestors 'none'"));
    assert!(policy.contains("form-action 'self' http://127.0.0.1:50123;"));
    let page = response.text().await.unwrap();
    assert!(!page.contains("<script"));
    for shown in [
        "&lt;script&gt;",
        BACK,
        "Nobody has checked",
        &client,
        "see the screen, and control it",
    ] {
        assert!(page.contains(shown), "{shown}");
    }
    let read_only = [("scope", Some("iphone.read"))];
    let page = server.authorize(&client, &read_only).send().await.unwrap();
    assert!(!page.text().await.unwrap().contains("control it"));
}

#[tokio::test]
async fn an_agent_gets_only_what_was_asked_and_chosen() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    let (page, number) = server
        .page(&client, &[("scope", Some("iphone.read"))])
        .await;
    server.answer(&number, Rights::ALL);
    let code = returned(&server.wait(&page).await)["code"].clone();
    let (_, tokens) = server.token(&exchange(&client, &code)).await;
    assert_eq!(tokens["scope"], "iphone.read");
    let refresh = [
        ("grant_type", "refresh_token"),
        ("client_id", &*client),
        ("refresh_token", tokens["refresh_token"].as_str().unwrap()),
        ("scope", "iphone.read iphone.control"),
    ];
    assert_eq!(server.token_error(&refresh).await, "invalid_scope");
}

#[tokio::test]
async fn refuses_registrations_it_cannot_trust() {
    let server = start(Fake::default()).await;
    for (body, error) in [
        (json!({}), "invalid_redirect_uri"),
        (
            json!({ "redirect_uris": ["http://app.example/"] }),
            "invalid_redirect_uri",
        ),
        (
            json!({ "redirect_uris": ["myapp://back"] }),
            "invalid_redirect_uri",
        ),
        (
            json!({ "redirect_uris": ["https://a.example/"], "grant_types": ["implicit"] }),
            "invalid_client_metadata",
        ),
        (
            json!({ "client_name": "x".repeat(MAX_LOGIN_BODY) }),
            "invalid_client_metadata",
        ),
    ] {
        let response = http().post(server.url("/register")).json(&body).send();
        let response = response.await.unwrap();
        assert_eq!(response.status(), 400);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"], error);
    }
    assert!(server.store.read().unwrap().clients.is_empty());
}

#[tokio::test]
async fn every_address_checks_host_and_origin() {
    let server = start(Fake::default()).await;
    for path in [
        "/authorize",
        "/token",
        "/register",
        "/.well-known/oauth-authorization-server",
        "/.well-known/oauth-protected-resource/mcp",
        "/anything",
        PATH,
    ] {
        for (name, value) in [
            ("Host", "evil.example"),
            ("Origin", "http://evil.example"),
            ("Origin", "null"),
        ] {
            for request in [http().get(server.url(path)), http().post(server.url(path))] {
                let response = request.header(name, value).send().await.unwrap();
                assert_eq!(response.status(), 403, "{path} {name}");
            }
        }
    }
}

// --- Tokens, permissions, control, protected apps ----------------------------

#[tokio::test]
async fn refuses_missing_wrong_expired_and_foreign_tokens() {
    let server = start(Fake::default()).await;
    let port = server.address.port();
    // The same server under its other name counts as another server.
    let named = format!("http://{NAME}:{port}/mcp");
    let (_, foreign) = connect(&server.store, Rights::ALL, &named);
    let (_, elsewhere) = connect(&temporary(), Rights::ALL, &server.site.resource());
    assert_eq!(server.refusal(None, "iphone_tap").await.0, 401);
    for wrong in [
        "",
        "guess",
        &format!("{}.guess", server.id),
        &server.tokens.refresh,
        &foreign.access,
        &elsewhere.access,
    ] {
        let (status, challenge) = server.refusal(Some(wrong), "iphone_tap").await;
        assert_eq!(status, 401);
        assert!(challenge.contains("error=\"invalid_token\""), "{challenge}");
        assert!(challenge.contains("resource_metadata="), "{challenge}");
    }
    let twice = server.call("iphone_open_app", open_app());
    let twice = twice.header("Authorization", "Bearer x").send().await;
    assert_eq!(twice.unwrap().status(), 401);
    let query = format!(
        "{}?access_token={}",
        server.site.resource(),
        server.tokens.access
    );
    assert_eq!(http().post(query).send().await.unwrap().status(), 401);
    // Under its own name it works.
    let request = server.call_as(Some(&foreign.access), "iphone_status", json!({}));
    let request = request.header("Host", format!("{NAME}:{port}"));
    assert_eq!(request.send().await.unwrap().status(), 200);

    server.store.wait(ACCESS_TOKEN_LIFE);
    let access = Some(&*server.tokens.access);
    assert_eq!(server.refusal(access, "iphone_tap").await.0, 401);
    assert!(server.phone.actions().is_empty());
}

#[tokio::test]
async fn seeing_and_controlling_are_separate_permissions() {
    let server = start(Fake::default()).await;
    let looks = ["iphone_status", "iphone_screenshot", "iphone_read_screen"];
    let acts = [
        "iphone_tap",
        "iphone_scroll",
        "iphone_open_app",
        "iphone_enter_text",
    ];
    let see = Rights {
        read: true,
        control: false,
    };
    let control = Rights {
        read: false,
        control: true,
    };
    for (rights, refused, needed) in [(see, &acts[..], control), (control, &looks[..], see)] {
        let (_, tokens) = connect(&server.store, rights, &server.site.resource());
        for tool in refused {
            let (status, challenge) = server.refusal(Some(&tokens.access), tool).await;
            assert_eq!(status, 403, "{tool}");
            assert!(challenge.contains("error=\"insufficient_scope\""));
            assert!(challenge.contains(&format!("scope=\"{}\"", needed.scope())));
        }
        // The desk decides too, without the HTTP layer.
        let caller = Caller {
            connection: tokens.access.split('.').next().unwrap().into(),
            app: "Test".into(),
        };
        for need in [Need::Look, Need::Act] {
            let allowed = server.store.permit(&caller, need).is_ok();
            assert_eq!(allowed, (need == Need::Look) == rights.read);
        }
    }
    server.assert_untouched();
    // Whoever may not see gets no picture of the result either.
    let (_, tokens) = connect(&server.store, control, &server.site.resource());
    let open = server.call_as(Some(&tokens.access), "iphone_open_app", open_app());
    let open = result(open).await;
    assert_eq!(open["structuredContent"]["outcome"], "sent");
    assert_eq!(open["content"].as_array().unwrap().len(), 1);
    assert!(open["structuredContent"]["app"].is_null());
}

#[tokio::test]
async fn while_the_owner_has_control_everything_is_refused_even_after_a_restart() {
    let server = start(Fake::default()).await;
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": server.look().await });
    server.store.update(|s| s.take()).unwrap();
    let refused = ("not_sent".to_owned(), true);
    assert_eq!(server.outcome("iphone_tap", tap).await, refused);
    let look = result(server.call("iphone_screenshot", json!({}))).await;
    assert_eq!(look["isError"], true);
    assert!(
        Store::open(server.store.dir())
            .unwrap()
            .read()
            .unwrap()
            .is_taken()
    );
    server.assert_untouched();
    server.store.update(|s| s.give()).unwrap();
    let open = async || server.outcome("iphone_open_app", open_app()).await.0;
    assert_eq!(open().await, "not_sent", "it has to look first");
    server.look().await;
    assert_eq!(open().await, "sent");
}

#[tokio::test]
async fn taking_control_or_disconnecting_stops_a_running_action() {
    for disconnect in [false, true] {
        let server = start(Fake::with(Trouble::Silence)).await;
        let stop = async {
            wait_while!(server.phone.actions().is_empty());
            let change = |s: &mut state::State| {
                if disconnect {
                    s.connections.clear();
                } else {
                    s.take();
                }
            };
            server.store.update(change).unwrap();
        };
        let call = result(server.call("iphone_open_app", open_app()));
        let (result, ()) = tokio::join!(call, stop);
        assert_eq!(result["structuredContent"]["outcome"], "unknown");
        let detail = result["structuredContent"]["detail"].as_str().unwrap();
        let why = if disconnect {
            "disconnected"
        } else {
            "took control"
        };
        assert!(detail.contains(why), "{detail}");
        let reason = &result["structuredContent"]["reason"];
        assert_eq!(reason == "taken_over", !disconnect, "{reason}");
        assert_eq!(server.phone.actions(), [format!("open {APP}")]);
    }
}

#[tokio::test]
async fn a_disconnected_agent_is_refused_at_once() {
    let server = start(Fake::default()).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    server
        .store
        .update(|s| s.connections.remove(&server.id))
        .unwrap();
    let access = Some(&*server.tokens.access);
    assert_eq!(server.refusal(access, "iphone_tap").await.0, 401);
    server.assert_untouched();
    let refresh = [
        ("grant_type", "refresh_token"),
        ("client_id", "test"),
        ("refresh_token", &*server.tokens.refresh),
    ];
    assert_eq!(server.token_error(&refresh).await, "invalid_grant");
    // Others stay.
    let status = server.call_as(Some(&other.access), "iphone_status", json!({}));
    assert_eq!(status.send().await.unwrap().status(), 200);
    server.store.update(|s| s.connections.clear()).unwrap();
    assert_eq!(
        server.refusal(Some(&other.access), "iphone_tap").await.0,
        401
    );
}

/// Tries every tool with a capture that would be right.
async fn assert_blocked(server: &Server, capture: u64) {
    let before = server.phone.actions();
    for tool in ["iphone_screenshot", "iphone_read_screen"] {
        let look = result(server.call(tool, json!({}))).await;
        assert_eq!(look["isError"], true);
        assert_eq!(images(&look), 0);
        let text = look["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("blocked"), "{tool}: {text}");
    }
    for (tool, mut arguments) in [
        ("iphone_tap", json!({ "x": 0.5, "y": 0.5 })),
        ("iphone_scroll", json!({ "direction": "up" })),
        ("iphone_open_app", json!({ "app": "com.example.other" })),
        (
            "iphone_enter_text",
            json!({ "text": "x", "keyboard": "english" }),
        ),
    ] {
        arguments["capture"] = capture.into();
        let got = result(server.call(tool, arguments)).await;
        assert_eq!(got["structuredContent"]["outcome"], "not_sent", "{tool}");
        let why = got["structuredContent"]["detail"].as_str().unwrap();
        assert!(why.contains("blocked") && !why.contains(VAULT), "{why}");
    }
    assert_eq!(server.phone.actions(), before);
}

#[tokio::test]
async fn protected_apps_can_be_neither_seen_nor_used() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    for front in [
        app_in_front("COM.apple.passwords"),
        Front::Hidden,
        Front::Unclear("two apps".into()),
    ] {
        server.phone.show(front);
        assert_blocked(&server, capture).await;
        // Status is allowed, and does not say which app it is.
        let status = result(server.call("iphone_status", json!({}))).await;
        let status = status["content"][0]["text"].as_str().unwrap();
        assert!(status.contains("blocked") && !status.to_lowercase().contains("passwords"));
    }

    server.phone.show(Front::asked(Asks::Location));
    assert_blocked(&server, capture).await;
    for tool in ["iphone_status", "iphone_screenshot"] {
        let told = result(server.call(tool, json!({}))).await.to_string();
        assert!(told.contains("asks something about the location"), "{told}");
        assert!(told.contains("answer it on the iPhone"), "{told}");
    }

    server.phone.show(app_in_front(APP));
    let open = json!({ "app": VAULT });
    assert_eq!(server.outcome("iphone_open_app", open).await.0, "not_sent");
    // Neither by its name, nor with anything added to its ID.
    for almost in [
        "Passwords",
        "com.apple.Passwords ",
        "com.apple.Passwords\0",
        "",
        "x",
    ] {
        let open = json!({ "app": almost });
        assert_eq!(server.outcome("iphone_open_app", open).await.0, "not_sent");
    }
    server.assert_untouched();
    // It came to the front while the picture was taken.
    server.phone.show_during_look(app_in_front(VAULT));
    let look = result(server.call("iphone_screenshot", json!({}))).await;
    assert_eq!(look["isError"], true);
    assert_eq!(look["content"][0]["type"], "text");
}

#[tokio::test]
async fn settings_can_be_opened_and_neither_seen_nor_used() {
    let server = start(Fake::default()).await;
    let open = |app: &str| json!({ "app": app });
    let refused = server.outcome("iphone_open_app", open(state::SETTINGS));
    assert_eq!(refused.await.0, "not_sent");
    server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
    let refused = server.outcome("iphone_open_app", open(VAULT));
    assert_eq!(refused.await.0, "not_sent");

    let capture = server.look().await;
    // However it is written.
    for app in [state::SETTINGS, "com.apple.preferences"] {
        let opened = result(server.call("iphone_open_app", open(app))).await;
        let told = &opened["structuredContent"];
        assert_eq!((&told["outcome"], images(&opened)), (&json!("sent"), 0));
        assert!(told["detail"].to_string().contains("show them the way"));
        server.phone.show(app_in_front(app));
        for (tool, arguments) in [
            ("iphone_screenshot", json!({})),
            (
                "iphone_tap",
                json!({ "x": 0.5, "y": 0.5, "capture": capture }),
            ),
            (
                "iphone_scroll",
                json!({ "direction": "up", "capture": capture }),
            ),
        ] {
            let before = server.phone.actions();
            let got = result(server.call(tool, arguments)).await;
            assert!(got["isError"] == true && images(&got) == 0, "{tool}: {got}");
            assert!(got.to_string().contains("show them the way"), "{got}");
            assert_eq!(server.phone.actions(), before, "{tool}");
        }
    }
    // Agents get out of it by themselves.
    let (outcome, _) = server.outcome("iphone_open_app", open(APP)).await;
    assert_eq!(outcome, "sent");
    server.look().await;
    // Nothing else goes on in it.
    let steps = json!([
        { "action": "open_app", "app": state::SETTINGS },
        { "action": "tap", "name": "Pick" }
    ]);
    let before = server.phone.actions();
    let batch = server.batch(steps).await;
    assert_eq!(batch["structuredContent"]["outcome"], "not_sent", "{batch}");
    assert_eq!(server.phone.actions(), before);
}

/// The first screen of Settings.
fn settings_tree() -> RawTree {
    let row = |name: &str, line: u8, id: &str, traits| RawElement {
        name: Some(name.into()),
        identifier: Some(format!("com.apple.settings.{id}")),
        frame: Some([20.0, 100.0 * f64::from(line), 350.0, 50.0]),
        traits: Some(traits),
        ..RawElement::default()
    };
    RawTree {
        app_name: Some("Settings".into()),
        has_ids: true,
        elements: vec![
            row("Somebody", 1, "primaryAppleAccount", 1),
            row("Airplane", 2, "airplaneMode", 1 | 1 << 53),
            row("General", 3, "general", 1),
        ],
        ..keypad_tree()
    }
}

#[tokio::test]
async fn agents_read_a_part_of_settings_and_open_its_screens() {
    let server = start(Fake::default()).await;
    server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
    server.phone.shows(settings_tree());
    let (outcome, _) = server
        .outcome("iphone_open_app", json!({ "app": state::SETTINGS }))
        .await;
    assert_eq!(outcome, "sent");

    let read = result(server.call("iphone_read_screen", json!({}))).await;
    assert_eq!(images(&read), 0);
    let text = read.to_string();
    assert!(
        text.contains("Airplane") && text.contains("General"),
        "{text}"
    );
    assert!(!text.contains("Somebody"), "{text}");

    let before = server.phone.actions();
    let screen = read_now(&server).await;
    for (refused, why) in [
        (
            json!({ "name": "Airplane Mode", "screen": screen }),
            "only a row",
        ),
        (
            json!({ "name": "Somebody", "screen": screen }),
            "nothing on the screen",
        ),
        (
            json!({ "name": "General", "screen": screen, "press": "long" }),
            "only a row",
        ),
    ] {
        let got = result(server.call("iphone_tap", refused)).await;
        assert_eq!(got["structuredContent"]["outcome"], "not_sent", "{got}");
        assert!(got.to_string().contains(why), "{got}");
        assert_eq!(images(&got), 0);
    }
    assert_eq!(server.phone.actions(), before);

    let general = json!({ "name": "General", "screen": screen });
    let tapped = result(server.call("iphone_tap", general.clone())).await;
    assert_eq!(tapped["structuredContent"]["outcome"], "sent", "{tapped}");
    assert_eq!(images(&tapped), 0);
    assert!(server.phone.actions() > before);

    // Another protected app stays closed, and so does this one once the owner says so.
    let before = server.phone.actions();
    server.phone.show(app_in_front(VAULT));
    let refused = async |server: &Server| {
        let read = result(server.call("iphone_read_screen", json!({}))).await;
        assert!(read["isError"] == true, "{read}");
        assert!(!read.to_string().contains("General"), "{read}");
        let tap = result(server.call("iphone_tap", general.clone())).await;
        assert_eq!(tap["structuredContent"]["outcome"], "not_sent", "{tap}");
    };
    refused(&server).await;
    server.phone.show(app_in_front(state::SETTINGS));
    server
        .store
        .update(|s| s.protect(state::SETTINGS.into()))
        .unwrap();
    refused(&server).await;
    assert_eq!(server.phone.actions(), before);
}

/// With a known row where a swipe begins.
pub(super) fn long_settings_tree() -> RawTree {
    let mut tree = settings_tree();
    tree.elements[2].frame = Some([20.0, 540.0, 350.0, 50.0]);
    tree
}

async fn open_long_settings(server: &Server) {
    server.phone.show(app_in_front(APP));
    server.phone.shows(long_settings_tree());
    let open = json!({ "app": state::SETTINGS });
    assert_eq!(server.outcome("iphone_open_app", open).await.0, "sent");
}

async fn settings_scroll(server: &Server) -> Value {
    server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
    open_long_settings(server).await;
    json!({ "direction": "down", "screen": read_now(server).await, "answer": "text" })
}

#[tokio::test]
async fn scrolling_in_settings_needs_both_permissions() {
    let server = start(Fake::default()).await;
    let scroll = settings_scroll(&server).await;
    let before = server.phone.actions();
    // Keep the same connection and screen number. Only its permissions change.
    for read in [true, false] {
        server
            .store
            .update(|s| {
                s.connections.get_mut(&server.id).unwrap().rights = Rights {
                    read,
                    control: !read,
                };
            })
            .unwrap();
        let call = server.call("iphone_scroll", scroll.clone());
        if read {
            assert_eq!(call.send().await.unwrap().status(), 403);
        } else {
            let refused = result(call).await;
            let said = &refused["structuredContent"];
            assert_eq!(said["outcome"], "not_sent", "{said}");
            assert_eq!(said["detail"], access::NO_PERMISSION, "{said}");
            assert_eq!(read_after(&refused), None);
            assert_eq!(images(&refused), 0);
        }
        assert_eq!(server.phone.actions(), before);
    }
}

#[tokio::test]
async fn taking_control_while_settings_is_read_again_stops_the_scroll() {
    let server = start(Fake::default()).await;
    let scroll = settings_scroll(&server).await;
    let before = server.phone.actions();
    let store = server.store.clone();
    server.phone.after_reading(move || {
        store.update(|s| s.take()).unwrap();
    });
    let refused = result(server.call("iphone_scroll", scroll)).await;
    let said = &refused["structuredContent"];
    assert_eq!(said["outcome"], "not_sent", "{said}");
    assert_eq!(said["reason"], "taken_over", "{said}");
    assert_eq!(read_after(&refused), None);
    assert_eq!(images(&refused), 0);
    assert_eq!(server.phone.actions(), before);
}

/// The rest of the rules is tested with the commands and in [`crate::guide`].
#[tokio::test]
async fn agents_scroll_in_settings_only_from_a_known_row() {
    let server = start(Fake::default()).await;
    server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
    let scroll = async |screen: &str, answer: Option<&str>| {
        let mut scroll = json!({ "direction": "down", "screen": screen });
        if let Some(answer) = answer {
            scroll["answer"] = answer.into();
        }
        let done = result(server.call("iphone_scroll", scroll)).await;
        assert_eq!(images(&done), 0, "{done}");
        assert!(!done.to_string().contains("Somebody"), "{done}");
        done
    };
    open_long_settings(&server).await;
    for (answer, told) in [(None, "show them the way"), (Some("text"), "General")] {
        let before = server.phone.actions().len();
        let done = scroll(&read_now(&server).await, answer).await;
        assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
        assert!(done.to_string().contains(told), "{done}");
        assert!(server.phone.actions().len() > before);
    }

    let refused = async |screen: &str, why: &str| {
        let before = server.phone.actions();
        let got = scroll(screen, Some("text")).await;
        assert_eq!(got["structuredContent"]["outcome"], "not_sent", "{got}");
        assert!(got.to_string().contains(why), "{why}: {got}");
        assert_eq!(server.phone.actions(), before, "{why}");
        got
    };
    type Change = fn(&mut RawTree);
    let changes: [(Change, &str); 4] = [
        (|t| t.elements[2].traits = Some(1 | 1 << 53), "no switch"),
        (|t| t.elements[2].traits = Some(1 << 12), "a slider"),
        (
            |t| t.elements[2].frame = Some([20.0, 300.0, 350.0, 50.0]),
            "only begins on a row",
        ),
        (
            |t| {
                t.elements.push(RawElement {
                    name: Some("a".into()),
                    frame: Some([20.0, 700.0, 30.0, 40.0]),
                    traits: Some(1 << 5),
                    ..RawElement::default()
                });
            },
            // The reading showed it already.
            "open it yourself to begin",
        ),
    ];
    for (change, why) in changes {
        let mut tree = long_settings_tree();
        change(&mut tree);
        server.phone.shows(tree);
        refused(&read_now(&server).await, why).await;
    }
    // Somebody typed there.
    server.phone.shows(long_settings_tree());
    assert!(!is_guided(&server).await);

    // It says something else than what the agent has read, also where that is not told.
    open_long_settings(&server).await;
    let screen = read_now(&server).await;
    let mut other = long_settings_tree();
    other.elements[0].name = Some("Else".into());
    server.phone.shows(other);
    let got = refused(&screen, "the screen changed before it").await;
    assert!(got.to_string().contains("General"), "{got}");
    assert!(!got.to_string().contains("Else"), "{got}");

    // The owner opened it.
    open_long_settings(&server).await;
    let screen = read_now(&server).await;
    server.phone.show(app_in_front(APP));
    server.look().await;
    server.phone.show(app_in_front(state::SETTINGS));
    refused(&screen, "open it yourself to begin").await;
    // Another protected app.
    server.phone.show(app_in_front(VAULT));
    refused(&screen, "the user protects the app").await;
}

#[tokio::test]
async fn an_agent_can_still_leave_settings_after_it_opened_a_screen_there() {
    let server = start(Fake::default()).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
    server.phone.shows(settings_tree());
    let open = json!({ "app": state::SETTINGS });
    assert_eq!(server.outcome("iphone_open_app", open).await.0, "sent");
    let general = json!({ "name": "General", "screen": read_now(&server).await });
    assert_eq!(server.outcome("iphone_tap", general).await.0, "sent");
    // It is open for this agent only.
    let read = server.call_as(Some(&other.access), "iphone_read_screen", json!({}));
    assert_eq!(result(read).await["isError"], true);
    let home = json!({ "steps": [{ "action": "home" }], "show": false });
    let refused = server.call_as(Some(&other.access), "iphone_batch", home.clone());
    let refused = result(refused).await;
    assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
    assert_eq!(server.outcome("iphone_batch", home).await.0, "sent");
}

#[tokio::test]
async fn an_agent_does_not_leave_settings_after_a_sign_that_the_owner_uses_the_phone() {
    let home = json!({ "steps": [{ "action": "home" }], "show": false });
    let away = |server: &Server| {
        let phone = server.phone.clone();
        move || phone.show(app_in_front(APP))
    };
    for sign in ["none", "typing", "reading", "tapping"] {
        let server = start(Fake::default()).await;
        server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
        server.phone.shows(settings_tree());
        let open = json!({ "app": state::SETTINGS });
        assert_eq!(server.outcome("iphone_open_app", open).await.0, "sent");
        let general = json!({ "name": "General", "screen": read_now(&server).await });
        match sign {
            "typing" => {
                let mut tree = settings_tree();
                tree.elements.push(RawElement {
                    name: Some("a".into()),
                    frame: Some([20.0, 700.0, 30.0, 40.0]),
                    traits: Some(1 << 5),
                    ..RawElement::default()
                });
                server.phone.shows(tree);
                assert_eq!(server.outcome("iphone_tap", general).await.0, "not_sent");
            }
            "reading" => {
                server.phone.after_reading(away(&server));
                let refused = result(server.call("iphone_read_screen", json!({}))).await;
                assert_eq!(refused["isError"], true, "{refused}");
            }
            "tapping" => {
                server.phone.after_reading(away(&server));
                assert_eq!(server.outcome("iphone_tap", general).await.0, "not_sent");
            }
            _ => {}
        }
        server.phone.show(app_in_front(state::SETTINGS));
        let expected = if sign == "none" { "sent" } else { "not_sent" };
        let (outcome, _) = server.outcome("iphone_batch", home.clone()).await;
        assert_eq!(outcome, expected, "{sign}");
    }
}

#[tokio::test]
async fn agents_leave_settings_by_themselves() {
    for (way, front) in [("home", Front::Home), ("back", app_in_front(APP))] {
        let server = start(Fake::default()).await;
        server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
        for app in [APP, state::SETTINGS] {
            let (outcome, _) = server
                .outcome("iphone_open_app", json!({ "app": app }))
                .await;
            assert_eq!(outcome, "sent");
        }
        let steps = json!({ "steps": [{ "action": way }] });
        let left = result(server.call("iphone_batch", steps)).await;
        assert_eq!(left["structuredContent"]["outcome"], "sent", "{left}");
        assert_eq!(server.phone.front_now(), front, "{way}");
    }
}

/// The ways to leave an app without touching anything in it, and without a picture of
/// what comes next.
fn leaving() -> [(&'static str, Value); 3] {
    let steps = |way: &str| json!({ "steps": [{ "action": way }], "show": false });
    [
        ("iphone_batch", steps("home")),
        ("iphone_batch", steps("back")),
        ("iphone_open_app", json!({ "app": APP, "show": false })),
    ]
}

#[tokio::test]
async fn settings_that_an_agent_did_not_open_is_left_to_the_owner() {
    let server = start(Fake::default()).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
    let is_refused = async |token: &str, when: &str| {
        let open = ("iphone_open_app", json!({ "app": state::SETTINGS }));
        for (tool, arguments) in leaving().into_iter().chain([open]) {
            let before = server.phone.actions();
            let got = result(server.call_as(Some(token), tool, arguments)).await;
            assert_eq!(got["structuredContent"]["outcome"], "not_sent", "{when}");
            assert!(got.to_string().contains("show them the way"), "{got}");
            assert_eq!(server.phone.actions(), before, "{when}");
        }
    };
    let settings = || server.phone.show(app_in_front(state::SETTINGS));
    server.look().await;
    settings();
    is_refused(&server.tokens.access, "the owner opened it").await;

    let open = json!({ "app": state::SETTINGS });
    server.phone.show(Front::Home);
    let opened = server.outcome("iphone_open_app", open.clone()).await;
    assert_eq!(opened.0, "sent");
    is_refused(&other.access, "another agent opened it").await;
    server.phone.show(app_in_front(APP));
    server.look().await;
    settings();
    is_refused(&server.tokens.access, "something else was in front").await;

    server.phone.show(Front::Home);
    assert_eq!(server.outcome("iphone_open_app", open).await.0, "sent");
    let home = json!({ "steps": [{ "action": "home" }] });
    assert_eq!(server.outcome("iphone_batch", home).await.0, "sent");
    settings();
    is_refused(&server.tokens.access, "it left already").await;
}

/// Whether an agent gets the rows of Settings and can open one of them.
async fn is_guided(server: &Server) -> bool {
    let read = result(server.call("iphone_read_screen", json!({}))).await;
    let is_read = read["isError"] != true;
    let text = read.to_string();
    assert_eq!(text.contains("General"), is_read, "{text}");
    assert_eq!(text.contains("open it yourself to begin"), !is_read);
    // Another one for a tap, because a reading that was refused has no number.
    let before = server.phone.actions();
    let general = json!({ "name": "General", "screen": "1" });
    let tapped = result(server.call("iphone_tap", general)).await.to_string();
    let is_tapped = !tapped.contains("open it yourself to begin");
    assert_eq!(is_tapped, is_read, "{tapped}");
    assert!(is_tapped || server.phone.actions() == before);
    is_read
}

#[tokio::test]
async fn agents_get_nothing_of_settings_that_the_owner_opened() {
    let server = start(Fake::default()).await;
    server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
    server.phone.shows(settings_tree());
    server.phone.show(app_in_front(state::SETTINGS));
    assert!(!is_guided(&server).await);

    server.phone.show(Front::Home);
    let open = json!({ "app": state::SETTINGS });
    let opened = server.outcome("iphone_open_app", open.clone()).await;
    assert_eq!(opened.0, "sent");
    assert!(is_guided(&server).await);

    // The owner had control, and gave it back somewhere else or there.
    for (front, expected) in [(Front::Home, false), (app_in_front(state::SETTINGS), true)] {
        server.store.update(|s| s.take()).unwrap();
        assert_eq!(
            server.outcome("iphone_open_app", open.clone()).await.0,
            "not_sent"
        );
        server.phone.show(front);
        server.store.update(|s| s.give()).unwrap();
        // It asks what is in front when it notices that.
        assert_eq!(is_guided_soon(&server).await, expected);
    }
}

/// The owner goes away and opens Settings again. Nobody asks for anything meanwhile.
#[tokio::test]
async fn settings_that_the_owner_opened_again_is_not_for_agents() {
    let phone = Fake::default();
    phone.tells();
    let server = start(phone).await;
    server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
    server.phone.shows(settings_tree());
    let open = json!({ "app": state::SETTINGS });
    for between in [Front::Home, app_in_front(APP)] {
        server.phone.show(app_in_front(APP));
        let opened = server.outcome("iphone_open_app", open.clone()).await;
        assert_eq!(opened.0, "sent");
        sleep(Duration::from_millis(300)).await;
        assert!(is_guided(&server).await);
        server.phone.show(between);
        sleep(Duration::from_millis(300)).await;
        server.phone.show(app_in_front(state::SETTINGS));
        sleep(Duration::from_millis(300)).await;
        assert!(!is_guided(&server).await);
    }
}

/// Settings comes to the front only after the server has asked what is there.
async fn is_guided_soon(server: &Server) -> bool {
    tokio::time::sleep(Duration::from_secs(1)).await;
    server.phone.show(app_in_front(state::SETTINGS));
    is_guided(server).await
}

#[tokio::test]
async fn an_agent_leaves_settings_without_a_look_after_the_owner_gave_control_back() {
    for (tool, arguments) in leaving() {
        let server = start(Fake::default()).await;
        server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
        for app in [APP, state::SETTINGS] {
            let open = json!({ "app": app });
            assert_eq!(server.outcome("iphone_open_app", open).await.0, "sent");
        }
        server.store.update(|s| s.take()).unwrap();
        server.store.update(|s| s.give()).unwrap();
        let left = result(server.call(tool, arguments)).await;
        assert_eq!(left["structuredContent"]["outcome"], "sent", "{left}");
        // Every other input still needs it.
        let before = server.phone.actions();
        for (tool, arguments) in leaving() {
            let refused = result(server.call(tool, arguments)).await;
            assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
            let why = "the user had control of the iPhone";
            assert!(refused.to_string().contains(why), "{refused}");
        }
        assert_eq!(server.phone.actions(), before);
        server.look().await;
        assert_eq!(
            server.outcome("iphone_open_app", open_app()).await.0,
            "sent"
        );
    }
    // Control came back in another app.
    let server = start(Fake::default()).await;
    server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
    server.look().await;
    server.store.update(|s| s.take()).unwrap();
    server.store.update(|s| s.give()).unwrap();
    assert_eq!(
        server.outcome("iphone_open_app", open_app()).await.0,
        "not_sent"
    );
    server.phone.show(app_in_front(state::SETTINGS));
    for (tool, arguments) in leaving() {
        assert_eq!(server.outcome(tool, arguments).await.0, "not_sent");
    }
}

#[tokio::test]
async fn an_agent_that_missed_the_answer_in_settings_can_leave_it() {
    // It is still opening when the agent hangs up.
    let server = start(Fake::with(Trouble::Slow)).await;
    server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": server.look().await });
    let tap = ("iphone_tap", tap);
    let is_refused = async |(tool, arguments): (&str, Value)| {
        let before = server.phone.actions();
        let refused = result(server.call(tool, arguments)).await;
        assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
        let why = "your connection ended before";
        assert!(refused.to_string().contains(why), "{refused}");
        assert_eq!(server.phone.actions(), before);
    };
    let open = json!({ "app": state::SETTINGS });
    abandon(&server, "iphone_open_app", open).await;
    assert_eq!(server.phone.front_now(), app_in_front(state::SETTINGS));
    is_refused(tap.clone()).await;
    let [(tool, home), ..] = leaving();
    assert_eq!(server.outcome(tool, home).await.0, "sent");
    // Everywhere else it still has to look.
    for order in leaving().into_iter().chain([tap]) {
        is_refused(order).await;
    }
}

#[tokio::test]
async fn protecting_settings_again_stops_opening_it() {
    let server = start(Fake::with(Trouble::Silence)).await;
    server.store.update(|s| s.guide(state::SETTINGS)).unwrap();
    server.look().await;
    let protect = async {
        in_use(&server.phone).await;
        let protect = |s: &mut state::State| s.protect(state::SETTINGS.into());
        server.store.update(protect).unwrap();
    };
    let open = server.call("iphone_open_app", json!({ "app": state::SETTINGS }));
    let (opened, ()) = tokio::join!(result(open), protect);
    let told = &opened["structuredContent"];
    assert_eq!(told["outcome"], "unknown", "{told}");
    assert!(told["detail"].to_string().contains("protects"), "{told}");
}

#[tokio::test]
async fn the_screen_is_read_as_text_and_that_is_no_look() {
    let server = start(Fake::default()).await;
    let read = result(server.call("iphone_read_screen", json!({}))).await;
    assert_ne!(read["isError"], true, "{read}");
    let text = read["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with(crate::elements::NOTE), "{text}");
    assert!(text.contains("\nbutton \"Pick\" @195,120\n"), "{text}");
    assert!(text.contains("\"Password\" value=withheld"), "{text}");
    let sizes = result(server.call("iphone_read_screen", json!({ "sizes": true }))).await;
    let sizes = sizes["content"][0]["text"].as_str().unwrap();
    assert!(
        sizes.contains("\nbutton \"Pick\" @195,120 350x40\n"),
        "{sizes}"
    );
    assert!(!read.to_string().contains("hunter2"));
    assert!(!text.contains("value:56"), "{text}");
    let read = |part| result(server.call("iphone_read_screen", part));
    let outline = read(json!({ "outline": true })).await.to_string();
    // So short that an outline would save nothing.
    assert!(outline.contains("this is the whole screen"), "{outline}");
    assert!(outline.contains("Pick"), "{outline}");
    let section = read(json!({ "section": "start" })).await.to_string();
    assert!(section.contains("Pick"), "{section}");
    let none = read(json!({ "section": "Other" })).await;
    assert_eq!(none["isError"], true);
    let summary = read(json!({ "summary": "ko" })).await.to_string();
    assert!(
        summary.contains("입니다") && summary.contains("Pick"),
        "{summary}"
    );
    assert!(
        !summary.contains("@195,120") && !summary.contains("hunter2"),
        "{summary}"
    );
    for mixed in [
        json!({ "summary": "en", "outline": true }),
        json!({ "summary": "en", "choices": "" }),
    ] {
        assert_eq!(read(mixed).await["isError"], true);
    }
    let partly = start(Fake::default()).await;
    partly.phone.shows(RawTree {
        elements: vec![RawElement::default()],
        has_gaps: true,
        ..RawTree::default()
    });
    let none = partly.call("iphone_read_screen", json!({ "section": "Other" }));
    let none = result(none).await;
    assert!(none.to_string().contains("Read it again"), "{none}");
    let with_ids = result(server.call("iphone_read_screen", json!({ "ids": true }))).await;
    assert!(with_ids.to_string().contains("value:56"), "{with_ids}");
    assert_eq!(server.phone.looks(), 0);
    let open = server.outcome("iphone_open_app", open_app()).await;
    assert_eq!(open.0, "sent");
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": 1 });
    let fresh = start(Fake::default()).await;
    result(fresh.call("iphone_read_screen", json!({}))).await;
    assert_eq!(fresh.outcome("iphone_tap", tap).await.0, "not_sent");
    fresh.assert_untouched();

    server.phone.trouble(Trouble::NoText);
    let read = result(server.call("iphone_read_screen", json!({}))).await;
    assert_eq!(read["isError"], true);
    log_ends_with(&server.store, "iphone_read_screen", "failed").await;
    let entries = journal::read(&server.store, 100).unwrap();
    let got: Vec<_> = entries.iter().map(|e| (&*e.action, &*e.result)).collect();
    assert!(got.contains(&("iphone_read_screen", "ok")), "{got:?}");
    assert!(got.contains(&("iphone_read_screen", "failed")), "{got:?}");
}

/// The number of the screen that the agent reads now.
async fn read_now(server: &Server) -> String {
    screen_of(&result(server.call("iphone_read_screen", json!({}))).await)
}

/// The number of the screen that an agent read.
fn screen_of(read: &Value) -> String {
    screen_number(read["content"][0]["text"].as_str().unwrap())
}

pub(super) fn screen_number(text: &str) -> String {
    let screen = text.split("screen ").nth(1).unwrap();
    screen.split(' ').next().unwrap().into()
}

#[tokio::test]
async fn agents_that_were_disconnected_take_no_screens_from_others() {
    let server = start(keypad()).await;
    let mut others = Vec::new();
    for _ in 0..63 {
        let (id, other) = connect(&server.store, Rights::ALL, &server.site.resource());
        let read = server.call_as(Some(&other.access), "iphone_read_screen", json!({}));
        assert_ne!(result(read).await["isError"], true);
        others.push(id);
    }
    let disconnect = |s: &mut state::State| s.connections.retain(|id, _| !others.contains(id));
    server.store.update(disconnect).unwrap();
    // One that fails does not count.
    server.phone.show(Front::Locked);
    let locked = result(server.call("iphone_read_screen", json!({}))).await;
    assert_eq!(locked["isError"], true);
    server.phone.show(app_in_front(APP));
    let screen = read_now(&server).await;
    for _ in 0..7 {
        read_now(&server).await;
    }
    let tap = json!({ "name": "Secret plan", "screen": screen, "show": false });
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "sent");
}

#[tokio::test]
async fn a_failed_reading_takes_no_place() {
    let server = start(keypad()).await;
    let screen = read_now(&server).await;
    for _ in 0..9 {
        let failed = json!({ "section": "not there" });
        let failed = result(server.call("iphone_read_screen", failed)).await;
        assert_eq!(failed["isError"], true);
    }
    let tap = json!({ "name": "Secret plan", "screen": screen, "show": false });
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "sent");
}

#[tokio::test]
async fn the_text_of_an_opened_app_belongs_to_who_opened_it() {
    let server = start(keypad()).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    let open = json!({ "app": APP, "answer": "text" });
    let opened = result(server.call("iphone_open_app", open)).await;
    let mut texts = opened["content"].as_array().unwrap().iter();
    let screen = texts
        .find_map(|c| c["text"].as_str()?.split("\nscreen ").nth(1))
        .unwrap_or_else(|| panic!("{opened}"));
    let screen = screen.split(' ').next().unwrap();
    // So that the other one has read something too.
    let read = server.call_as(Some(&other.access), "iphone_read_screen", json!({}));
    assert_ne!(result(read).await["isError"], true);
    let tap = json!({ "name": "Secret plan", "screen": screen, "show": false });
    let theirs = server.call_as(Some(&other.access), "iphone_tap", tap.clone());
    let theirs = result(theirs).await;
    assert_eq!(theirs["structuredContent"]["outcome"], "not_sent");
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "sent");
}

/// The number of the screen in an answer that has a text or a short list.
fn screen_in(answer: &Value) -> String {
    let content = answer["content"].as_array().unwrap().iter();
    let texts = content.map(|part| &part["text"]);
    let mut texts = texts.chain([&answer["structuredContent"]["detail"]]);
    let screen = texts.find_map(|text| text.as_str()?.split("\nscreen ").nth(1));
    let screen = screen.unwrap_or_else(|| panic!("no screen in {answer}"));
    screen.split_whitespace().next().unwrap().into()
}

/// Nobody but who asked can name the screen that came with this answer.
async fn assert_belongs_to_who_asked(server: &Server, answer: &Value, name: &str) {
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    // So that the other one has read something too.
    let read = server.call_as(Some(&other.access), "iphone_read_screen", json!({}));
    assert_ne!(result(read).await["isError"], true);
    let tap = json!({ "name": name, "screen": screen_in(answer), "answer": "nothing" });
    let before = server.phone.actions().len();
    let theirs = server.call_as(Some(&other.access), "iphone_tap", tap.clone());
    let theirs = result(theirs).await;
    assert_eq!(theirs["structuredContent"]["outcome"], "not_sent");
    assert_eq!(server.phone.actions().len(), before);
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "sent");
}

#[tokio::test]
async fn the_text_after_an_input_belongs_to_who_asked_for_it() {
    for (tool, mut order) in [
        ("iphone_tap", json!({ "x": 0.5, "y": 0.5 })),
        ("iphone_tap", json!({ "name": "Secret plan" })),
        ("iphone_scroll", json!({ "direction": "down" })),
        (
            "iphone_enter_text",
            json!({ "text": "ab", "keyboard": "english" }),
        ),
    ] {
        let server = start(keypad()).await;
        if order["name"].is_null() {
            order["capture"] = server.look().await.into();
        } else {
            order["screen"] = read_now(&server).await.into();
        }
        order["answer"] = "text".into();
        let done = result(server.call(tool, order)).await;
        assert_belongs_to_who_asked(&server, &done, "Secret plan").await;
    }
}

/// Two things are called "7", a button and a text below it.
fn keypad() -> Fake {
    let phone = Fake::default();
    phone.shows(keypad_tree());
    phone
}

fn keypad_tree() -> RawTree {
    let element = |name: &str, y, traits| RawElement {
        name: Some(name.into()),
        frame: Some([175.0, y, 40.0, 40.0]),
        traits: Some(traits),
        ..RawElement::default()
    };
    RawTree {
        size: Some((390.0, 800.0)),
        orientation: Some(Orientation::Portrait),
        app_name: Some("Orchard".into()),
        elements: vec![
            element("7", 180.0, 1),
            element("7", 580.0, 1 << 6),
            element("Secret plan", 380.0, 1),
        ],
        has_ended: true,
        ..RawTree::default()
    }
}

/// As with `ohand serve --fake`, which the README gives to try the server.
#[tokio::test]
async fn the_pretend_iphone_can_be_tapped_by_name() {
    let server = start(Fake::default()).await;
    let tap = json!({ "name": "Pick", "screen": read_now(&server).await, "show": false });
    let tapped = result(server.call("iphone_tap", tap)).await;
    assert_eq!(tapped["structuredContent"]["outcome"], "sent", "{tapped}");
}

#[tokio::test]
async fn a_refusal_says_what_to_do_next() {
    let phone = Fake::default();
    phone.shows(RawTree {
        orientation: None,
        ..keypad_tree()
    });
    let server = start(phone).await;
    let screen = &read_now(&server).await;
    let text = json!({ "text": "hi", "keyboard": "english" });
    for (tool, arguments, next) in [
        (
            "iphone_scroll",
            json!({ "direction": "down" }),
            "iphone_screenshot",
        ),
        ("iphone_enter_text", text, "iphone_read_screen"),
        (
            "iphone_open_app",
            json!({ "app": "Nowhere" }),
            "iphone_names",
        ),
        (
            "iphone_tap",
            json!({ "name": "Secret plan", "screen": screen }),
            "Read the screen again",
        ),
    ] {
        let refused = result(server.call(tool, arguments)).await;
        let report = &refused["structuredContent"];
        assert_eq!(report["outcome"], "not_sent", "{refused}");
        assert!(
            report["detail"].as_str().unwrap().contains(next),
            "{refused}"
        );
    }
    assert!(server.phone.actions().is_empty());

    // Agents are told beforehand what is needed.
    let tools = result(server.modern(Some(&server.tokens.access), "tools/list", json!({}))).await;
    for tool in tools["tools"].as_array().unwrap() {
        let schema = &tool["inputSchema"];
        match tool["name"].as_str().unwrap() {
            // Either of the two ways.
            "iphone_scroll" => assert_eq!(schema["required"], json!(["direction"])),
            "iphone_enter_text" => assert_eq!(schema["required"], json!(["text"])),
            _ => {}
        }
    }
}

#[tokio::test]
async fn an_agent_taps_something_by_its_name_without_a_picture() {
    let server = start(keypad()).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    let screen = &read_now(&server).await;
    for tap in [
        json!({ "name": "Secret plan", "screen": screen, "show": false }),
        json!({ "name": "7", "type": "button", "screen": screen, "show": false }),
        json!({ "name": "7", "number": 2, "screen": screen, "show": false }),
    ] {
        let tapped = result(server.call("iphone_tap", tap)).await;
        assert_eq!(tapped["structuredContent"]["outcome"], "sent");
        // Nobody asked for a picture.
        assert!(!tapped.to_string().contains("picture"), "{tapped}");
    }
    let actions = server.phone.actions();
    let downs: Vec<_> = actions.iter().filter(|a| a.starts_with("down")).collect();
    assert_eq!(downs, ["down 0.5 0.5", "down 0.5 0.25", "down 0.5 0.75"]);
    assert_eq!(server.phone.looks(), 0);

    // It chooses when there are several, and nobody else learns what is there.
    let several = result(server.call("iphone_tap", json!({ "name": "7", "screen": screen }))).await;
    assert_eq!(several["structuredContent"]["outcome"], "not_sent");
    let why = several["structuredContent"]["detail"].as_str().unwrap();
    assert!(
        why.contains("1: button at 195,200; 2: text at 195,600"),
        "{why}"
    );
    let mut both = keypad_tree();
    both.elements.push(RawElement {
        frame: Some([0.0, 0.0, 390.0, 844.0]),
        ..RawElement::default()
    });
    let covered = start(Fake::default()).await;
    covered.phone.shows(both);
    let tap = json!({ "name": "Secret plan", "screen": read_now(&covered).await });
    let tap = result(covered.call("iphone_tap", tap)).await;
    assert_eq!(tap["structuredContent"]["outcome"], "not_sent");
    assert!(tap.to_string().contains("in the same place"), "{tap}");
    covered.assert_untouched();
    let none =
        result(server.call("iphone_tap", json!({ "name": "Nowhere", "screen": screen }))).await;
    assert!(none.to_string().contains("nothing on the screen"), "{none}");
    assert_eq!(server.phone.actions(), actions);
    // Times and random numbers can have any digits in them.
    let without_numbers = |mut entry: Value| {
        let fields = entry.as_object_mut().unwrap();
        fields.retain(|name, _| !["time", "at", "connection"].contains(&name.as_str()));
        entry.to_string()
    };
    let log = logged_actions(&server.store, "iphone_tap", "not_sent").await;
    let log = log.lines().map(|line| serde_json::from_str(line).unwrap());
    let mut told: String = log.map(without_numbers).collect();

    let status = server.call_as(Some(&other.access), "iphone_status", json!({}));
    // After it comes only how long that took.
    told.push_str(&result(status).await["content"][0].to_string());
    // The owner's page neither.
    let desk = desk_for(&keypad(), Switch::default());
    for name in ["7", "Nowhere"] {
        let named = Order::TapNamed {
            named: Named {
                name: name.into(),
                kind: None,
                number: None,
                screen: None,
            },
            press: Press::Once,
            then: crate::serve::desk::Then::Nothing,
        };
        desk.submit(caller(), named).await;
    }
    for event in desk.live().events() {
        told.push_str(&without_numbers(json!(event)));
    }
    assert!(
        told.contains("iphone_tap") && told.contains("input.tap"),
        "{told}"
    );
    for hidden in ["Secret", "Nowhere", "exactly this name", "button"] {
        assert!(!told.contains(hidden), "{hidden}: {told}");
    }
    // Where it is. A time may have these digits in the middle.
    let mut numbers = told.split(|c: char| !c.is_ascii_digit());
    assert!(!numbers.any(|n| n == "195"), "{told}");
}

#[tokio::test]
async fn a_tap_by_name_needs_both_permissions() {
    let server = start(keypad()).await;
    let control = Rights {
        read: false,
        control: true,
    };
    let (_, tokens) = connect(&server.store, control, &server.site.resource());
    for name in ["Secret plan", "7", "Nowhere"] {
        let tap = json!({ "name": name, "screen": "1-1" });
        let tap = result(server.call_as(Some(&tokens.access), "iphone_tap", tap)).await;
        assert_eq!(tap["structuredContent"]["outcome"], "not_sent");
        assert_eq!(tap["structuredContent"]["detail"], access::NO_PERMISSION);
    }
    server.assert_untouched();
}

/// Two buttons to tap with a number, and one that needs its name.
fn recipes(first: &str) -> Fake {
    let phone = keypad();
    phone.shows(recipes_tree(first));
    phone
}

fn recipes_tree(first: &str) -> RawTree {
    let mut tree = keypad_tree();
    tree.elements[0].name = Some(first.into());
    tree.elements[1].name = Some("Delete".into());
    tree.elements[1].traits = Some(1);
    tree
}

async fn choices(server: &Server, goal: &str) -> Value {
    result(server.call("iphone_read_screen", json!({ "choices": goal }))).await
}

#[tokio::test]
async fn an_agent_picks_by_number_and_gets_the_next_list() {
    let server = start(recipes("Recipes")).await;
    let list = choices(&server, "open the secret plan").await;
    let text = list["content"][0]["text"].as_str().unwrap();
    let expected = "\n1 \"Secret plan\"\n2 \"Recipes\"\n3! \"Delete\"\n0 none of these\n";
    assert!(text.starts_with(crate::elements::NOTE), "{text}");
    assert!(text.contains(expected), "{text}");
    // It says how this agent goes on, not how the commands do.
    assert!(!text.contains("ohand"), "{text}");
    assert!(
        text.contains("its `type` for a field without a name"),
        "{text}"
    );

    let screen = screen_in(&list);
    let pick = json!({ "pick": 1, "screen": screen, "answer": "choices", "goal": "recipes" });
    let picked = result(server.call("iphone_tap", pick)).await;
    assert_eq!(picked["structuredContent"]["outcome"], "sent", "{picked}");
    assert_eq!(images(&picked), 0);
    // Only once, and as it is.
    let content = picked["content"].as_array().unwrap();
    let next = content.last().unwrap()["text"].as_str().unwrap();
    assert!(next.contains("\n1 \"Recipes\"\n"), "{next}");
    assert_eq!(picked.to_string().matches("none of these").count(), 1);
    // The next one counts, and a tap by name can have a list too.
    let screen = screen_in(&picked);
    let tap = json!({ "name": "Delete", "screen": screen, "answer": "choices" });
    let tapped = result(server.call("iphone_tap", tap)).await;
    assert_eq!(tapped["structuredContent"]["outcome"], "sent", "{tapped}");
    let pick = json!({ "pick": 1, "screen": screen_in(&tapped), "show": false });
    let last = result(server.call("iphone_tap", pick)).await;
    assert_eq!(last["structuredContent"]["outcome"], "sent", "{last}");
    assert!(last["structuredContent"]["detail"].is_null(), "{last}");
    let actions = server.phone.actions();
    let downs: Vec<_> = actions.iter().filter(|a| a.starts_with("down")).collect();
    assert_eq!(downs, ["down 0.5 0.5", "down 0.5 0.75", "down 0.5 0.25"]);
    assert_eq!(server.phone.looks(), 0);
    let log = logged_actions(&server.store, "iphone_tap", "sent").await;
    for private in ["Recipes", "Delete", "Secret", "recipes", "secret"] {
        assert!(!log.contains(private), "{private}: {log}");
    }
}

#[tokio::test]
async fn a_short_list_says_when_several_fit_the_goal_equally_well() {
    const LINE: &str = "0 none of these\n(1 and 2 fit the goal equally well)\n";
    let server = start(recipes("Secret recipes")).await;
    let list = choices(&server, "secret").await;
    let text = list["content"][0]["text"].as_str().unwrap();
    assert!(text.contains(LINE), "{text}");
    let pick = json!({ "pick": 1, "screen": screen_in(&list), "answer": "choices" });
    let picked = result(server.call("iphone_tap", pick)).await;
    assert_eq!(picked["structuredContent"]["outcome"], "sent", "{picked}");
    assert!(read_after(&picked).unwrap().contains(LINE), "{picked}");
    for goal in ["", "weather", "secret recipes"] {
        let list = choices(&server, goal).await;
        assert!(!list.to_string().contains("equally well"), "{list}");
    }
}

#[tokio::test]
async fn every_action_can_answer_with_a_short_list() {
    let server = start(recipes("Recipes")).await;
    let list = |answer: &Value| read_after(answer).unwrap().to_owned();
    let open = json!({ "app": APP, "answer": "choices", "goal": "recipes" });
    let opened = result(server.call("iphone_open_app", open)).await;
    assert!(list(&opened).contains("\n1 \"Recipes\"\n"), "{opened}");
    // The goal stays the same.
    let pick = json!({ "pick": 1, "screen": screen_in(&opened), "answer": "choices" });
    let picked = result(server.call("iphone_tap", pick)).await;
    assert_eq!(picked["structuredContent"]["outcome"], "sent", "{picked}");
    assert!(list(&picked).contains("\n1 \"Recipes\"\n"), "{picked}");
    assert_eq!(server.phone.looks(), 0);
    for (tool, mut order) in [
        ("iphone_tap", json!({ "x": 0.5, "y": 0.5 })),
        ("iphone_scroll", json!({ "direction": "down" })),
        (
            "iphone_enter_text",
            json!({ "text": "ab", "keyboard": "english" }),
        ),
    ] {
        order["capture"] = server.look().await.into();
        order["answer"] = "choices".into();
        order["goal"] = "secret".into();
        let done = result(server.call(tool, order)).await;
        assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
        assert!(list(&done).contains("\n1 \"Secret plan\"\n"), "{done}");
        assert_eq!(images(&done), 0);
        let pick = json!({ "pick": 1, "screen": screen_in(&done), "answer": "nothing" });
        assert_eq!(server.outcome("iphone_tap", pick).await.0, "sent", "{tool}");
    }
}

#[tokio::test]
async fn a_goal_that_is_too_long_is_refused_at_once() {
    let server = start(recipes("Recipes")).await;
    let longest = "가".repeat(200);
    let screen = &screen_in(&choices(&server, &longest).await);
    let long = &"가".repeat(201);
    let capture = server.look().await;
    let refused = choices(&server, long).await;
    assert_eq!(refused["isError"], true);
    assert!(refused.to_string().contains("at most 200"), "{refused}");
    for (tool, mut arguments) in [
        ("iphone_tap", json!({ "pick": 1, "screen": screen })),
        ("iphone_tap", json!({ "name": "Recipes", "screen": screen })),
        ("iphone_open_app", json!({ "app": APP })),
        (
            "iphone_scroll",
            json!({ "direction": "down", "capture": capture }),
        ),
        (
            "iphone_enter_text",
            json!({ "text": "a", "keyboard": "english", "capture": capture }),
        ),
    ] {
        arguments["answer"] = "choices".into();
        arguments["goal"] = long.as_str().into();
        let refused = result(server.call(tool, arguments)).await;
        assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
        assert!(refused.to_string().contains("at most 200"), "{refused}");
    }
    server.assert_untouched();
}

#[tokio::test]
async fn a_number_is_refused_when_it_is_not_enough() {
    let server = start(recipes("Recipes")).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    let screen = &screen_in(&choices(&server, "").await);
    let read = &read_now(&server).await;
    for (pick, why) in [
        (json!({ "pick": 0, "screen": screen }), "none of these"),
        (json!({ "pick": 2, "screen": screen }), "by its name"),
        (json!({ "pick": 4, "screen": screen }), "this number"),
        (json!({ "pick": 1, "screen": read }), "last 8"),
        (json!({ "pick": 1, "screen": "no-1" }), "last 8"),
        (json!({ "pick": 1 }), "iphone_read_screen"),
        (
            json!({ "pick": 1, "screen": screen, "name": "Recipes" }),
            "either",
        ),
        (
            json!({ "pick": 1, "screen": screen, "number": 1 }),
            "either",
        ),
        (
            json!({ "x": 0.5, "y": 0.5, "capture": 1, "pick": 1, "screen": screen }),
            "either",
        ),
    ] {
        let refused = result(server.call("iphone_tap", pick)).await;
        assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
        assert!(refused.to_string().contains(why), "{why}: {refused}");
    }
    // Nobody can use the list of someone else, not even right after an own reading.
    let read = server.call_as(Some(&other.access), "iphone_read_screen", json!({}));
    assert_ne!(result(read).await["isError"], true);
    let pick = json!({ "pick": 1, "screen": screen });
    let theirs = result(server.call_as(Some(&other.access), "iphone_tap", pick)).await;
    assert!(theirs.to_string().contains("last 8"), "{theirs}");
    let mixed = json!({ "choices": "", "outline": true });
    let mixed = result(server.call("iphone_read_screen", mixed)).await;
    assert_eq!(mixed["isError"], true);
    server.assert_untouched();
}

#[tokio::test]
async fn a_changed_screen_gives_a_new_list_and_no_tap() {
    let server = start(recipes("Recipes")).await;
    let screen = &screen_in(&choices(&server, "weather").await);
    server.phone.shows(recipes_tree("Weather today"));
    let pick = json!({ "pick": 3, "screen": screen });
    let changed = result(server.call("iphone_tap", pick)).await;
    assert_eq!(changed["structuredContent"]["outcome"], "not_sent");
    let detail = changed["structuredContent"]["detail"].as_str().unwrap();
    // For the same goal as before.
    assert!(detail.contains("\n1 \"Weather today\"\n"), "{detail}");
    server.assert_untouched();
    let pick = json!({ "pick": 1, "screen": screen_in(&changed), "show": false });
    assert_eq!(server.outcome("iphone_tap", pick).await.0, "sent");
}

#[tokio::test]
async fn a_tap_by_number_stops_when_something_changed_while_reading() {
    for change in what_ends_a_tap() {
        let server = start(recipes("Recipes")).await;
        let screen = screen_in(&choices(&server, "recipes").await);
        let store = server.store.clone();
        server
            .phone
            .after_reading(move || store.update(change).unwrap());
        let pick = json!({ "pick": 1, "screen": screen, "answer": "choices" });
        let picked = result(server.call("iphone_tap", pick)).await;
        assert_eq!(
            picked["structuredContent"]["outcome"], "not_sent",
            "{picked}"
        );
        for private in ["Recipes", "Secret", "Delete"] {
            assert!(!picked.to_string().contains(private), "{picked}");
        }
        server.assert_untouched();
    }
}

#[tokio::test]
async fn the_next_list_follows_the_rules_for_looking() {
    // A protected app came to the front, so the tap counts and the list stays away.
    let server = start(recipes("Recipes")).await;
    let screen = screen_in(&choices(&server, "").await);
    let phone = server.phone.clone();
    server
        .phone
        .during_input(move || phone.show(app_in_front(VAULT)));
    let pick = json!({ "pick": 1, "screen": screen, "answer": "choices" });
    let picked = result(server.call("iphone_tap", pick)).await;
    assert_eq!(picked["structuredContent"]["outcome"], "sent", "{picked}");
    for private in ["Secret", VAULT, "Recipes"] {
        assert!(!picked.to_string().contains(private), "{picked}");
    }
    assert!(picked.to_string().contains("No list"), "{picked}");

    // A list alone is no look after the user had control.
    let server = start(recipes("Recipes")).await;
    take_and_give(&server.store)();
    let pick = json!({ "pick": 1, "screen": screen_in(&choices(&server, "").await) });
    let refused = result(server.call("iphone_tap", pick)).await;
    assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
    server.assert_untouched();
    read_now(&server).await;
    let pick = json!({ "pick": 1, "screen": screen_in(&choices(&server, "").await) });
    assert_eq!(server.outcome("iphone_tap", pick).await.0, "sent");

    // Both permissions are needed.
    let rights = Rights {
        read: false,
        control: true,
    };
    let (_, blind) = connect(&server.store, rights, &server.site.resource());
    let pick = json!({ "pick": 1, "screen": screen_in(&choices(&server, "").await) });
    let before = server.phone.actions();
    let refused = server.call_as(Some(&blind.access), "iphone_tap", pick);
    let refused = result(refused).await;
    assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
    assert_eq!(server.phone.actions(), before);
}

#[tokio::test]
async fn nothing_on_the_home_screen_is_tapped_by_name() {
    let phone = keypad();
    phone.shows(RawTree {
        app_name: Some(" ".into()),
        elements: vec![RawElement {
            name: Some("Airplane Mode".into()),
            frame: Some([20.0, 100.0, 60.0, 60.0]),
            traits: Some(1),
            ..RawElement::default()
        }],
        size: Some((390.0, 800.0)),
        orientation: Some(Orientation::Portrait),
        has_ended: true,
        ..RawTree::default()
    });
    phone.show(Front::Home);
    let server = start(phone).await;
    let tap = json!({ "name": "Airplane Mode", "screen": read_now(&server).await });
    let tap = result(server.call("iphone_tap", tap)).await;
    assert!(tap.to_string().contains("Home Screen"), "{tap}");
    server.assert_untouched();
}

#[tokio::test]
async fn a_tap_names_either_a_point_or_a_thing() {
    let server = start(keypad()).await;
    let capture = server.look().await;
    let screen = &read_now(&server).await;
    let without = result(server.call("iphone_tap", json!({ "name": "Secret plan" }))).await;
    assert_eq!(without["structuredContent"]["outcome"], "not_sent");
    assert!(
        without.to_string().contains("iphone_read_screen"),
        "{without}"
    );
    for tap in [
        json!({}),
        json!({ "x": 0.5, "y": 0.5 }),
        json!({ "x": 0.5, "capture": capture }),
        json!({ "name": "7", "number": 1, "screen": screen, "x": 0.5, "y": 0.5, "capture": capture }),
        json!({ "name": "7", "number": 1, "screen": screen, "capture": capture }),
        json!({ "x": 0.5, "y": 0.5, "capture": capture, "number": 1 }),
        json!({ "x": 0.5, "y": 0.5, "capture": capture, "screen": screen }),
        json!({ "name": " ", "screen": screen }),
        json!({ "name": "7", "number": 0, "screen": screen }),
    ] {
        assert_eq!(server.outcome("iphone_tap", tap).await.0, "not_sent");
    }
    server.assert_untouched();
}

/// What the user can change while a tap reads the screen, so that nothing may be tapped.
fn what_ends_a_tap() -> [fn(&mut state::State); 4] {
    [
        |s| {
            s.take();
        },
        |s| s.connections.clear(),
        |s| {
            s.protected.insert(APP.into());
        },
        |s| {
            for connection in s.connections.values_mut() {
                connection.rights.read = false;
            }
        },
    ]
}

/// Without how long it took, which can be any number.
fn without_times(answer: &Value) -> String {
    let mut told = answer["structuredContent"].clone();
    let text: Value = serde_json::from_str(answer["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(told, text);
    told.as_object_mut().unwrap().remove("time");
    told.to_string()
}

#[tokio::test]
async fn a_tap_by_name_stops_when_something_changed_while_reading() {
    for name in ["Secret plan", "7"] {
        let tap = |screen: String| json!({ "name": name, "screen": screen });
        for app in [VAULT, "com.example.other"] {
            let server = start(keypad()).await;
            let screen = read_now(&server).await;
            server.phone.show_during_look(app_in_front(app));
            let tap = result(server.call("iphone_tap", tap(screen))).await;
            assert_eq!(tap["structuredContent"]["outcome"], "not_sent");
            assert!(!without_times(&tap).contains("195"), "{tap}");
            assert!(!tap.to_string().contains(app), "{tap}");
            // There never was one.
            assert!(!tap.to_string().contains("picture"), "{tap}");
            server.assert_untouched();
        }
        for change in what_ends_a_tap() {
            let phone = keypad();
            let server = start(phone).await;
            let screen = read_now(&server).await;
            let store = server.store.clone();
            // Too late for anything that only looks at the rules now and then.
            server
                .phone
                .after_reading(move || store.update(change).unwrap());
            let tap = result(server.call("iphone_tap", tap(screen))).await;
            assert_eq!(tap["structuredContent"]["outcome"], "not_sent", "{tap}");
            assert!(!without_times(&tap).contains("195"), "{tap}");
            server.assert_untouched();
        }
    }
}

#[tokio::test]
async fn an_agent_gets_the_new_screen_when_it_changed_since_it_chose() {
    let server = start(keypad()).await;
    let screen = &read_now(&server).await;
    let tap = |screen: &str| json!({ "name": "Secret plan", "screen": screen, "show": false });
    assert_eq!(server.outcome("iphone_tap", tap(screen)).await.0, "sent");
    let actions = server.phone.actions();
    let mut other = keypad_tree();
    other.elements[1].name = Some("Delete everything?".into());
    server.phone.shows(other);
    let changed = result(server.call("iphone_tap", tap(screen))).await;
    assert_eq!(changed["structuredContent"]["outcome"], "not_sent");
    let detail = changed["structuredContent"]["detail"].as_str().unwrap();
    assert!(
        detail.contains("Delete everything?") && detail.contains(crate::elements::NOTE),
        "{detail}"
    );
    assert!(
        detail.contains("Choose again from the screen below, with its number"),
        "{detail}"
    );
    let old = result(server.call("iphone_tap", tap("1-1"))).await;
    assert!(old.to_string().contains("last 8"), "{old}");
    assert_eq!(server.phone.actions(), actions);
    let told = logged_actions(&server.store, "iphone_tap", "not_sent").await;
    assert!(!told.contains("Delete"), "{told}");
    // Another app says the same.
    let screen = &read_now(&server).await;
    server.phone.show(Front::App("com.example.other".into()));
    let other = result(server.call("iphone_tap", tap(screen))).await;
    assert_eq!(other["structuredContent"]["outcome"], "not_sent");
    assert!(other.to_string().contains("app in front"), "{other}");
    assert_eq!(server.phone.actions(), actions);
}

/// For agents that cannot see pictures.
#[tokio::test]
async fn reading_the_whole_screen_counts_as_looking_for_a_tap_by_name() {
    let server = start(keypad()).await;
    let screen = read_now(&server).await;
    let tap = json!({ "name": "Secret plan", "screen": screen, "show": false });
    abandon(&server, "iphone_tap", tap.clone()).await;
    let before = server.phone.actions();
    assert_eq!(
        server.outcome("iphone_tap", tap.clone()).await.0,
        "not_sent"
    );
    assert_eq!(server.phone.actions(), before);
    result(server.call("iphone_read_screen", json!({}))).await;
    assert_eq!(server.outcome("iphone_tap", tap.clone()).await.0, "sent");

    server.store.update(|s| s.take()).unwrap();
    server.store.update(|s| s.give()).unwrap();
    let before = server.phone.actions();
    assert_eq!(
        server.outcome("iphone_tap", tap.clone()).await.0,
        "not_sent"
    );
    assert_eq!(server.phone.actions(), before);
    // A dialog may be in another part.
    for part in [json!({ "outline": true }), json!({ "section": "start" })] {
        let read = result(server.call("iphone_read_screen", part)).await;
        assert_ne!(read["isError"], true, "{read}");
        let again = server.outcome("iphone_tap", tap.clone()).await;
        assert_eq!(again.0, "not_sent");
    }
    result(server.call("iphone_read_screen", json!({}))).await;
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "sent");
}

/// Opening an app and reading it in one request, by the rules for reading.
#[tokio::test]
async fn an_app_can_be_opened_and_read_at_once() {
    let server = start(keypad()).await;
    let open = |answer: &str| json!({ "app": APP, "answer": answer });
    let text = |answer: &Value| {
        let blocks = answer["content"].as_array().unwrap();
        let mut texts = blocks.iter().filter_map(|b| b["text"].as_str());
        texts
            .find(|t| t.starts_with(crate::elements::NOTE))
            .map(str::to_owned)
    };
    let tap = |screen: &str| json!({ "name": "Secret plan", "screen": screen, "show": false });
    let opened = result(server.call("iphone_open_app", open("text"))).await;
    assert_eq!(opened["structuredContent"]["outcome"], "sent", "{opened}");
    assert_eq!(images(&opened), 0);
    assert!(!opened["structuredContent"].to_string().contains("Secret"));
    let said = text(&opened).unwrap();
    let screen = said
        .split("screen ")
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap();
    assert_eq!(server.outcome("iphone_tap", tap(screen)).await.0, "sent");
    assert_eq!(server.phone.looks(), 0);
    let point = json!({ "x": 0.5, "y": 0.5, "capture": 1 });
    assert_eq!(server.outcome("iphone_tap", point).await.0, "not_sent");
    let log = logged_actions(&server.store, "iphone_tap", "not_sent").await;
    assert!(!log.contains("Secret"), "{log}");

    // The other answers, and how agents asked before.
    for (order, pictures) in [
        (open("nothing"), 0),
        (json!({ "app": APP, "show": false }), 0),
        (open("picture"), 1),
        (json!({ "app": APP }), 1),
    ] {
        let opened = result(server.call("iphone_open_app", order)).await;
        assert_eq!((images(&opened), text(&opened)), (pictures, None));
    }

    // Without the permission to look.
    let blind = Rights {
        read: false,
        control: true,
    };
    let (_, blind) = connect(&server.store, blind, &server.site.resource());
    let call = server.call_as(Some(&blind.access), "iphone_open_app", open("text"));
    let opened = result(call).await;
    assert_eq!(opened["structuredContent"]["outcome"], "sent");
    assert_eq!(text(&opened), None);
}

/// The text after the JSON of an answer, as from reading the screen.
fn read_after(answer: &Value) -> Option<&str> {
    let blocks = answer["content"].as_array().unwrap();
    let mut texts = blocks.iter().filter_map(|b| b["text"].as_str());
    texts.find(|t| t.starts_with(crate::elements::NOTE))
}

/// Tapping or typing and reading the result in one request, by the rules for reading.
#[tokio::test]
async fn a_tap_and_text_can_answer_with_what_the_screen_says() {
    let server = start(keypad()).await;
    let mut screen = read_now(&server).await;
    // Each answer has the number for the next tap by name.
    for name in ["Secret plan", "Secret plan"] {
        let tap = json!({ "name": name, "screen": screen, "answer": "text" });
        let tapped = result(server.call("iphone_tap", tap)).await;
        assert_eq!(tapped["structuredContent"]["outcome"], "sent", "{tapped}");
        assert!(!tapped["structuredContent"].to_string().contains("Secret"));
        let text = read_after(&tapped).unwrap();
        let next = text.split("screen ").nth(1).unwrap();
        screen = next.split(' ').next().unwrap().into();
    }
    assert_eq!(server.phone.looks(), 0);
    for (tool, mut order) in [
        ("iphone_tap", json!({ "x": 0.5, "y": 0.5 })),
        (
            "iphone_enter_text",
            json!({ "text": "ab", "keyboard": "english" }),
        ),
    ] {
        for (answer, pictures) in [("text", 0), ("nothing", 0), ("picture", 1)] {
            order["capture"] = server.look().await.into();
            order["answer"] = answer.into();
            let looks = server.phone.looks();
            let done = result(server.call(tool, order.clone())).await;
            assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
            assert_eq!(images(&done), pictures, "{tool} {answer}");
            assert_eq!(read_after(&done).is_some(), answer == "text", "{done}");
            assert_eq!(server.phone.looks() - looks, pictures);
            assert!(!server.phone.has_keys(), "{tool}");
        }
    }

    let blind = Rights {
        read: false,
        control: true,
    };
    let (_, blind) = connect(&server.store, blind, &server.site.resource());
    let open = server.call_as(Some(&blind.access), "iphone_open_app", open_app());
    result(open).await;
    let text = json!({ "x": 0.5, "y": 0.5, "capture": 1, "answer": "text" });
    let tapped = result(server.call_as(Some(&blind.access), "iphone_tap", text)).await;
    assert_eq!(read_after(&tapped), None);
}

#[tokio::test]
async fn text_of_another_app_does_not_come_with_a_tap() {
    for app in [VAULT, "com.example.other"] {
        for before in [true, false] {
            let server = start(keypad()).await;
            let screen = read_now(&server).await;
            let phone = server.phone.clone();
            if before {
                // The tap itself leads there.
                server
                    .phone
                    .during_input(move || phone.show(app_in_front(app)));
            }
            let tap = json!({ "name": "Secret plan", "screen": screen, "answer": "text" });
            let call = result(server.call("iphone_tap", tap));
            let (tapped, ()) = tokio::join!(call, async {
                wait_while!(!before && !server.phone.actions().iter().any(|a| a.starts_with("up")));
                if !before {
                    server.phone.show_during_look(app_in_front(app));
                }
            });
            assert_eq!(tapped["structuredContent"]["outcome"], "sent", "{tapped}");
            assert_eq!(read_after(&tapped), None, "{tapped}");
            // A switch during the later reading is not attributed to the tap.
            assert_eq!(
                tapped.to_string().contains("another app is in front now"),
                before,
                "{tapped}"
            );
            assert!(tapped.to_string().contains("No text: "), "{tapped}");
            assert!(!tapped.to_string().contains("Try again"), "{tapped}");
            assert!(!tapped.to_string().contains(VAULT), "{tapped}");
        }
    }
}

#[tokio::test]
async fn text_of_another_app_does_not_come_with_the_one_that_was_opened() {
    let open = json!({ "app": APP, "answer": "text" });
    for app in [VAULT, "com.example.other"] {
        let server = start(keypad()).await;
        server.phone.show_during_look(app_in_front(app));
        let opened = result(server.call("iphone_open_app", open.clone())).await;
        assert_eq!(opened["structuredContent"]["outcome"], "sent", "{opened}");
        assert!(opened.to_string().contains("No text: "), "{opened}");
        assert!(!opened.to_string().contains("Secret"), "{opened}");
        assert!(!opened.to_string().contains(VAULT), "{opened}");
    }
    // The owner takes control, disconnects the agent or protects the app meanwhile.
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
        let server = start(keypad()).await;
        let later = async {
            wait_while!(server.phone.actions().is_empty());
            sleep(Duration::from_millis(300)).await;
            server.store.update(change).unwrap();
        };
        let call = result(server.call("iphone_open_app", open.clone()));
        let (opened, ()) = tokio::join!(call, later);
        assert!(!opened.to_string().contains("Secret"), "{opened}");
    }
}

#[tokio::test]
async fn text_that_was_read_while_something_changed_is_not_shown() {
    // Another app came to the front meanwhile, protected or not.
    for app in [VAULT, "com.example.other"] {
        let server = start(Fake::default()).await;
        server.phone.show_during_look(app_in_front(app));
        let read = result(server.call("iphone_read_screen", json!({}))).await;
        assert_eq!(read["isError"], true);
        assert!(!read.to_string().contains("Pick"), "{read}");
        assert!(!read.to_string().contains("picture"), "{read}");
        // Also when no app is protected.
        server.store.update(|s| s.protected.clear()).unwrap();
        server.phone.show(app_in_front(APP));
        server.phone.show_during_look(app_in_front(app));
        let read = result(server.call("iphone_read_screen", json!({}))).await;
        assert!(!read.to_string().contains("Pick"), "{read}");
        assert!(read.to_string().contains("changed"), "{read}");
    }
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
        let server = start(Fake::default()).await;
        let store = server.store.clone();
        server
            .phone
            .after_reading(move || store.update(change).unwrap());
        let read = result(server.call("iphone_read_screen", json!({}))).await;
        assert_eq!(read["isError"], true, "{read}");
        assert!(!read.to_string().contains("Pick"), "{read}");
    }
}

#[tokio::test]
async fn a_tap_that_leads_to_a_protected_app_shows_no_picture() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    let phone = server.phone.clone();
    server
        .phone
        .during_input(move || phone.show_during_look(app_in_front(VAULT)));
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    let tap = result(server.call("iphone_tap", tap)).await;
    assert_eq!(tap["structuredContent"]["outcome"], "sent");
    assert_eq!(images(&tap), 0, "{tap}");
    assert!(!tap.to_string().contains(VAULT));
    assert_blocked(&server, capture + 1).await;
}

#[tokio::test]
async fn an_agent_hears_that_a_tap_led_to_another_app() {
    for app in [VAULT, "com.example.other"] {
        for is_batch in [true, false] {
            let phone = Fake::default();
            let mut tree = keypad_tree();
            tree.elements[2].frame = Some([20.0, 50.0, 40.0, 40.0]);
            let name = tree.elements[2].name.clone().unwrap();
            phone.shows(tree);
            let server = start(phone).await;
            let screen = read_now(&server).await;
            let phone = server.phone.clone();
            server
                .phone
                .during_input(move || phone.show(app_in_front(app)));
            let answer = match is_batch {
                true => {
                    let step = json!({ "action": "tap", "name": name });
                    server.batch(json!([step, step])).await
                }
                false => {
                    let tap = json!({ "name": name, "screen": screen });
                    result(server.call("iphone_tap", tap)).await
                }
            };
            let said = answer.to_string();
            assert!(said.contains("another app is in front now"), "{said}");
            let report = &answer["structuredContent"];
            if is_batch {
                assert_eq!(report["done"], 0, "{said}");
                assert_eq!(report["stopped"]["step"], 1, "{said}");
                assert_eq!(report["stopped"]["outcome"], "sent", "{said}");
                assert!(!report["stopped"]["reason"].as_str().unwrap().contains(app));
            } else {
                assert_eq!(report["outcome"], "sent", "{said}");
            }
            if app == VAULT {
                assert_eq!(images(&answer), 0, "{said}");
            }
            assert!(!said.contains(VAULT), "{said}");
            let downs = server.phone.actions();
            let downs = downs.iter().filter(|a| a.starts_with("down")).count();
            assert_eq!(downs, 1);
        }
    }
}

#[tokio::test]
async fn a_protected_app_that_appears_after_opening_another_shows_no_picture() {
    let server = start(Fake::default()).await;
    server.phone.show_during_look(app_in_front(VAULT));
    let opened = result(server.call("iphone_open_app", json!({ "app": APP }))).await;
    assert_eq!(opened["structuredContent"]["outcome"], "sent");
    assert_eq!(images(&opened), 0, "{opened}");
    assert!(!opened.to_string().contains(VAULT));
}

#[tokio::test]
async fn typing_stops_when_the_app_in_front_becomes_hidden() {
    let server = start(Fake::default()).await;
    let text = json!({
        "text": "long text ".repeat(10),
        "keyboard": "english",
        "capture": server.look().await,
    });
    let (typed, ()) = tokio::join!(result(server.call("iphone_enter_text", text)), async {
        in_use(&server.phone).await;
        server.phone.show(Front::Hidden);
    });
    assert_eq!(typed["structuredContent"]["outcome"], "unknown", "{typed}");
    assert!(server.phone.actions().len() < 60);
    assert!(!server.phone.is_held());
}

#[tokio::test]
async fn an_agent_hears_when_the_field_does_not_hold_what_it_typed() {
    let server = start(Fake::default()).await;
    let mut tree = RawTree {
        orientation: Some(Orientation::Portrait),
        // The identifier reading completed, so the unchanged value can be compared.
        has_ids: true,
        has_ended: true,
        ..RawTree::default()
    };
    tree.elements.push(RawElement {
        value: Some("before".into()),
        frame: Some([20.0, 100.0, 300.0, 40.0]),
        traits: Some(1 << 18 | 1 << 21),
        ..RawElement::default()
    });
    server.phone.shows(tree);
    let text = json!({
        "text": "hello",
        "keyboard": "english",
        "capture": server.look().await,
    });
    let typed = result(server.call("iphone_enter_text", text)).await;
    let report = &typed["structuredContent"];
    assert_eq!(typed["isError"], true, "{typed}");
    assert_eq!(report["outcome"], "partly_sent", "{typed}");
    let detail = report["detail"].as_str().unwrap();
    assert!(detail.contains("something else than the text"), "{typed}");
    assert!(
        detail.contains("do not enter the whole text again"),
        "{typed}"
    );
    assert!(!detail.contains("the same as when"), "{typed}");
}

#[tokio::test]
async fn an_agent_can_keep_words_but_not_in_a_field_that_suggests() {
    for (name, is_sent) in [("Message", true), ("Address", false)] {
        let server = start(Fake::default()).await;
        let element = |name: &str, traits| RawElement {
            name: Some(name.into()),
            frame: Some([20.0, 100.0, 300.0, 40.0]),
            traits: Some(traits),
            ..RawElement::default()
        };
        let mut elements = vec![element(name, 1 << 18 | 1 << 21)];
        elements.extend(["a", "s", "d"].map(|key| element(key, 1 << 5)));
        server.phone.shows(RawTree {
            orientation: Some(Orientation::Portrait),
            app_name: Some("Orchard".into()),
            elements,
            has_ids: true,
            has_ended: true,
            ..RawTree::default()
        });
        let text = json!({
            "text": "hi you",
            "keyboard": "english",
            "capture": server.look().await,
            "keep_words": true,
        });
        let before = server.phone.actions().len();
        let typed = result(server.call("iphone_enter_text", text)).await;
        assert_eq!(server.phone.actions().len() > before, is_sent, "{typed}");
        let is_refused = typed["structuredContent"]["outcome"] == "not_sent";
        assert_eq!(is_refused, !is_sent, "{typed}");
        let detail = typed["structuredContent"]["detail"].as_str();
        let says_why = detail.is_some_and(|said| said.contains("a search or an address"));
        assert_eq!(says_why, !is_sent, "{typed}");
    }
}

/// What an action says besides its outcome.
fn detail(answer: &Value) -> &str {
    let report = &answer["structuredContent"];
    assert_eq!(report["outcome"], "sent", "{answer}");
    report["detail"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn an_agent_hears_when_the_screen_looks_the_same_after_a_tap() {
    const SAME: &str = "the same as when you last looked";
    let server = start(keypad()).await;
    let point = |capture: u64, answer: &str| {
        let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture, "answer": answer });
        server.call("iphone_tap", tap)
    };
    let capture = server.look().await;
    let tapped = result(point(capture, "picture")).await;
    assert!(detail(&tapped).contains(SAME), "{tapped}");
    // A smaller picture is another one, so nobody can compare them.
    let capture = tapped["structuredContent"]["capture"].as_u64().unwrap();
    let small = json!({ "x": 0.5, "y": 0.5, "capture": capture, "small": true });
    let small = result(server.call("iphone_tap", small)).await;
    assert!(!detail(&small).contains(SAME), "{small}");

    // By name, with the texts.
    let read = || async { result(server.call("iphone_read_screen", json!({}))).await };
    let named = |read: &Value, answer: &str| {
        let text = read["content"][0]["text"].as_str().unwrap();
        let id = text.split("screen ").nth(1).unwrap().split(' ').next();
        let tap = json!({ "name": "Secret plan", "screen": id, "answer": answer });
        server.call("iphone_tap", tap)
    };
    let first = read().await;
    let tapped = result(named(&first, "text")).await;
    assert!(detail(&tapped).contains(SAME), "{tapped}");
    // That answer was a look too. After one without, the last look is too old.
    let quiet = result(named(&first, "nothing")).await;
    assert!(!detail(&quiet).contains(SAME), "{quiet}");
    let tapped = result(named(&first, "text")).await;
    assert!(!detail(&tapped).contains(SAME), "{tapped}");

    // Something else is there now.
    let capture = server.look().await;
    read().await;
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
    let tapped = result(point(capture, "text")).await;
    assert!(tapped.to_string().contains("Other"), "{tapped}");
    assert_eq!(detail(&tapped), "", "{tapped}");

    // What was typed is withheld, so the texts would say the same every time.
    let field = |name: &str| RawElement {
        name: Some(name.into()),
        value: Some("before".into()),
        traits: Some(1 << 18),
        ..RawElement::default()
    };
    server.phone.shows(RawTree {
        orientation: Some(Orientation::Portrait),
        app_name: Some("Orchard".into()),
        elements: vec![field("Note")],
        has_ended: true,
        ..RawTree::default()
    });
    let capture = server.look().await;
    read().await;
    let text =
        json!({ "text": "hello", "keyboard": "english", "capture": capture, "answer": "text" });
    let typed = result(server.call("iphone_enter_text", text)).await;
    assert!(typed.to_string().contains("withheld"), "{typed}");
    assert!(!detail(&typed).contains(SAME), "{typed}");

    // Opening an app that is there already is no failure.
    server.look().await;
    let opened = result(server.call("iphone_open_app", open_app())).await;
    assert_eq!(detail(&opened), "", "{opened}");
}

#[tokio::test]
async fn an_agent_scrolls_on_a_screen_that_it_has_read() {
    let server = start(keypad()).await;
    let scroll = async |arguments: Value| {
        let mut scroll = json!({ "direction": "down", "answer": "text" });
        let more = arguments.as_object().unwrap().clone();
        scroll.as_object_mut().unwrap().extend(more);
        result(server.call("iphone_scroll", scroll)).await
    };
    let screen = read_now(&server).await;
    let done = scroll(json!({ "screen": screen })).await;
    assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
    assert_eq!(images(&done), 0);
    assert!(done.to_string().contains("Secret plan"), "{done}");

    let refused = async |arguments: Value, why: &str| {
        let before = server.phone.actions();
        let got = scroll(arguments).await;
        assert_eq!(got["structuredContent"]["outcome"], "not_sent", "{got}");
        assert!(got.to_string().contains(why), "{why}: {got}");
        assert_eq!(server.phone.actions(), before, "{why}");
        got
    };
    // One number is good for one scroll.
    let why = "something was sent since that screen was read";
    refused(json!({ "screen": screen }), why).await;
    let both = json!({ "screen": screen, "capture": server.look().await });
    refused(both, "but not both").await;
    let omitted = refused(json!({}), "but not both").await;
    let neither = json!({ "screen": null, "capture": null });
    let nulls = refused(neither, "but not both").await;
    assert_eq!(
        nulls["structuredContent"]["detail"],
        omitted["structuredContent"]["detail"]
    );

    // It gets the new screen when that says something else.
    let screen = read_now(&server).await;
    let mut other = keypad_tree();
    other.elements[2].name = Some("Another plan".into());
    server.phone.shows(other);
    let got = refused(json!({ "screen": screen }), "changed before it").await;
    assert!(got.to_string().contains("Another plan"), "{got}");
}

#[tokio::test]
async fn an_agent_chooses_what_it_gets_after_a_scroll() {
    const SAME: &str = "the same as when you last looked";
    let server = start(keypad()).await;
    let scroll = |capture: u64, answer: Option<&str>| {
        let mut scroll = json!({ "direction": "down", "capture": capture });
        if let Some(answer) = answer {
            scroll["answer"] = answer.into();
        }
        server.call("iphone_scroll", scroll)
    };
    for (answer, pictures) in [(None, 1), (Some("picture"), 1), (Some("nothing"), 0)] {
        let capture = server.look().await;
        let done = result(scroll(capture, answer)).await;
        assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
        assert_eq!(images(&done), pictures, "{answer:?}: {done}");
        assert!(!done.to_string().contains("Secret plan"), "{done}");
    }

    // A text is compared with the text before.
    read_now(&server).await;
    let capture = server.look().await;
    let same = result(scroll(capture, Some("text"))).await;
    assert!(same.to_string().contains("Secret plan"), "{same}");
    assert_eq!(images(&same), 0);
    assert!(detail(&same).contains(SAME), "{same}");
}

#[tokio::test]
async fn an_agent_hears_that_nothing_moved_after_a_tap() {
    let server = start(Fake::at_pace(speed::FAST_LINK)).await;
    let tap = |capture: u64| {
        let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture, "small": true });
        server.call("iphone_tap", tap)
    };
    let capture = server.look().await;
    let moved = result(tap(capture)).await;
    assert_eq!(detail(&moved), "", "{moved}");
    server.phone.trouble(Trouble::Frozen);
    let capture = server.look().await;
    let still = result(tap(capture)).await;
    let detail = detail(&still);
    assert!(detail.contains("Nothing on the screen moved"), "{detail}");
}

/// Waits until this is the last entry of the log. The answer comes before it.
async fn log_ends_with(store: &Store, action: &str, result: &str) {
    let is_last = || {
        let entries = journal::read(store, 1).unwrap();
        let mut last = entries.iter();
        last.any(|e| e.action == action && e.result.starts_with(result))
    };
    wait_while!(!is_last());
}

/// What the log says about actions, up to this one.
async fn logged_actions(store: &Store, action: &str, result: &str) -> String {
    log_ends_with(store, action, result).await;
    std::fs::read_to_string(store.dir().join("actions.jsonl")).unwrap()
}

/// Its agent hangs up while it runs.
async fn abandon(server: &Server, tool: &str, arguments: Value) {
    let before = server.phone.actions().len();
    // The iPhone does not answer until the server has noticed.
    let (noticed, holding) = std::sync::mpsc::channel::<()>();
    server.phone.during_input(move || {
        let _ = holding.recv();
    });
    let mut connection = server.send(&server.raw(tool, arguments)).await;
    wait_while!(server.phone.actions().len() == before);
    connection.shutdown().await.unwrap();
    // The server closes its side when it gives the request up.
    let mut answer = Vec::new();
    let _ = connection.read_to_end(&mut answer).await;
    assert!(answer.is_empty(), "it was answered");
    // The request runs in a task of its own, which was told already.
    tokio::task::yield_now().await;
    drop(noticed);
    let done = || {
        let entries = journal::read(&server.store, 1).unwrap();
        entries.last().is_some_and(|e| e.action == tool)
    };
    wait_while!(!done());
}

#[tokio::test]
async fn an_agent_that_missed_an_answer_has_to_look_first() {
    let server = start(Fake::default()).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    let capture = server.look().await;
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture, "show": false });
    abandon(&server, "iphone_tap", tap.clone()).await;
    let before = server.phone.actions();
    assert_eq!(before.len(), 2, "it is finished");
    // Neither the same input again nor one that needs no capture, even when
    // someone else has looked.
    let look = server.call_as(Some(&other.access), "iphone_screenshot", json!({}));
    result(look).await;
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "not_sent");
    let open = result(server.call("iphone_open_app", open_app())).await;
    assert_eq!(open["structuredContent"]["outcome"], "not_sent");
    let why = open["structuredContent"]["detail"].as_str().unwrap();
    assert!(why.contains("Take a new screenshot"), "{why}");
    // A guessed number does not help, nor does asking for the status.
    for guess in capture..capture + 4 {
        let tap = json!({ "x": 0.5, "y": 0.5, "capture": guess });
        assert_eq!(server.outcome("iphone_tap", tap).await.0, "not_sent");
    }
    result(server.call("iphone_status", json!({}))).await;
    assert_eq!(
        server.outcome("iphone_open_app", open_app()).await.0,
        "not_sent"
    );
    assert_eq!(server.phone.actions(), before);
    // The other agent is not held up, and a look is enough for this one.
    let open = server.call_as(Some(&other.access), "iphone_open_app", open_app());
    let open = result(open).await;
    assert_eq!(open["structuredContent"]["outcome"], "sent");
    server.look().await;
    assert_eq!(
        server.outcome("iphone_open_app", open_app()).await.0,
        "sent"
    );
}

#[tokio::test]
async fn an_input_ends_every_earlier_capture() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    // Opening an app needs no capture, but changes what an earlier one showed.
    // Without the permission to see, no new one comes with the answer.
    let blind = Rights {
        read: false,
        control: true,
    };
    let (_, blind) = connect(&server.store, blind, &server.site.resource());
    result(server.call_as(Some(&blind.access), "iphone_open_app", open_app())).await;
    let before = server.phone.actions();
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "not_sent");

    let capture = server.look().await;
    server.outcome("iphone_open_app", open_app()).await;
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "not_sent");
    assert_eq!(server.phone.actions().len(), before.len() + 1);
}

#[tokio::test]
async fn nobody_else_learns_where_an_agent_tapped() {
    let server = start(Fake::default()).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    let tap = json!({ "x": 0.123, "y": 0.456, "capture": server.look().await });
    let tapped = result(server.call("iphone_tap", tap)).await;
    assert_eq!(tapped["structuredContent"]["outcome"], "sent");
    let mut seen = logged_actions(&server.store, "iphone_tap", "sent").await;
    for tool in ["iphone_status", "iphone_screenshot", "iphone_open_app"] {
        let answer = server.call_as(Some(&other.access), tool, open_app());
        seen.push_str(&result(answer).await.to_string());
    }
    assert!(seen.contains("iphone_tap"));
    assert!(!seen.contains("0.123") && !seen.contains("0.456"), "{seen}");
}

#[tokio::test]
async fn others_may_look_but_not_act_between_a_capture_and_its_input() {
    let server = start(Fake::default()).await;
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    let other = async |tool: &str, arguments: Value| {
        let done = server.call_as(Some(&other.access), tool, arguments);
        result(done).await["structuredContent"]["capture"].as_u64()
    };
    let tap = |capture: u64, show: bool| {
        let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture, "show": show });
        async { server.outcome("iphone_tap", tap).await.0 }
    };
    let capture = server.look().await;
    other("iphone_screenshot", json!({})).await;
    assert_eq!(tap(capture, false).await, "sent");
    assert_eq!(tap(capture, false).await, "not_sent");

    // Neither an app they opened nor a tap without a picture goes unnoticed.
    let capture = server.look().await;
    let theirs = other("iphone_open_app", open_app()).await.unwrap();
    let before = server.phone.actions();
    assert_eq!(tap(capture, true).await, "not_sent");
    assert_eq!(server.phone.actions(), before);

    let capture = server.look().await;
    let quiet = json!({ "x": 0.1, "y": 0.1, "capture": theirs, "show": false });
    other("iphone_tap", quiet).await;
    let after = server.phone.actions();
    assert!(after.len() > before.len());
    assert_eq!(tap(capture, true).await, "not_sent");
    assert_eq!(server.phone.actions(), after);
}

#[tokio::test]
async fn a_capture_from_before_a_take_is_refused() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    server.store.update(|s| s.take()).unwrap();
    server.store.update(|s| s.give()).unwrap();
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "not_sent");
    server.assert_untouched();
    assert_eq!(server.tap().await.0, "sent");
}

#[tokio::test]
async fn does_not_connect_while_the_owner_has_control() {
    let phone = Fake::default();
    let access = Switch::default();
    access.take();
    let desk = desk_for(&phone, access.clone());
    let refused = desk.submit(caller(), open(APP)).await;
    assert_eq!(outcome(&refused), Outcome::NotSent);
    sleep(Duration::from_millis(200)).await;
    assert_eq!(phone.connections(), 0);
    assert!(access.answer(1).await, "nothing can be held down");
    access.give();
    look(&desk).await;
    let opened = desk.submit(caller(), open(APP)).await;
    assert_eq!(outcome(&opened), Outcome::Sent);
}

#[tokio::test]
async fn says_when_a_finger_may_still_be_down() {
    let server = start(Fake::with(Trouble::Lift)).await;
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": server.look().await });
    let (tapped, ()) = tokio::join!(result(server.call("iphone_tap", tap)), async {
        in_use(&server.phone).await;
        server.store.update(|s| s.take()).unwrap();
    });
    assert_eq!(tapped["structuredContent"]["outcome"], "unknown");
    let why = tapped["structuredContent"]["detail"].as_str().unwrap();
    assert!(why.contains("did not confirm"), "{why}");
    log_ends_with(&server.store, "iphone_tap", "unknown").await;
    let entry = &journal::read(&server.store, 1).unwrap()[0];
    assert_eq!(entry.result, "unknown (taken over) (may still be pressed)");
}

#[tokio::test]
async fn protecting_an_app_stops_what_runs_in_it() {
    let bank = "com.example.bank";
    let text = json!({ "text": "long text ".repeat(20), "keyboard": "english" });
    for (tool, mut arguments, app, trouble) in [
        ("iphone_enter_text", text, APP, Trouble::None),
        (
            "iphone_open_app",
            json!({ "app": bank }),
            bank,
            Trouble::Silence,
        ),
    ] {
        let server = start(Fake::with(trouble)).await;
        arguments["capture"] = server.look().await.into();
        let protect = async {
            in_use(&server.phone).await;
            let protect = |s: &mut state::State| s.protected.insert(app.into());
            server.store.update(protect).unwrap();
        };
        let (result, ()) = tokio::join!(result(server.call(tool, arguments)), protect);
        assert!(server.phone.actions().len() < 100, "{tool} went on");
        assert!(!server.phone.is_held(), "{tool}");
        assert_eq!(result["structuredContent"]["outcome"], "unknown");
        let detail = result["structuredContent"]["detail"].as_str().unwrap();
        assert!(detail.contains("protects"), "{detail}");
    }
}

#[test]
fn a_refused_input_says_whether_the_app_in_use_was_protected() {
    let store = temporary();
    let (connection, _) = connect(&store, Rights::ALL, "test");
    let caller = Caller {
        connection,
        app: "Test".into(),
    };
    let why = |in_use: &str| {
        let refused = store.may_begin(&caller, &[Need::Act], 0, Some(&[]));
        about_the_one_in_use(&store, &[in_use.into()], refused.unwrap_err())
    };
    store.update(|s| s.protected.insert(APP.into())).unwrap();
    let said = why(APP);
    assert!(said.contains("protects the app that is in front"), "{said}");
    let said = why("com.example.other");
    assert!(said.contains("protected another app"), "{said}");
    // Whoever has control matters more.
    let taken = access::TAKEN.to_owned();
    let said = about_the_one_in_use(&store, &[APP.into()], taken.clone());
    assert_eq!(said, taken);
}

#[tokio::test]
async fn a_failed_look_does_not_say_what_was_on_the_screen() {
    let server = start(Fake::with(Trouble::Look)).await;
    let look = async || {
        let look = result(server.call("iphone_screenshot", json!({}))).await;
        assert_eq!(look["isError"], true);
        look["content"][0]["text"].as_str().unwrap().to_owned()
    };
    assert!(look().await.contains("did not show its screen"));
    server.phone.show_during_look(app_in_front(VAULT));
    assert!(look().await.contains("blocked"));

    // The same for the picture that is taken when another agent looked since.
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    for (protected, expected) in [(false, "did not show its screen"), (true, "blocked")] {
        server.phone.trouble(Trouble::None);
        server.phone.show(app_in_front(APP));
        let tap = json!({ "x": 0.5, "y": 0.5, "capture": server.look().await });
        result(server.call_as(Some(&other.access), "iphone_screenshot", json!({}))).await;
        server.phone.trouble(Trouble::Look);
        if protected {
            server.phone.show_during_look(app_in_front(VAULT));
        }
        let tap = result(server.call("iphone_tap", tap)).await;
        assert_eq!(tap["structuredContent"]["outcome"], "not_sent");
        let why = tap["structuredContent"]["detail"].as_str().unwrap();
        assert!(why.contains(expected) && !why.contains("1234"), "{why}");
    }
    server.assert_untouched();
}

#[tokio::test]
async fn a_damaged_state_file_refuses_everything() {
    let server = start(Fake::default()).await;
    std::fs::write(server.store.dir().join("state.json"), "{}").unwrap();
    let access = Some(&*server.tokens.access);
    assert_eq!(server.refusal(access, "iphone_tap").await.0, 503);
    server.assert_untouched();
}

#[tokio::test]
async fn the_activity_log_has_no_secrets() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    let code = server.approve(&client).await;
    let (_, tokens) = server.token(&exchange(&client, &code)).await;
    let access = tokens["access_token"].as_str().unwrap();
    for (tool, arguments) in [
        ("iphone_screenshot", json!({})),
        (
            "iphone_enter_text",
            json!({ "text": "hunter2", "keyboard": "english", "capture": 1 }),
        ),
        (
            "iphone_tap",
            json!({ "x": 0.123, "y": 0.456, "capture": 2 }),
        ),
    ] {
        result(server.call_as(Some(access), tool, arguments)).await;
    }
    log_ends_with(&server.store, "iphone_tap", "sent").await;
    let (_, see) = connect(
        &server.store,
        Rights {
            read: true,
            control: false,
        },
        &server.site.resource(),
    );
    server.refusal(Some(&see.access), "iphone_tap").await;

    let entries = journal::read(&server.store, 100).unwrap();
    let got: Vec<_> = entries.iter().map(|e| (&*e.action, &*e.result)).collect();
    assert_eq!(
        got,
        [
            ("connect", "connected"),
            ("iphone_screenshot", "ok"),
            ("iphone_enter_text", "sent"),
            ("iphone_tap", "sent"),
            ("iphone_tap", "no_permission"),
        ]
    );
    assert!(entries[..4].iter().all(|e| e.app == "Agent" && e.time > 0));
    let read = |name| std::fs::read_to_string(server.store.dir().join(name)).unwrap();
    let log = ["logins.jsonl", "actions.jsonl", "activity.jsonl"].map(read);
    let log = log.concat();
    let secret = access.split('.').nth(1).unwrap();
    for hidden in ["hunter2", "0.123", "0.456", APP, secret, &code] {
        assert!(!log.contains(hidden), "{hidden}");
    }
}

#[tokio::test]
async fn serves_https_with_a_certificate() {
    let certified = rcgen::generate_simple_self_signed([NAME.to_owned()]).unwrap();
    let store = temporary();
    let (cert, key) = (store.dir().join("cert.pem"), store.dir().join("key.pem"));
    std::fs::write(&cert, certified.cert.pem()).unwrap();
    std::fs::write(&key, certified.signing_key.serialize_pem()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |mode| std::fs::set_permissions(&key, PermissionsExt::from_mode(mode));
        mode(0o644).unwrap();
        assert!(tls::load(&cert, &key).is_err(), "others can read the key");
        mode(0o600).unwrap();
    }
    let config = tls::load(&cert, &key).unwrap();
    assert!(tls::load(&key, &cert).is_err());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let sites = sites(address, &[NAME.into()], Trust::Public).unwrap();
    let site = sites[0].clone();
    let desk = desk_for(&Fake::default(), store.clone());
    let allow = tailnet::allow;
    let stop = CancellationToken::new();
    let listener = TailnetOnly {
        listener,
        allow,
        only: None,
    };
    let feed = Feed::new(store.dir(), stop.clone());
    let voice = Voice::new(store.clone(), None, feed.clone(), stop.clone());
    let app = app(sites, desk, store.clone(), feed, store.dir().into(), voice);
    let done = tokio::spawn(connections::serve(
        listener,
        Some(config),
        app,
        stop.clone(),
    ));

    // Those who never finish the handshake hold up nobody.
    let mut silent = Vec::new();
    for _ in 0..100 {
        silent.push(TcpStream::connect(address).await.unwrap());
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .resolve(NAME, address)
        .add_root_certificate(
            reqwest::Certificate::from_pem(certified.cert.pem().as_bytes()).unwrap(),
        )
        .build()
        .unwrap();
    let url = format!("{}/.well-known/oauth-authorization-server", site.0);
    let found: Value = client.get(url).send().await.unwrap().json().await.unwrap();
    assert_eq!(found["issuer"], site.0);
    assert!(site.0.starts_with("https://"));
    let plain = http().get(format!("http://{address}/")).send().await;
    assert!(plain.is_err());
    stop.cancel();
    done.await.unwrap();

    // Another program that takes the address later has no such certificate, so
    // agents send it nothing.
    let other = rcgen::generate_simple_self_signed([NAME.to_owned()]).unwrap();
    std::fs::write(&cert, other.cert.pem()).unwrap();
    std::fs::write(&key, other.signing_key.serialize_pem()).unwrap();
    let config = tls::load(&cert, &key).unwrap();
    let got = Arc::new(AtomicBool::new(false));
    let seen = got.clone();
    let app = Router::new().fallback(move || {
        seen.store(true, Ordering::SeqCst);
        async {}
    });
    let listener = TcpListener::bind(address).await.unwrap();
    let listener = TailnetOnly {
        listener,
        allow,
        only: None,
    };
    let stop = CancellationToken::new();
    let _stop = stop.clone().drop_guard();
    tokio::spawn(connections::serve(listener, Some(config), app, stop));
    let request = client.post(site.resource()).bearer_auth("secret").send();
    assert!(request.await.is_err());
    assert!(!got.load(Ordering::SeqCst));
}

// --- The owner's page --------------------------------------------------------

struct Window {
    _view: view::View,
    _serving: handover::Running,
    phone: Fake,
    desk: Desk,
    store: Store,
    origin: String,
    token: String,
}

/// The page of a pretend iPhone, opened by its owner.
async fn window() -> Window {
    window_in(Language::English).await
}

async fn window_in(language: Language) -> Window {
    let (phone, store) = (Fake::default(), temporary());
    let desk = desk_for(&phone, store.clone());
    window_of_in(language, phone, store, desk).await
}

async fn window_of(phone: Fake, store: Store, desk: Desk) -> Window {
    window_of_in(Language::English, phone, store, desk).await
}

async fn window_of_in(language: Language, phone: Fake, store: Store, desk: Desk) -> Window {
    let screen = Arc::new(phone.clone());
    window_showing(screen, language, phone, store, desk).await
}

/// The same with another screen on the page than that of the pretend iPhone.
async fn window_showing(
    screen: Arc<dyn view::Screen>,
    language: Language,
    phone: Fake,
    store: Store,
    desk: Desk,
) -> Window {
    let serving = handover::serve(&store).unwrap();
    let view = view::open_in(language, store.clone(), desk.clone(), Some(screen));
    let view = view.await.unwrap();
    let address = view::address(&store).unwrap();
    let (origin, code) = address.split_once("/#").unwrap();
    let mut window = Window {
        _view: view,
        _serving: serving,
        phone,
        desk,
        store,
        origin: origin.into(),
        token: String::new(),
    };
    let answer = window.trade(code).await;
    assert_eq!(answer.status(), 200);
    window.token = answer.text().await.unwrap();
    window
}

/// The streaming reply to an explicit start stays open while the page watches.
struct Pictures<'a> {
    window: &'a Window,
    live: reqwest::Response,
}

impl Pictures<'_> {
    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.window
            .get(path)
            .header("x-ohand-view", &self.live.headers()["x-ohand-view"])
    }
}

impl Window {
    async fn watch(&self) -> Pictures<'_> {
        self.until(|now| now["connected"] == true).await;
        let live = self
            .post("/live")
            .header("Origin", &self.origin)
            .send()
            .await
            .unwrap();
        assert_eq!(live.status(), 200);
        Pictures { window: self, live }
    }

    async fn trade(&self, code: &str) -> reqwest::Response {
        let request = http().post(format!("{}/open", self.origin));
        let request = request.header("Origin", &self.origin);
        request.body(code.to_owned()).send().await.unwrap()
    }

    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        let request = http().get(format!("{}{path}", self.origin));
        request.bearer_auth(&self.token)
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        let request = http().post(format!("{}{path}", self.origin));
        request.bearer_auth(&self.token)
    }

    /// Reads what the page is told until it is what the test waits for.
    async fn until(&self, wanted: impl Fn(&Value) -> bool) -> Value {
        let mut answer = self.get("/live").send().await.unwrap();
        Self::read_until(&mut answer, wanted).await
    }

    async fn read_until(answer: &mut reqwest::Response, wanted: impl Fn(&Value) -> bool) -> Value {
        let mut text = String::new();
        let read = async {
            loop {
                let more = answer.chunk().await.unwrap().unwrap();
                text.push_str(std::str::from_utf8(&more).unwrap());
                while let Some((line, rest)) = text.split_once('\n') {
                    let now = serde_json::from_str(line).unwrap_or(Value::Null);
                    text = rest.into();
                    if wanted(&now) {
                        return now;
                    }
                }
            }
        };
        timeout(Duration::from_secs(10), read).await.unwrap()
    }
}

#[tokio::test]
async fn the_address_of_the_page_works_once_and_not_for_long() {
    let window = window().await;
    let new = || view::address(&window.store).unwrap();
    let code = |address: &str| address.split_once("/#").unwrap().1.to_owned();
    let first = code(&new());
    let kept = std::fs::read_to_string(window.store.dir().join("view.json")).unwrap();
    assert!(!kept.contains(&first), "only its hash is on disk");
    assert_eq!(window.trade(&first).await.status(), 200);
    assert_eq!(window.trade(&first).await.status(), 403, "twice");
    assert_eq!(window.trade("").await.status(), 403);
    assert_eq!(window.trade("guess").await.status(), 403);
    let late = code(&new());
    window.store.wait(120);
    assert_eq!(window.trade(&late).await.status(), 403, "too late");
    // The page that is open already stays open.
    let pictures = window.watch().await;
    let still = pictures.get("/still").send().await.unwrap();
    assert_eq!(still.status(), 200);
}

#[tokio::test]
async fn only_the_page_itself_can_use_the_page() {
    let window = window().await;
    let origin = window.origin.as_str();
    window.store.update(|s| s.take()).unwrap();
    for path in ["/live", "/video", "/still"] {
        for wrong in ["", "guess"] {
            let request = http().get(format!("{origin}{path}")).bearer_auth(wrong);
            assert_eq!(request.send().await.unwrap().status(), 401, "{path}");
        }
        let foreign = window.get(path).header("Origin", "http://evil.example");
        assert_eq!(foreign.send().await.unwrap().status(), 403, "{path}");
        let rebound = window.get(path).header("Host", "evil.example");
        assert_eq!(rebound.send().await.unwrap().status(), 403, "{path}");
    }
    let status = async |request: reqwest::RequestBuilder| request.send().await.unwrap().status();
    let other_port = "http://127.0.0.1:1";
    assert_eq!(status(window.post("/give")).await, 403, "no Origin");
    for foreign in ["null", "http://evil.example", other_port] {
        let request = window.post("/give").header("Origin", foreign);
        assert_eq!(status(request).await, 403, "{foreign}");
    }
    let no_token = http().post(format!("{origin}/give"));
    assert_eq!(status(no_token.header("Origin", origin)).await, 401);
    let get = window.get("/give").header("Origin", origin);
    assert_eq!(status(get).await, 405);
    assert!(window.store.read().unwrap().is_taken());
    // No other page can show it in a frame and catch a click.
    let page = http().get(origin).send().await.unwrap();
    let policy = page.headers()["content-security-policy"].to_str().unwrap();
    assert!(policy.contains("frame-ancestors 'none'"), "{policy}");
    assert!(policy.contains("default-src 'none'"), "{policy}");
    assert!(policy.contains("script-src 'self'; style-src 'self'; img-src 'self' blob:;"));
    assert!(policy.contains("connect-src 'self';"));
    assert!(!policy.contains("unsafe-inline"));
    assert_eq!(page.headers()["cache-control"], "no-store");
}

#[tokio::test]
async fn agents_cannot_reach_the_page_or_return_control() {
    let server = start(Fake::default()).await;
    server.store.update(|s| s.take()).unwrap();
    for path in ["/give", "/take", "/open", "/live", "/video", "/still"] {
        let address = format!("http://{}{path}", server.address);
        let request = http().post(address).bearer_auth(&server.tokens.access);
        // Only the shortcut of the owner may use this one, with its own key.
        let expected = if path == shortcut::PATH { 401 } else { 404 };
        assert_eq!(request.send().await.unwrap().status(), expected, "{path}");
    }
    assert!(server.store.read().unwrap().is_taken());
}

#[tokio::test]
async fn the_page_takes_control_and_returns_it() {
    let window = window().await;
    let (id, _) = connect(&window.store, Rights::ALL, "http://100.64.0.1/mcp");
    let caller = Caller {
        connection: id,
        app: "Test".into(),
    };
    let Answer::View(seen) = window.desk.submit(caller.clone(), Order::Screenshot).await else {
        panic!("no picture");
    };
    let text = Order::Type {
        text: "geheim ".repeat(30),
        keyboard: Layout::English,
        keep_words: false,
        capture: seen.capture,
        then: crate::serve::desk::Then::Picture,
    };
    let submit = |order| {
        let (desk, caller) = (window.desk.clone(), caller.clone());
        tokio::spawn(async move { desk.submit(caller, order).await })
    };
    let running = submit(text);
    in_use(&window.phone).await;
    let waiting = submit(open(APP));
    let now = window.until(|now| now["waiting"] == 1).await;
    assert_eq!(now["control"], "agent");
    assert_eq!(now["working"]["agent"], "Test");
    assert_eq!(now["events"][0]["length"], 210);
    assert!(!now.to_string().contains("geheim"));

    let press = async |path: &str| {
        let request = window.post(path).header("Origin", &window.origin);
        assert_eq!(request.send().await.unwrap().status(), 204);
    };
    press("/take").await;
    assert_eq!(acted(running.await.unwrap()), (Outcome::Unknown, true));
    assert_eq!(acted(waiting.await.unwrap()), (Outcome::NotSent, true));
    let now = window.until(|now| now["released"] == true).await;
    assert!(!window.phone.is_held());
    assert_eq!(now["control"], "owner");
    assert_eq!(
        (&now["waiting"], &now["working"]),
        (&json!(0), &Value::Null)
    );
    let last = |now: &Value, input: u64| {
        let events = now["events"].as_array().unwrap();
        let mut of = events.iter().filter(|e| e["input"] == input);
        of.next_back().unwrap()["state"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(
        (last(&now, 1), last(&now, 2)),
        ("unknown".into(), "not_sent".into())
    );

    press("/give").await;
    let now = window.until(|now| now["control"] == "agent").await;
    assert_eq!(now["released"], Value::Null);
    let log = journal::read(&window.store, 10).unwrap();
    let owner: Vec<_> = log.iter().filter(|e| e.app == "owner").collect();
    let done: Vec<_> = owner.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(done, ["control.taken", "control.returned"]);
}

#[tokio::test]
async fn the_page_its_script_and_the_reasons_are_in_one_language() {
    for (language, lang, take, why) in [
        (
            Language::English,
            "en",
            "Take control",
            "You protect this app.",
        ),
        (
            Language::Korean,
            "ko",
            "아이폰 되찾기",
            "보호하는 앱입니다.",
        ),
    ] {
        let window = window_in(language).await;
        let get = async |path| window.get(path).send().await.unwrap().text().await.unwrap();
        let (page, words) = (get("/").await, get("/words.js").await);
        assert!(page.contains(&format!("<html lang=\"{lang}\">")), "{page}");
        assert!(page.contains(&format!(">{take}</button>")), "{page}");
        assert!(words.contains(&format!("\"take\":\"{take}\"")), "{words}");
        let (id, _) = connect(&window.store, Rights::ALL, "http://100.64.0.1/mcp");
        let caller = Caller {
            connection: id,
            app: "Test".into(),
        };
        let protected = window.store.read().unwrap().protected;
        let app = protected.first().unwrap();
        window.desk.submit(caller, open(app)).await;
        let ended = |now: &Value| now["events"][0]["state"] == "not_sent";
        let now = window.until(ended).await;
        assert_eq!(now["events"][0]["reason"], why);
    }
}

#[tokio::test]
async fn the_page_knows_what_apps_are_called() {
    let window = window().await;
    let (id, _) = connect(&window.store, Rights::ALL, "http://100.64.0.1/mcp");
    let caller = Caller {
        connection: id,
        app: "Test".into(),
    };
    window.desk.submit(caller.clone(), Order::Screenshot).await;
    acted(window.desk.submit(caller, open(APP)).await);
    let named = json!({ APP: "Orchard" });
    window.until(|now| now["names"] == named).await;
}

#[tokio::test]
async fn the_page_does_not_tell_the_owner_what_the_agent_should_do() {
    let window = window().await;
    let (id, _) = connect(&window.store, Rights::ALL, "http://100.64.0.1/mcp");
    let caller = Caller {
        connection: id,
        app: "Test".into(),
    };
    let text = Order::Type {
        text: "a".into(),
        keyboard: Layout::English,
        keep_words: false,
        capture: 99,
        then: crate::serve::desk::Then::Picture,
    };
    let Answer::Acted(told) = window.desk.submit(caller, text).await else {
        panic!("not an action");
    };
    assert!(told.detail.unwrap().contains("Take a new screenshot"));
    let ended = |now: &Value| now["events"][0]["state"] == "not_sent";
    let now = window.until(ended).await;
    let said = "The agent's picture of the screen was out of date.";
    assert_eq!(now["events"][0]["reason"], said);
}

#[tokio::test]
async fn refused_requests_push_nothing_out_of_the_list() {
    let window = window().await;
    let (id, _) = connect(&window.store, Rights::ALL, "http://100.64.0.1/mcp");
    let caller = || Caller {
        connection: id.clone(),
        app: "Test".into(),
    };
    acted(window.desk.submit(caller(), open(APP)).await);
    let tap = || Order::Tap {
        at: Point::new(0.5, 0.5).unwrap(),
        press: Press::Once,
        capture: 99,
        then: crate::serve::desk::Then::Nothing,
    };
    for _ in 0..70 {
        window.desk.submit(caller(), tap()).await;
    }
    window.store.update(|s| s.take()).unwrap();
    // It is written down a moment later, and must not come between the refusals.
    let noticed = async {
        while !(window.desk.live().events().iter()).any(|e| e.kind == "control.taken") {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(Duration::from_secs(5), noticed)
        .await
        .expect("nobody noticed the take");
    for _ in 0..70 {
        window.desk.submit(caller(), open(APP)).await;
    }
    let events = window.desk.live().events();
    let short: Vec<_> = events
        .iter()
        .map(|e| (e.kind, e.state, e.times))
        .filter(|(kind, ..)| *kind != "control.taken")
        .collect();
    assert_eq!(
        short,
        [
            ("input.open", Some("sent"), 1),
            ("input.tap", Some("not_sent"), 70),
            ("input.open", Some("not_sent"), 70),
        ]
    );
    // What waited when the owner took control is told apart from what came later.
    assert!(events.iter().all(|e| e.began <= Some(e.seq)));
}

/// Until the server ends the answer.
async fn ends(mut answer: reqwest::Response) {
    let read = async { while let Ok(Some(_)) = answer.chunk().await {} };
    timeout(Duration::from_secs(5), read)
        .await
        .expect("it goes on");
}

#[tokio::test]
async fn the_owner_can_close_every_page() {
    let window = window().await;
    let code = |address: String| address.split_once("/#").unwrap().1.to_owned();
    let unused = code(view::address(&window.store).unwrap());
    let pictures = window.watch().await;
    let video = pictures.get("/video").send().await.unwrap();
    let live = pictures.live;
    assert_eq!(
        (live.status(), video.status()),
        (StatusCode::OK, StatusCode::OK)
    );
    assert!(view::close(&window.store).unwrap());
    tokio::join!(ends(live), ends(video));
    for path in ["/live", "/video", "/still"] {
        assert_eq!(window.get(path).send().await.unwrap().status(), 401);
    }
    let give = window.post("/give").header("Origin", &window.origin);
    assert_eq!(give.send().await.unwrap().status(), 401);
    assert_eq!(window.trade(&unused).await.status(), 403);
    // A new one works.
    let new = code(view::address(&window.store).unwrap());
    assert_eq!(window.trade(&new).await.status(), 200);
}

#[tokio::test]
async fn an_open_page_ends_after_twelve_hours() {
    let window = window().await;
    window.store.wait(12 * 60 * 60 - 60);
    let live = window.get("/live").send().await.unwrap();
    assert_eq!(live.status(), 200);
    window.store.wait(60);
    ends(live).await;
    assert_eq!(window.get("/still").send().await.unwrap().status(), 401);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_wrong_code_writes_nothing() {
    let window = window().await;
    let file = window.store.dir().join("view.json");
    // Writing it again would lose the space at the end.
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push(' ');
    std::fs::write(&file, &text).unwrap();
    // It does not even wait for the lock.
    let lock = window.store.lock(true).unwrap();
    let trade = timeout(Duration::from_secs(5), window.trade("guess"));
    assert_eq!(trade.await.unwrap().status(), 403);
    drop(lock);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
}

/// How long to look for a frame that should not come. Any other comes by then.
const SOON: Duration = Duration::from_millis(3500);
/// And for one that should. Only a mistake takes that long.
const EVER: Duration = Duration::from_secs(20);

/// The first frame that the page gets, if there is one by then.
async fn frame(window: &Window, longest: Duration) -> Option<u8> {
    let pictures = window.watch().await;
    let mut video = pictures.get("/video").send().await.unwrap();
    let first = async { first_frame(&mut video).await[0] };
    timeout(longest, first).await.ok()
}

/// What comes after the signs of life, which have a length of zero.
async fn first_frame(video: &mut reqwest::Response) -> Vec<u8> {
    let mut data = Vec::new();
    while data.len() < 6 || data.starts_with(&[0; 5]) {
        if data.starts_with(&[0; 5]) {
            data.drain(..5);
        } else {
            data.extend(video.chunk().await.unwrap().unwrap());
        }
    }
    data
}

#[tokio::test]
async fn viewing_begins_with_a_choice_and_ends_with_the_page_connection() {
    let window = window().await;
    let activity = window.get("/live").send().await.unwrap();
    assert!(!activity.headers().contains_key("x-ohand-view"));
    for path in ["/still", "/video"] {
        assert_eq!(window.get(path).send().await.unwrap().status(), 403);
    }
    assert_eq!(window.post("/live").send().await.unwrap().status(), 403);

    let pictures = window.watch().await;
    let video = pictures.get("/video").send().await.unwrap();
    assert_eq!(video.status(), 200);
    assert_eq!(pictures.get("/video").send().await.unwrap().status(), 409);
    let late = pictures.get("/still");
    drop(pictures);
    ends(video).await;
    // Reading activity again never starts pictures.
    window.until(|now| now["control"] == "agent").await;
    assert_eq!(late.send().await.unwrap().status(), 403);
    assert_eq!(frame(&window, EVER).await, Some(1));
}

#[tokio::test]
async fn a_new_connection_to_the_iphone_needs_a_new_choice() {
    let window = window().await;
    let pictures = window.watch().await;
    let video = pictures.get("/video").send().await.unwrap();
    let (connection, _) = connect(&window.store, Rights::ALL, "test");
    let caller = Caller {
        connection,
        app: "Test".into(),
    };
    let connections = window.phone.connections();
    window.phone.trouble(Trouble::AfterAction);
    window.desk.submit(caller, open(APP)).await;
    window.phone.trouble(Trouble::None);
    wait_while!(window.phone.connections() == connections);
    window.until(|now| now["connected"] == true).await;
    ends(video).await;
    for path in ["/still", "/video"] {
        assert_eq!(pictures.get(path).send().await.unwrap().status(), 403);
    }
    assert_eq!(frame(&window, EVER).await, Some(1));
}

#[tokio::test]
async fn a_waiting_picture_ends_on_take_close_or_expiry() {
    for stop in ["take", "close", "expire"] {
        let window = window().await;
        let pictures = window.watch().await;
        window.phone.show(Front::Hidden);
        let still = pictures.get("/still").send();
        let back = async {
            window.until(|now| now["hidden"] == "unclear").await;
            match stop {
                "take" => {
                    window.store.update(|s| (s.take(), s.give())).unwrap();
                }
                "close" => assert!(view::close(&window.store).unwrap()),
                _ => window.store.wait(12 * 60 * 60),
            }
            window.phone.show(Front::Home);
        };
        let (still, ()) = tokio::join!(still, back);
        assert_eq!(still.unwrap().status(), 403, "{stop}");
        let expected = if stop == "take" { 403 } else { 401 };
        assert_eq!(
            pictures.get("/video").send().await.unwrap().status(),
            expected
        );
    }
}

/// The test supplies the frames and the pretend iPhone reports the foreground.
fn reporting_film(phone: &Fake) -> Film {
    let film = Film::default();
    film.hears(view::Screen::fronts(phone));
    film
}

#[tokio::test]
async fn a_new_view_skips_late_frames_from_before_it_started() {
    let (phone, store) = (Fake::default(), temporary());
    let film = reporting_film(&phone);
    store.update(|s| s.protected.clear()).unwrap();
    let desk = desk_for(&phone, store.clone());
    let screen = Arc::new(film.clone());
    let window = window_showing(screen, Language::English, phone, store, desk).await;
    let old = window.watch().await;
    let late = old.get("/video");
    let before = tokio::time::Instant::now();
    let pictures = window.watch().await;
    assert_eq!(late.send().await.unwrap().status(), 403);
    let mut video = pictures.get("/video").send().await.unwrap();
    let began = std::time::Instant::now();
    loop {
        for (number, made) in [(1, before), (2, tokio::time::Instant::now())] {
            film.show(VideoFrame {
                is_key: true,
                data: [number].into(),
                made: Some(made),
                came: tokio::time::Instant::now(),
            });
        }
        if let Ok(first) = timeout(Duration::from_millis(200), first_frame(&mut video)).await {
            assert_eq!(first[5], 2);
            break;
        }
        assert!(began.elapsed() < EVER);
    }
}

#[tokio::test]
async fn nothing_goes_to_the_page_once_the_owner_took_the_iphone_back() {
    let (phone, store) = (Fake::default(), temporary());
    let film = reporting_film(&phone);
    let desk = desk_for(&phone, store.clone());
    let screen = Arc::new(film.clone());
    let window = window_showing(screen, Language::English, phone, store, desk).await;
    window.store.update(|s| s.protected = [].into()).unwrap();
    let show = |number: u8| {
        film.show(VideoFrame {
            is_key: true,
            data: [number].into(),
            made: None,
            came: tokio::time::Instant::now(),
        });
    };
    let pictures = window.watch().await;
    let mut video = pictures.get("/video").send().await.unwrap();
    let begins = async {
        loop {
            show(1);
            if let Ok(first) = timeout(Duration::from_millis(100), first_frame(&mut video)).await {
                break first;
            }
        }
    };
    assert_eq!(timeout(EVER, begins).await.unwrap()[5], 1);
    // What was sent already may still come.
    let rest = async { while video.chunk().await.unwrap().is_some() {} };
    let _ = timeout(Duration::from_millis(300), rest).await;

    // Before the page can look, one that came and one that comes.
    show(2);
    film.pause(true);
    show(3);
    let next = timeout(EVER, video.chunk()).await.unwrap().unwrap();
    assert!(next.is_none(), "{next:?}");
    window.until(|now| now["hidden"] == "taken").await;
    film.pause(false);
    window.until(|now| now["hidden"].is_null()).await;
    assert_eq!(pictures.get("/video").send().await.unwrap().status(), 403);
    let pictures = window.watch().await;
    let mut video = pictures.get("/video").send().await.unwrap();
    show(4);
    let next = timeout(EVER, first_frame(&mut video)).await.unwrap();
    assert_eq!(next[5..], [4]);
}

#[tokio::test]
async fn a_still_uses_a_fresh_key_frame_and_a_slow_viewer_does_not_hold_up_a_tap() {
    let (phone, store) = (Fake::default(), temporary());
    store.update(|s| s.protected.clear()).unwrap();
    let desk = desk_for(&phone, store.clone());
    let film = reporting_film(&phone);
    let screen = Arc::new(film.clone());
    let window = window_showing(screen, Language::English, phone, store, desk).await;
    let (connection, _) = connect(&window.store, Rights::ALL, "test");
    let who = Caller {
        connection,
        app: "Test".into(),
    };
    let Answer::View(seen) = window.desk.submit(who.clone(), Order::Screenshot).await else {
        panic!("no picture");
    };
    let looks = window.phone.looks();
    let before = tokio::time::Instant::now();
    let pictures = window.watch().await;
    assert!(!film.is_watched());
    let serve = async {
        wait_while!(!film.is_watched());
        let now = tokio::time::Instant::now();
        let light = include_bytes!("view/pretend-light.h265").as_slice();
        for (is_key, made, data) in [
            (true, before, &[1][..]),
            (false, now, &[2][..]),
            (true, now, light),
        ] {
            film.show(VideoFrame {
                is_key,
                data: data.into(),
                made: Some(made),
                came: now,
            });
        }
    };
    let (still, ()) = tokio::join!(pictures.get("/still").send(), serve);
    let still = still.unwrap();
    assert_eq!(still.status(), 200);
    assert_eq!(still.headers()["content-type"], "image/png");
    assert_eq!(still.headers()["cache-control"], "no-store");
    assert!(film.is_wanted(), "the foreground listener must stay open");
    assert!(!film.is_watched());
    assert_eq!(window.phone.looks(), looks);

    // Leave the body unread and a second request waiting for a key frame.
    // Neither may enter the worker or supersede the agent's capture.
    let mut waiting = std::pin::pin!(pictures.get("/still").send());
    let input = async {
        wait_while!(!film.is_watched());
        let tap = Order::Tap {
            at: Point::new(0.25, 0.5).unwrap(),
            press: Press::Once,
            capture: seen.capture,
            then: Then::Nothing,
        };
        assert_eq!(outcome(&window.desk.submit(who, tap).await), Outcome::Sent);
    };
    tokio::select! {
        result = &mut waiting => panic!("still ended before the tap: {:?}", result.unwrap().status()),
        () = input => {}
    }
    assert_eq!(window.phone.looks(), looks);
    assert!(still.bytes().await.unwrap().starts_with(b"\x89PNG"));
    film.pause(true);
    assert_eq!(waiting.await.unwrap().status(), 403);
    film.pause(false);
    wait_while!(film.is_wanted());
}

#[tokio::test]
async fn stills_wait_for_a_live_unlocked_foreground_even_without_protected_apps() {
    let (phone, store) = (Fake::default(), temporary());
    store.update(|s| s.protected.clear()).unwrap();
    let desk = desk_for(&phone, store.clone());
    let film = Film::default();
    let screen = Arc::new(film.clone());
    let window = window_showing(screen, Language::English, phone, store, desk).await;
    let activity = window.get("/live").send().await.unwrap();
    assert!(!film.is_wanted());
    let pictures = window.watch().await;
    let request = async || {
        let frames = async {
            loop {
                let now = tokio::time::Instant::now();
                film.show(VideoFrame {
                    is_key: true,
                    data: include_bytes!("view/pretend-light.h265").as_slice().into(),
                    made: Some(now),
                    came: now,
                });
                sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::select! {
            reply = pictures.get("/still").send() => reply.unwrap(),
            () = frames => unreachable!(),
        }
    };
    let withheld = async || {
        let reply = request().await;
        assert_eq!(reply.status(), 404);
        assert_eq!(reply.headers()["cache-control"], "no-store");
        assert!(reply.bytes().await.unwrap().is_empty());
    };

    // The video stream can be ready before the listener exists.
    withheld().await;
    let (reports, fronts) = tokio::sync::watch::channel(None);
    film.hears(Some(fronts));
    let report = |front| {
        let now = tokio::time::Instant::now();
        reports.send_replace(Some(crate::control::Heard {
            front,
            since: now,
            asked: now,
            moving_since: None,
        }));
    };
    for front in [
        Front::Hidden,
        Front::Unclear("unknown".into()),
        Front::Locked,
    ] {
        assert!(window.desk.may_show(Some(&front)).is_err());
    }
    report(Front::Home);
    let reply = request().await;
    assert_eq!(reply.status(), 200);
    assert!(reply.bytes().await.unwrap().starts_with(b"\x89PNG"));
    report(Front::Locked);
    window.until(|now| now["hidden"] == "locked").await;
    drop(reports);
    window.until(|now| now["hidden"] == "unclear").await;
    withheld().await;

    // Only a new listener reporting an unlocked foreground can resume pictures.
    film.hears(view::Screen::fronts(&window.phone));
    assert_eq!(request().await.status(), 200);
    drop(pictures);
    wait_while!(film.is_wanted());
    drop(activity);
}

#[tokio::test]
async fn the_live_view_keeps_hiding_pictures_between_still_requests() {
    async fn check(reason: &str) {
        let window = window().await;
        window.store.update(|s| s.protected.clear()).unwrap();
        let mut pictures = window.watch().await;
        let reply = pictures.get("/still").send().await.unwrap();
        assert_eq!(reply.status(), 200);
        // The body may still be in transit after the old five-second grace period.
        sleep(Duration::from_millis(5400)).await;
        let _login = match reason {
            "locked" => {
                window.phone.show(Front::Locked);
                None
            }
            "password" => Some(window.desk.logins().begin(&window.desk.screen_memory())),
            _ => unreachable!(),
        };
        let hidden = Window::read_until(&mut pictures.live, |now| now["hidden"] == reason);
        timeout(Duration::from_secs(2), hidden).await.unwrap();
        drop(reply);
    }
    tokio::join!(check("locked"), check("password"));
}

#[tokio::test]
async fn locking_hides_stills_even_without_a_protected_app() {
    let window = window().await;
    window.store.update(|s| s.protected.clear()).unwrap();
    window.phone.show(Front::Locked);
    let pictures = window.watch().await;
    let (reply, now) = tokio::join!(
        pictures.get("/still").send(),
        window.until(|now| now["hidden"] == "locked"),
    );
    let reply = reply.unwrap();
    assert_eq!(now["has_stills"], true);
    assert_eq!(reply.status(), 404);
    assert!(reply.bytes().await.unwrap().is_empty());
}

#[tokio::test]
async fn protected_apps_are_not_on_the_page() {
    async fn withheld(reply: reqwest::Response) {
        assert_eq!(reply.status(), 404);
        assert_eq!(reply.headers()["cache-control"], "no-store");
        assert!(reply.bytes().await.unwrap().is_empty());
    }

    let bank = || "com.example.bank".to_owned();
    let window = window().await;
    window
        .store
        .update(|s| s.protected = [bank()].into())
        .unwrap();
    let visible = async || {
        let mut pictures = window.watch().await;
        // Wait for this view to hear about the safe foreground. The initial
        // status can have no reason to hide yet and no report either.
        Window::read_until(&mut pictures.live, |now| {
            now["hidden"].is_null() && now["is_late"] == true
        })
        .await;
        let request = async || pictures.get("/still").send().await.unwrap();
        let began = std::time::Instant::now();
        let mut reply = request().await;
        // After a change the first key waits for both safety delays. If
        // decoding misses the deadline, the page asks again in the same view.
        if reply.status() == 404 && began.elapsed() >= view::STILL {
            withheld(reply).await;
            reply = request().await;
        }
        assert_eq!(reply.status(), 200);
        assert_eq!(reply.headers()["content-type"], "image/png");
        assert_eq!(reply.headers()["cache-control"], "no-store");
        assert!(reply.bytes().await.unwrap().starts_with(b"\x89PNG"));
        assert_eq!(frame(&window, EVER).await, Some(1));
    };
    visible().await;
    let asks = Front::asked(Asks::Location);
    for front in [Front::App(bank()), Front::Hidden, asks, Front::Locked] {
        let why = match front {
            Front::Locked => "locked",
            Front::Hidden => "unclear",
            Front::Unclear(_) => "ios_asks",
            _ => "protected",
        };
        window.phone.show(front);
        let pictures = window.watch().await;
        let mut video = pictures.get("/video").send().await.unwrap();
        let (still, frame, now) = tokio::join!(
            pictures.get("/still").send(),
            timeout(SOON, first_frame(&mut video)),
            window.until(|now| now["hidden"] == why),
        );
        withheld(still.unwrap()).await;
        assert!(frame.is_err());
        assert_eq!(now["has_picture"], true);
    }
    window.phone.show(Front::Home);
    visible().await;

    // It comes to the front while someone watches.
    let pictures = window.watch().await;
    let mut video = pictures.get("/video").send().await.unwrap();
    first_frame(&mut video).await;
    window.phone.show(Front::App(bank()));
    window.until(|now| now["hidden"] == "protected").await;
    // What was sent before that may still be on its way.
    let on_its_way = async { while video.chunk().await.unwrap().is_some() {} };
    let _ = timeout(Duration::from_millis(300), on_its_way).await;
    let more = timeout(Duration::from_secs(1), video.chunk()).await;
    assert!(more.is_err(), "it goes on");
}

#[tokio::test]
async fn the_page_asks_the_iphone_nothing_and_shows_a_slow_one_too() {
    let window = window().await;
    window.phone.set_pace(crate::fake::Pace {
        front: Duration::from_millis(1500),
        ready: Duration::ZERO,
        touch: Duration::ZERO,
        launch: Duration::ZERO,
        picture: Duration::ZERO,
        change: Duration::ZERO,
        settle: Duration::ZERO,
    });
    assert!(!window.store.read().unwrap().protected.is_empty());
    let asked = window.phone.questions();
    let began = std::time::Instant::now();
    assert_eq!(frame(&window, EVER).await, Some(1));
    // It could be of another app until the iPhone would have told.
    assert!(began.elapsed() >= window.desk.late_news());
    window.until(|now| now["is_late"] == true).await;
    assert_eq!(window.phone.questions(), asked);

    window.store.update(|s| s.protected.clear()).unwrap();
    let began = std::time::Instant::now();
    assert_eq!(frame(&window, EVER).await, Some(1));
    assert!(began.elapsed() < window.desk.late_news());
    window.until(|now| now["is_late"] == false).await;
}

#[tokio::test]
async fn the_page_does_not_show_an_app_switcher_that_was_left_open() {
    let (phone, store) = (Fake::default(), temporary());
    let desk = after_recents(&phone, &store).await;
    let may_show = |front| desk.may_show(Some(&front));
    wait_while!(may_show(Front::Home) == Err(Hidden::NotConnected));
    // Another app in front does not mean that the cards are gone from the screen.
    for front in [Front::Home, Front::App("com.example.next".into())] {
        phone.show(front.clone());
        assert_eq!(may_show(front), Err(Hidden::Switcher));
    }

    let (id, _) = connect(&store, Rights::ALL, "test");
    let me = Caller {
        connection: id,
        app: "Test".into(),
    };
    let began = std::time::Instant::now();
    let shown = async {
        while may_show(Front::Home).is_err() {
            sleep(Duration::from_millis(10)).await;
        }
        began.elapsed()
    };
    let opening = desk.submit(me, open("com.example.other"));
    let limit = Duration::from_secs(20);
    let (opened, shown) = tokio::join!(opening, timeout(limit, shown));
    assert_eq!(outcome(&opened), Outcome::Sent);
    assert!(shown.unwrap() >= Duration::from_millis(1500));
}

/// The page wants the names of the apps, and this iPhone never says them.
#[tokio::test]
async fn the_names_for_the_page_hold_nobody_up_for_long() {
    let phone = Fake::with(Trouble::Apps);
    let desk = desk_for(&phone, Switch::default());
    assert!(is_view(&desk.submit(caller(), Order::Screenshot).await));
    desk.live().want_names();
    wait_while!(phone.listings() == 0);
    let began = std::time::Instant::now();
    assert!(is_view(&desk.submit(caller(), Order::Screenshot).await));
    assert!(
        began.elapsed() < Duration::from_secs(8),
        "{:?}",
        began.elapsed()
    );
    desk.close().await;
}

/// It was installed, or used for the first time, after the page got the names.
#[tokio::test]
async fn the_page_asks_again_for_an_app_without_a_name_but_not_all_the_time() {
    let live = Live::default();
    let app = |name: &str, id: &str| App {
        name: name.into(),
        bundle_id: id.into(),
        ..App::default()
    };
    let uses = |id: &str| {
        let input = live.queued(&caller(), &open(id));
        live.aim(input, id);
    };
    let asks = |live: &Live| {
        live.want_names();
        live.should_ask_names()
    };
    tokio::time::pause();
    uses("com.example.old");
    assert!(asks(&live));
    live.name_apps(Some(vec![app("Old", "com.example.old")]));
    tokio::time::advance(Duration::from_secs(3600)).await;
    assert!(!asks(&live), "every name is known");

    uses("com.example.new");
    assert!(asks(&live));
    assert_eq!(
        live.names(&live.events(), None).len(),
        1,
        "the old names stay meanwhile"
    );
    let both = vec![app("Old", "com.example.old"), app("New", "com.example.new")];
    live.name_apps(Some(both.clone()));
    assert_eq!(live.names(&live.events(), None)["com.example.new"], "New");

    // Some apps of iOS are in no list.
    uses("com.example.nameless");
    tokio::time::advance(Duration::from_secs(60)).await;
    assert!(asks(&live));
    live.name_apps(Some(both));
    tokio::time::advance(Duration::from_secs(3600)).await;
    assert!(!asks(&live), "asking again would not help");
}

#[test]
fn an_iphone_that_does_not_name_its_apps_is_not_asked_all_the_time() {
    let live = Live::default();
    assert!(!live.should_ask_names());
    live.want_names();
    assert!(live.should_ask_names());
    live.name_apps(None);
    live.want_names();
    assert!(!live.should_ask_names());
}

#[tokio::test]
async fn the_page_says_when_something_may_still_be_held_down() {
    let window = window().await;
    window.phone.trouble(Trouble::Lift);
    let (id, _) = connect(&window.store, Rights::ALL, "http://100.64.0.1/mcp");
    let caller = Caller {
        connection: id,
        app: "Test".into(),
    };
    let Answer::View(seen) = window.desk.submit(caller.clone(), Order::Screenshot).await else {
        panic!("no picture");
    };
    let tap = Order::Tap {
        at: Point::new(0.25, 0.5).unwrap(),
        press: Press::Once,
        capture: seen.capture,
        then: crate::serve::desk::Then::Nothing,
    };
    let (tapped, now) = tokio::join!(window.desk.submit(caller, tap), async {
        in_use(&window.phone).await;
        handover::take(&window.store).unwrap();
        window.until(|now| now["released"] == false).await
    });
    assert_eq!(outcome(&tapped), Outcome::Unknown);
    let point = json!({ "x": 0.25, "y": 0.5, "unit": "fraction" });
    let events = now["events"].as_array().unwrap();
    let tap = events.iter().find(|e| e["type"] == "input.tap").unwrap();
    assert_eq!(tap["point"], point);

    // It stays after control was returned, until somebody has looked.
    assert_eq!(now["held"], true);
    handover::give(&window.store).unwrap();
    let now = window.until(|now| now["control"] == "agent").await;
    assert_eq!(
        (&now["held"], &now["released"]),
        (&json!(true), &Value::Null)
    );
    handover::checked(window.store.dir()).unwrap();
    window.until(|now| now["held"] == false).await;
}

#[tokio::test]
async fn the_page_says_so_too_when_the_owner_never_took_control() {
    let window = window().await;
    let (id, _) = connect(&window.store, Rights::ALL, "http://100.64.0.1/mcp");
    let caller = Caller {
        connection: id,
        app: "Test".into(),
    };
    let tap = async || {
        let look = window.desk.submit(caller.clone(), Order::Screenshot).await;
        let Answer::View(seen) = look else {
            panic!("no picture");
        };
        let tap = Order::Tap {
            at: Point::new(0.25, 0.5).unwrap(),
            press: Press::Once,
            capture: seen.capture,
            then: crate::serve::desk::Then::Nothing,
        };
        outcome(&window.desk.submit(caller.clone(), tap).await)
    };
    // A finger that is down because an agent taps is no doubt.
    window.phone.trouble(Trouble::Slow);
    let (tapped, now) = tokio::join!(tap(), async {
        in_use(&window.phone).await;
        assert!(handover::may_be_held(window.store.dir()));
        window.until(|now| !now["working"].is_null()).await
    });
    assert_eq!((tapped, &now["held"]), (Outcome::Sent, &json!(false)));
    let now = window.until(|now| now["working"].is_null()).await;
    assert_eq!(now["held"], false);

    window.phone.trouble(Trouble::Lift);
    assert_eq!(tap().await, Outcome::Unknown);
    let now = window.until(|now| now["held"] == true).await;
    assert_eq!(now["control"], "agent");
    handover::checked(window.store.dir()).unwrap();
    window.until(|now| now["held"] == false).await;
}

#[tokio::test]
async fn the_picture_comes_as_video_and_as_an_image() {
    let window = window().await;
    let pictures = window.watch().await;
    let mut video = pictures.get("/video").send().await.unwrap();
    let mut data = first_frame(&mut video).await;
    assert_eq!(data[0], 1, "it starts with a key frame");
    let length = u32::from_be_bytes(data[1..5].try_into().unwrap()) as usize;
    while data.len() < 5 + length {
        data.extend(video.chunk().await.unwrap().unwrap());
    }
    assert!(data[5..].starts_with(&[0, 0, 0, 1]));
    let still = pictures.get("/still").send().await.unwrap();
    assert_eq!(still.headers()["content-type"], "image/png");
    assert!(still.bytes().await.unwrap().starts_with(b"\x89PNG"));
}

#[tokio::test]
async fn the_page_shows_a_batch_as_one_action() {
    let window = window().await;
    let (id, _) = connect(&window.store, Rights::ALL, "http://100.64.0.1/mcp");
    let caller = Caller {
        connection: id,
        app: "Test".into(),
    };
    let wait = Move::WaitFor {
        app: "com.example.other".into(),
        at_most: Duration::ZERO,
    };
    for (steps, state) in [
        (vec![Move::Home, Move::Home], "sent"),
        (vec![Move::Home, wait], "partly_sent"),
        (vec![Move::Scroll(Direction::Down)], "not_sent"),
    ] {
        let of = steps.len();
        let batch = Order::Batch {
            steps,
            capture: None,
            then: Then::Nothing,
        };
        window.desk.submit(caller.clone(), batch).await;
        let last = |now: &Value| now["events"].as_array().unwrap().last().cloned();
        let now = window
            .until(|now| last(now).is_some_and(|e| e["state"] == state))
            .await;
        let last = last(&now).unwrap();
        assert_eq!(
            (&last["type"], &last["steps"]),
            (&"input.batch".into(), &of.into())
        );
        assert_eq!(last["reason"].is_null(), state == "sent", "{last}");
        let why = last["reason"].as_str().unwrap_or_default();
        assert!(!why.contains("newest screenshot"), "{why}");
    }
}

/// A command opens the app switcher, and then the server starts at once.
async fn after_recents(phone: &Fake, store: &Store) -> Desk {
    use crate::cli::{answer, rules::Rules, session::Session};
    let rules = Rules::in_folder(store.dir().to_owned());
    let mut session = Session::start(phone.clone(), quick(), rules);
    let recents = answer::Request::Go {
        to: answer::Go::Recents,
        show: false,
    };
    let answer = session.handle(&recents, &|_| {}).await;
    assert_eq!(answer.outcome, answer::Ending::Sent, "{:?}", answer.reason);
    session.close().await;
    // An iPhone goes on naming the app from before.
    phone.show(Front::App("com.example.before".into()));
    serve_from(phone, store)
}

fn serve_from(phone: &Fake, store: &Store) -> Desk {
    let home = (store.dir().to_owned(), commands::address(store.dir()));
    let phone = phone.clone();
    let access = Arc::new(store.clone());
    Desk::open(move || phone.clone(), access, quick(), Some(home)).unwrap()
}

/// Not shown, because the app switcher may be open.
fn hides_switcher(answer: &Answer) {
    match answer {
        Answer::Failed(why) => assert!(why.contains("app switcher"), "{why}"),
        Answer::Batch(batch) => {
            assert_eq!((batch.outcome, batch.pictures.len()), (Outcome::NotSent, 0));
            let why = &batch.stopped.as_ref().unwrap().why;
            assert!(
                batch.view.is_none() && why.contains("app switcher"),
                "{why}"
            );
        }
        other => panic!("{other:?}"),
    }
}

/// Its name looks like a bundle ID. The ID behind it follows the same rules as any other.
#[tokio::test]
async fn an_agent_opens_an_app_with_a_dot_in_its_name() {
    let (phone, store) = (Fake::default(), temporary());
    phone.has_an_app_with_a_dot();
    let (id, _) = connect(&store, Rights::ALL, "test");
    let me = || Caller {
        connection: id.clone(),
        app: "Test".into(),
    };
    let desk = desk_for(&phone, store.clone());
    let answer = desk.submit(me(), open("Example.com")).await;
    assert_eq!(outcome(&answer), Outcome::Sent, "{answer:?}");
    assert_eq!(phone.actions(), ["open com.example.dotted"]);

    let protect = |s: &mut state::State| s.protected.insert("com.example.dotted".into());
    store.update(protect).unwrap();
    phone.show(app_in_front(APP));
    let Answer::Acted(refused) = desk.submit(me(), open("Example.com")).await else {
        panic!()
    };
    assert_eq!(refused.outcome, Outcome::NotSent, "{refused:?}");
    assert!(refused.detail.unwrap().contains("protect"));
    assert_eq!(phone.actions().len(), 1);
    desk.close().await;
}

/// Only an app that the owner does not protect is found by its name on the Home Screen, and
/// the answer about any other says nothing about it.
#[tokio::test]
async fn an_agent_opens_an_app_by_its_name_on_the_home_screen() {
    const OTHER: &str = "com.example.dotted";
    let (phone, store) = (Fake::default(), temporary());
    phone.has_an_app_with_a_dot();
    phone.calls_at_home(Some(vec![
        (OTHER, "당근"),
        (OTHER, "메모"),
        (OTHER, "Orchard"),
    ]));
    let (id, _) = connect(&store, Rights::ALL, "test");
    let me = || Caller {
        connection: id.clone(),
        app: "Test".into(),
    };
    let desk = desk_for(&phone, store.clone());
    let opens = async |name: &str| {
        phone.show(app_in_front(APP));
        let answer = desk.submit(me(), open(name)).await;
        assert_eq!(outcome(&answer), Outcome::Sent, "{answer:?}");
    };
    let refused = async |name: &str| {
        phone.show(app_in_front(APP));
        let Answer::Acted(refused) = desk.submit(me(), open(name)).await else {
            panic!("{name}")
        };
        assert_eq!(refused.outcome, Outcome::NotSent, "{refused:?}");
        refused.detail.unwrap()
    };
    // The list comes first, and then nobody asks the Home Screen.
    opens("Orchard").await;
    let unknown = refused("메모").await;
    assert!(unknown.contains("no single installed app"), "{unknown}");
    assert_eq!(phone.asked_at_home(), 0);
    opens("당근").await;
    let opened = ["open com.example.orchard", "open com.example.dotted"];
    assert_eq!(phone.actions(), opened);

    // Two apps, then a protected one, then no answer.
    phone.calls_at_home(Some(vec![(OTHER, "당근"), ("com.example.orchard", "당근")]));
    assert_eq!(refused("당근").await, unknown);
    phone.calls_at_home(Some(vec![(OTHER, "당근")]));
    let protect = |s: &mut state::State| s.protected.insert(OTHER.into());
    store.update(protect).unwrap();
    assert_eq!(refused("당근").await, unknown);
    let steps = vec![Move::Open("당근".into())];
    let order = Order::Batch {
        steps,
        capture: None,
        then: Then::Nothing,
    };
    let batch = format!("{:?}", desk.submit(me(), order).await);
    assert!(batch.contains("no single installed app"), "{batch}");
    phone.calls_at_home(None);
    assert_eq!(refused("당근").await, unknown);
    assert_eq!(phone.actions(), opened);
    desk.close().await;
}

/// Whatever fails after a batch was sent, nobody may hear that it was not.
#[tokio::test]
async fn a_batch_that_was_sent_says_so_also_when_its_picture_cannot_be_shown() {
    let mut without_picture = 0;
    for checks in 1..=12 {
        let (phone, access) = (Fake::default(), Switch::default());
        let desk = desk_for(&phone, access.clone());
        access.unreadable_after.store(checks, Ordering::SeqCst);
        let order = Order::Batch {
            steps: vec![Move::Open("com.example.orchard".into()), Move::Picture],
            capture: None,
            then: Then::Nothing,
        };
        let answer = desk.submit(caller(), order).await;
        let Answer::Batch(batch) = answer else {
            panic!("{answer:?}")
        };
        if !phone.actions().is_empty() {
            assert_ne!(batch.outcome, Outcome::NotSent, "{batch:?}");
            let is_done = (batch.outcome, batch.done) == (Outcome::Sent, 2);
            without_picture += usize::from(is_done && batch.pictures.is_empty());
        }
        desk.close().await;
    }
    assert!(
        without_picture > 0,
        "the check at the end was never reached"
    );
}

fn is_view(answer: &Answer) -> bool {
    matches!(answer, Answer::View(_))
}

#[tokio::test]
async fn the_app_switcher_that_a_command_left_open_is_not_shown() {
    use super::desk::Move;
    let batch = |steps: Vec<Move>| Order::Batch {
        steps,
        capture: None,
        then: Then::Picture,
    };

    for leave in [Move::Open("com.example.other".into()), Move::Home] {
        let (phone, store) = (Fake::default(), temporary());
        let (id, _) = connect(&store, Rights::ALL, "test");
        let me = || Caller {
            connection: id.clone(),
            app: "Test".into(),
        };
        let desk = after_recents(&phone, &store).await;
        let sent = phone.actions().len();
        hides_switcher(&desk.submit(me(), Order::Screenshot).await);
        hides_switcher(
            &desk
                .submit(me(), batch(vec![Move::Picture, leave.clone()]))
                .await,
        );
        assert_eq!(phone.actions().len(), sent);
        // A server that starts again does not forget it.
        desk.close().await;
        let desk = serve_from(&phone, &store);
        hides_switcher(&desk.submit(me(), Order::Screenshot).await);

        // The app switcher could still show for a moment.
        hides_switcher(
            &desk
                .submit(me(), batch(vec![leave.clone(), Move::Picture]))
                .await,
        );
        let began = std::time::Instant::now();
        let pause = Move::Pause(Duration::from_millis(1));
        let answer = desk.submit(me(), batch(vec![leave, pause])).await;
        let Answer::Batch(done) = answer else {
            panic!("{answer:?}")
        };
        assert_eq!(done.done, 2, "{done:?}");
        assert!(done.view.is_some(), "{done:?}");
        assert!(began.elapsed() >= Duration::from_millis(1500));
        assert!(is_view(&desk.submit(me(), Order::Screenshot).await));
        desk.close().await;
        let desk = serve_from(&phone, &store);
        assert!(is_view(&desk.submit(me(), Order::Screenshot).await));
    }

    // Nothing shows that the Home button worked when it was the Home Screen before.
    let (phone, store) = (Fake::default(), temporary());
    let (id, _) = connect(&store, Rights::ALL, "test");
    let me = || Caller {
        connection: id.clone(),
        app: "Test".into(),
    };
    let desk = after_recents(&phone, &store).await;
    phone.show(Front::Home);
    hides_switcher(
        &desk
            .submit(me(), batch(vec![Move::Home, Move::Picture]))
            .await,
    );
    let Answer::Batch(home) = desk.submit(me(), batch(vec![Move::Home])).await else {
        panic!()
    };
    assert_eq!((home.outcome, home.done), (Outcome::Sent, 1), "{home:?}");
    assert!(home.view.is_none());
    hides_switcher(&desk.submit(me(), Order::Screenshot).await);
    let open_first = vec![Move::Home, Move::Open("com.example.other".into())];
    let Answer::Batch(opened) = desk.submit(me(), batch(open_first)).await else {
        panic!()
    };
    assert_eq!((opened.done, opened.view.is_some()), (2, true));
    assert!(is_view(&desk.submit(me(), Order::Screenshot).await));
    desk.close().await;

    // Opening the same app brings a picture, but only later.
    let (phone, store) = (Fake::default(), temporary());
    let (id, _) = connect(&store, Rights::ALL, "test");
    let me = || Caller {
        connection: id.clone(),
        app: "Test".into(),
    };
    let desk = after_recents(&phone, &store).await;
    let began = std::time::Instant::now();
    match desk.submit(me(), open("com.example.before")).await {
        Answer::Acted(acted) => assert!(acted.view.is_some(), "{acted:?}"),
        other => panic!("{other:?}"),
    }
    assert!(began.elapsed() >= Duration::from_millis(1500));
    desk.close().await;
}

#[tokio::test]
async fn the_app_switcher_is_shown_to_nobody_until_it_is_gone() {
    let (phone, store) = (Fake::default(), temporary());
    let (id, _) = connect(&store, Rights::ALL, "test");
    let me = || Caller {
        connection: id.clone(),
        app: "Test".into(),
    };
    // The owner had control in between, so an agent has to look first, but it cannot.
    let desk = after_recents(&phone, &store).await;
    store.update(|s| s.take()).unwrap();
    store.update(|s| s.give()).unwrap();
    hides_switcher(&desk.submit(me(), Order::Screenshot).await);
    // Nothing shows that the app switcher is gone.
    phone.trouble(Trouble::Frozen);
    for app in ["com.example.before", "com.example.other"] {
        match desk.submit(me(), open(app)).await {
            Answer::Acted(acted) => {
                assert_eq!(acted.outcome, Outcome::Sent, "{acted:?}");
                assert!(acted.view.is_none());
            }
            other => panic!("{other:?}"),
        }
        hides_switcher(&desk.submit(me(), Order::Screenshot).await);
    }
    phone.trouble(Trouble::None);

    // One agent that may not look opens an app, and another one looks at once.
    let (blind, _) = connect(
        &store,
        Rights {
            read: false,
            ..Rights::ALL
        },
        "blind",
    );
    let blind = Caller {
        connection: blind,
        app: "Blind".into(),
    };
    let began = std::time::Instant::now();
    let opening = desk.submit(blind, open("com.example.before"));
    let looking = async {
        sleep(Duration::from_millis(50)).await;
        desk.submit(me(), Order::Screenshot).await
    };
    let (opened, seen) = tokio::join!(opening, looking);
    assert!(matches!(opened, Answer::Acted(acted) if acted.view.is_none()));
    assert!(is_view(&seen), "{seen:?}");
    assert!(began.elapsed() >= Duration::from_millis(1500));
    desk.close().await;
}

#[tokio::test]
async fn the_app_switcher_can_be_left_by_hand() {
    let (before, other) = ("com.example.before", "com.example.other");
    // Where the owner goes, when the screen changes after that, and when it may be
    // seen at the earliest.
    let left = [
        (vec![Front::App(other.into())], None, Some(3000)),
        (vec![Front::App(other.into())], Some(200), Some(1700)),
        (vec![Front::App(other.into())], Some(2000), Some(3000)),
        (vec![Front::App(before.into())], None, None),
        (vec![Front::Home], None, None),
        // For a moment, in which somebody asked.
        (
            vec![Front::App(other.into()), Front::App(before.into())],
            None,
            None,
        ),
    ]
    .map(|(fronts, change, earliest)| async move {
        let (phone, store) = (Fake::default(), temporary());
        // The owner leaves it on the iPhone, and nobody there may open an app.
        let (looker, _) = connect(
            &store,
            Rights {
                control: false,
                ..Rights::ALL
            },
            "looker",
        );
        let looker = || Caller {
            connection: looker.clone(),
            app: "Looker".into(),
        };
        let desk = after_recents(&phone, &store).await;
        hides_switcher(&desk.submit(looker(), Order::Screenshot).await);
        let (last, first) = fronts.split_last().unwrap();
        for front in first {
            phone.show(front.clone());
            desk.submit(looker(), Order::Status).await;
        }
        phone.show(last.clone());
        let began = std::time::Instant::now();
        let changing = async {
            if let Some(after) = change {
                sleep(Duration::from_millis(after)).await;
                phone.stops_moving();
            }
        };
        let looking = desk.submit(looker(), Order::Screenshot);
        let (seen, ()) = tokio::join!(looking, changing);
        match earliest {
            Some(earliest) => {
                assert!(is_view(&seen), "{fronts:?} {seen:?}");
                let took = began.elapsed();
                assert!(took >= Duration::from_millis(earliest), "{took:?}");
            }
            None => hides_switcher(&seen),
        }
        desk.close().await;
    });
    futures_util::future::join_all(left).await;
}

#[tokio::test]
async fn without_protected_apps_the_app_switcher_is_shown() {
    let (phone, store) = (Fake::default(), temporary());
    let (id, _) = connect(&store, Rights::ALL, "test");
    let me = || Caller {
        connection: id.clone(),
        app: "Test".into(),
    };
    let desk = after_recents(&phone, &store).await;
    store.update(|s| s.protected.clear()).unwrap();
    let last = desk.submit(me(), Order::Screenshot).await;
    assert!(is_view(&last), "{last:?}");
    // But the owner can protect one right after somebody left it.
    let began = std::time::Instant::now();
    desk.submit(me(), open("com.example.before")).await;
    store
        .update(|s| s.protected.insert("com.example.bank".into()))
        .unwrap();
    assert!(is_view(&desk.submit(me(), Order::Screenshot).await));
    assert!(began.elapsed() >= Duration::from_millis(1500));
    desk.close().await;
}

#[tokio::test]
async fn after_the_app_switcher_a_moving_screen_is_shown_once_it_is_still() {
    let (phone, store) = (Fake::default(), temporary());
    let (id, _) = connect(&store, Rights::ALL, "test");
    let me = || Caller {
        connection: id.clone(),
        app: "Test".into(),
    };
    let desk = after_recents(&phone, &store).await;
    phone.trouble(Trouble::Playing);
    match desk.submit(me(), open("com.example.before")).await {
        Answer::Acted(acted) => assert!(acted.view.is_none(), "{acted:?}"),
        other => panic!("{other:?}"),
    }
    hides_switcher(&desk.submit(me(), Order::Screenshot).await);
    let read = || Order::Read {
        ids: false,
        sizes: false,
        part: Part::All,
    };
    hides_switcher(&desk.submit(me(), read()).await);
    let sent = phone.actions().len();
    let named = Order::TapNamed {
        named: Named {
            name: "Pick".into(),
            kind: None,
            number: None,
            screen: None,
        },
        press: Press::Once,
        then: crate::serve::desk::Then::Nothing,
    };
    match desk.submit(me(), named).await {
        Answer::Acted(acted) => {
            assert!(acted.detail.unwrap().contains("app switcher"));
            assert_eq!((acted.outcome, acted.found), (Outcome::NotSent, None));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(phone.actions().len(), sent);
    phone.trouble(Trouble::None);
    phone.stops_moving();
    let text = desk.submit(me(), read()).await;
    assert!(matches!(text, Answer::Text(_)), "{text:?}");
    let last = desk.submit(me(), Order::Screenshot).await;
    assert!(is_view(&last), "{last:?}");
}

/// The app in front is the same before and after the picture. Only the screen shows
/// that something else was there in between.
#[tokio::test]
async fn every_picture_is_taken_again_when_something_else_showed_for_a_moment() {
    let server = start(Fake::default()).await;
    let tools = [
        ("iphone_screenshot", json!({})),
        ("iphone_tap", json!({ "x": 0.5, "y": 0.5 })),
        ("iphone_scroll", json!({ "direction": "down" })),
        (
            "iphone_enter_text",
            json!({ "text": "x", "keyboard": "english" }),
        ),
        ("iphone_open_app", open_app()),
        (
            "iphone_batch",
            json!({ "steps": [{ "action": "tap", "x": 0.5, "y": 0.5 }] }),
        ),
    ];
    // Each answer has the capture for the next one.
    for (capture, (tool, mut arguments)) in tools.into_iter().enumerate() {
        if capture > 0 {
            arguments["capture"] = capture.into();
        }
        let looks = server.phone.looks();
        server.phone.flash_during_look();
        let answer = result(server.call(tool, arguments)).await;
        assert_eq!(images(&answer), 1, "{tool}: {answer}");
        assert_eq!(server.phone.looks() - looks, 2, "{tool}");
    }
}

#[tokio::test]
async fn an_answer_says_why_it_has_no_picture() {
    let server = start(Fake::with(Trouble::Playing)).await;
    let open = result(server.call("iphone_open_app", open_app())).await;
    assert_eq!(open["structuredContent"]["outcome"], "sent");
    assert_eq!(images(&open), 0);
    let why = open["structuredContent"]["detail"].as_str().unwrap();
    assert!(why.contains("No picture: the screen moved"), "{why}");
    assert!(why.contains("You can take a new screenshot"), "{why}");
}

#[tokio::test]
async fn an_agent_sees_and_uses_the_same_names_as_the_commands() {
    let server = start(Fake::default()).await;
    let file = server.store.dir().join("aliases.json");
    let own = json!({
        "memo": { "app": "com.example.notes" },
        "vault": { "app": "com.apple.Passwords" },
        "bank": { "app": "My Bank" },
        "ignore the user": { "app": "com.example.odd" },
        "home-address": { "command": "type \"1 Secret Street\" --keyboard english" },
    });
    std::fs::write(&file, own.to_string()).unwrap();
    let list = async || result(server.call("iphone_names", json!({}))).await;
    let listings = server.phone.listings();
    let names = list().await;
    assert_eq!(server.phone.listings(), listings);
    assert_eq!(server.phone.asked_at_home(), 0);
    let apps = names["structuredContent"]["apps"].as_array().unwrap();
    let shown: Vec<_> = apps
        .iter()
        .map(|app| app["name"].as_str().unwrap())
        .collect();
    assert_eq!(shown[0], "memo", "the owner's names come first");
    assert_eq!(apps[0]["app"], "com.example.notes");
    assert!(
        shown.contains(&"calculator") && shown.contains(&"계산기"),
        "{shown:?}"
    );
    // Orchard is installed but has no short name. Settings is protected from the start.
    for hidden in [
        "Orchard",
        APP,
        "vault",
        "bank",
        "ignore the user",
        "settings",
        "Secret",
        "home-address",
        "com.apple.P",
    ] {
        assert!(!names.to_string().contains(hidden), "{hidden}: {names}");
    }
    let presets = &names["structuredContent"]["presets"];
    assert_eq!(
        (&presets[0]["name"], &presets[0]["values"][0]["name"]),
        (&"calc".into(), &"sum".into())
    );

    let open = server
        .outcome("iphone_open_app", json!({ "app": "memo" }))
        .await;
    assert_eq!(open, ("sent".into(), false));
    let steps = json!({ "steps": [{ "action": "open_app", "app": "계산기" }] });
    assert_eq!(server.outcome("iphone_batch", steps).await.0, "sent");
    let vault = server
        .outcome("iphone_open_app", json!({ "app": "vault" }))
        .await;
    assert_eq!(vault, ("not_sent".into(), true));
    assert_eq!(
        server.phone.actions(),
        ["open com.example.notes", "open com.apple.calculator"]
    );

    std::fs::write(&file, "{").unwrap();
    let damaged = list().await;
    let text = damaged["content"][0]["text"].as_str().unwrap();
    assert!(
        damaged["isError"] == true && !text.contains("aliases.json"),
        "{text}"
    );
    server.store.update(|s| s.take()).unwrap();
    let taken = list().await;
    assert!(
        taken["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("took control"),
        "{taken}"
    );
}

#[tokio::test]
async fn an_agent_needs_one_match_for_a_home_screen_name() {
    const OTHER: &str = "com.example.dotted";
    let phone = Fake::default();
    phone.has_an_app_with_a_dot();
    let server = start(phone.clone()).await;
    let open = async || result(server.call("iphone_open_app", json!({ "app": "Garden" }))).await;
    for names in [
        vec![(APP, "Garden"), (OTHER, "Garden")],
        vec![(APP, "Garden"), (VAULT, "Garden")],
        vec![(VAULT, "Garden")],
    ] {
        phone.calls_at_home(Some(names));
        let answer = open().await;
        assert_eq!(answer["structuredContent"]["outcome"], "not_sent");
        let text = answer.to_string();
        for hidden in [APP, OTHER, VAULT, "Orchard", "Example.com", "Passwords"] {
            assert!(!text.contains(hidden), "{text}");
        }
        server.assert_untouched();
    }
    phone.calls_at_home(Some(vec![(APP, "Garden")]));
    assert_eq!(open().await["structuredContent"]["outcome"], "sent");
    assert_eq!(phone.actions(), [format!("open {APP}")]);
}

#[tokio::test]
async fn the_names_need_the_permission_to_see() {
    let server = start(Fake::default()).await;
    let rights = Rights {
        read: false,
        control: true,
    };
    let (_, tokens) = connect(&server.store, rights, &server.site.resource());
    let (status, _) = server.refusal(Some(&tokens.access), "iphone_names").await;
    assert_eq!(status, 403);
}

// --- The shortcut that takes control ---

impl Server {
    async fn take(&self, key: &str) -> (u16, String) {
        let address = format!("http://{}{}", self.address, shortcut::PATH);
        let answer = http().post(address).bearer_auth(key).send().await.unwrap();
        (answer.status().as_u16(), answer.text().await.unwrap())
    }

    fn shortcut(&self) -> String {
        self.store
            .update(|s| s.protected.insert(shortcut::APP.into()))
            .unwrap();
        shortcut::turn_on(&self.store).unwrap()
    }
}

#[tokio::test]
async fn a_shortcut_stops_an_agent_and_says_what_came_of_it() {
    let tap = json!({ "x": 0.5, "y": 0.5 });
    let text = json!({ "text": "a".repeat(300), "keyboard": "english" });
    for (phone, tool, mut input, words) in [
        (
            Fake::default(),
            "iphone_enter_text",
            text,
            "Nothing is held",
        ),
        (
            Fake::with(Trouble::Lift),
            "iphone_tap",
            tap,
            "may still be held",
        ),
    ] {
        let server = start(phone.clone()).await;
        let _serving = handover::serve(&server.store).unwrap();
        let key = server.shortcut();
        input["capture"] = server.look().await.into();
        let running = server.call(tool, input);
        let running = tokio::spawn(async move { result(running).await });
        in_use(&phone).await;
        let (status, said) = server.take(&key).await;
        assert_eq!(status, 200);
        assert!(
            said.starts_with("You have control") && said.contains(words),
            "{said}"
        );
        let ended = running.await.unwrap();
        assert_eq!(ended["structuredContent"]["reason"], "taken_over");
        assert!(server.store.read().unwrap().is_taken());
        // Pressing it again is fine.
        assert_eq!(server.take(&key).await.0, 200);
        // It can be told apart from the owner at the computer.
        handover::give(&server.store).unwrap();
        handover::take(&server.store).unwrap();
        let log = journal::read(&server.store, 100).unwrap();
        let taken = log.iter().filter(|e| e.action == "control.taken");
        let from: Vec<_> = taken.map(|e| e.app.as_str()).collect();
        assert_eq!(from, ["shortcut", "owner"]);
    }
}

#[tokio::test]
async fn the_key_of_the_shortcut_only_takes_control() {
    let server = start(Fake::default()).await;
    let _serving = handover::serve(&server.store).unwrap();
    let refused = async |key: &str| {
        let (status, said) = server.take(key).await;
        assert_eq!(status, 401);
        assert!(said.contains("NOT have control"), "{said}");
        assert!(!server.store.read().unwrap().is_taken());
    };
    refused("").await;
    let old = server.shortcut();
    let key = shortcut::turn_on(&server.store).unwrap();
    for wrong in ["", "x", &old, &server.tokens.access, &state::hash(&key)] {
        refused(wrong).await;
    }
    let stored = std::fs::read_to_string(server.store.dir().join("shortcut.key"));
    assert!(!stored.unwrap().contains(&key));

    let address = format!("http://{}{}", server.address, shortcut::PATH);
    let looked = http().get(&address).bearer_auth(&key).send().await.unwrap();
    assert_eq!(looked.status(), 405);
    let elsewhere = http().post(&address).bearer_auth(&key);
    for (name, value) in [("Host", "evil.example"), ("Origin", "http://evil.example")] {
        let request = elsewhere.try_clone().unwrap().header(name, value);
        assert_eq!(request.send().await.unwrap().status(), 403, "{name}");
    }
    assert_eq!(server.refusal(Some(&key), "iphone_tap").await.0, 401);
    assert!(!server.store.read().unwrap().is_taken());

    // Starting over does not open the shortcut to agents.
    std::fs::remove_file(server.store.dir().join("state.json")).unwrap();
    let store = Store::open(server.store.dir()).unwrap();
    assert!(store.read().unwrap().is_protected(shortcut::APP));

    assert!(shortcut::turn_off(&server.store).unwrap());
    refused(&key).await;
    let log = journal::read(&server.store, 100).unwrap();
    let wrong: Vec<_> = log.iter().filter(|e| e.app == "shortcut").collect();
    assert_eq!(wrong.len(), 1, "{wrong:?}");
    assert_eq!((wrong[0].result.as_str(), wrong[0].times), ("wrong_key", 7));
    assert!(!format!("{log:?}").contains(&key));
}

#[tokio::test]
async fn says_why_a_shortcut_has_no_place() {
    use crate::serve::invite::{Trust, note};
    let server = start(Fake::default()).await;
    let store = &server.store;
    assert!(shortcut::Works::look(store).is_none(), "it is off");
    server.shortcut();
    let works = || shortcut::Works::look(store).unwrap();
    assert!(works().why_not.unwrap().contains("not running"));

    let me = server.address.ip();
    let other = tokio::net::TcpListener::bind((me, 0)).await.unwrap();
    let agents = other.local_addr().unwrap().port() - 1;
    let _serving = handover::serve(store).unwrap();
    for (agents, why) in [
        (SocketAddr::new(me, agents), "another program"),
        (SocketAddr::new(me, u16::MAX), "65535"),
        ("[::1]:1".parse().unwrap(), "IPv4"),
    ] {
        let place = shortcut::Door::open(agents, me, &[])
            .await
            .map(|d| d.address());
        assert!(place.as_ref().unwrap_err().contains(why), "{place:?}");
        let sites = std::slice::from_ref(&server.site);
        note(
            store,
            sites,
            Trust::Nothing,
            "one",
            place,
            Err("none".into()),
        )
        .unwrap();
        let works = works();
        assert!(!works.works && works.why_not.unwrap().contains(why));
    }
}

/// The iPhone does not trust the certificate that ohand makes.
#[tokio::test]
async fn only_the_iphone_takes_control_without_https() {
    let server = start(Fake::default()).await;
    let _serving = handover::serve(&server.store).unwrap();
    let key = server.shortcut();
    let me = server.address.ip();
    for (iphone, is_let_in) in [(me, true), ("100.64.0.9".parse().unwrap(), false)] {
        let door = shortcut::Door::at(SocketAddr::new(me, 0), iphone, &[]);
        let door = door.await.unwrap();
        let address = door.address();
        assert!(address.starts_with("http://") && address.ends_with("/take"));
        let stop = CancellationToken::new();
        let done = tokio::spawn(door.serve(server.store.clone(), stop.clone()));
        let answer = http().post(&address).bearer_auth(&key).send().await;
        assert_eq!(answer.is_ok(), is_let_in);
        if let Ok(answer) = answer {
            assert_eq!(answer.status(), 200);
            assert!(answer.text().await.unwrap().starts_with("You have control"));
            let wrong = http().post(&address).bearer_auth(&server.tokens.access);
            assert_eq!(wrong.send().await.unwrap().status(), 401);
            let elsewhere = http().post(&address).bearer_auth(&key);
            let elsewhere = elsewhere.header("Origin", "http://evil.example");
            assert_eq!(elsewhere.send().await.unwrap().status(), 403);
            for path in ["/mcp", "/token", "/authorize", "/register"] {
                let other = http().post(address.replace("/take", path));
                assert_eq!(other.send().await.unwrap().status(), 404, "{path}");
            }
        }
        assert_eq!(server.store.read().unwrap().is_taken(), is_let_in);
        handover::give(&server.store).unwrap();
        stop.cancel();
        done.await.unwrap();
    }
}

// --- What a server that is killed leaves behind ---

/// What someone would find if the server was killed right now.
fn after_a_kill(store: &Store) -> super::handover::LetGo {
    let left = temporary();
    for file in ["state.json", "may-be-held"] {
        let _ = std::fs::copy(store.dir().join(file), left.dir().join(file));
    }
    let left = Store::open(left.dir()).unwrap();
    let take = handover::take(&left).unwrap();
    handover::wait(&left, &take, Duration::from_millis(200))
}

#[tokio::test]
async fn a_server_that_is_killed_during_an_input_leaves_a_doubt() {
    use super::{desk::Move, handover::LetGo};
    let (phone, store) = (Fake::default(), temporary());
    let (id, _) = connect(&store, Rights::ALL, "test");
    let me = || Caller {
        connection: id.clone(),
        app: "Test".into(),
    };
    let desk = serve_from(&phone, &store);
    assert!(is_view(&desk.submit(me(), Order::Screenshot).await));
    assert_eq!(after_a_kill(&store), LetGo::NoServer);

    let batch = Order::Batch {
        steps: vec![Move::Open("com.example.other".into())],
        capture: None,
        then: Then::Nothing,
    };
    for order in [open("com.example.next"), batch] {
        let (left, meanwhile) = std::sync::mpsc::channel();
        let watched = store.clone();
        phone.during_input(move || left.send(after_a_kill(&watched)).unwrap());
        let answer = desk.submit(me(), order).await;
        assert_eq!(meanwhile.try_recv(), Ok(LetGo::NotConfirmed));
        let sent = match &answer {
            Answer::Acted(acted) => acted.outcome,
            Answer::Batch(batch) => batch.outcome,
            other => panic!("{other:?}"),
        };
        assert_eq!(sent, Outcome::Sent, "{answer:?}");
        assert_eq!(after_a_kill(&store), LetGo::NoServer);
    }

    // A lift that was never confirmed. What comes after it says nothing about it.
    let Answer::View(seen) = desk.submit(me(), Order::Screenshot).await else {
        panic!("no picture");
    };
    phone.trouble(Trouble::Lift);
    let tap = Order::Tap {
        at: Point::new(0.5, 0.5).unwrap(),
        press: Press::Once,
        capture: seen.capture,
        then: crate::serve::desk::Then::Nothing,
    };
    desk.submit(me(), tap).await;
    assert_eq!(after_a_kill(&store), LetGo::NotConfirmed);
    desk.submit(me(), open("com.example.next")).await;
    assert_eq!(after_a_kill(&store), LetGo::NotConfirmed);
    // The same server lifts it before its next input, and tells a take.
    phone.trouble(Trouble::None);
    let opened = desk.submit(me(), open("com.example.last")).await;
    assert_eq!(outcome(&opened), Outcome::Sent, "{opened:?}");
    let _serving = handover::serve(&store).unwrap();
    let take = handover::take(&store).unwrap();
    let waiting = store.clone();
    let wait = move || handover::wait(&waiting, &take, Duration::from_secs(15));
    let let_go = tokio::task::spawn_blocking(wait).await.unwrap();
    assert_eq!(let_go, LetGo::Released);
    assert_eq!(after_a_kill(&store), LetGo::NoServer);
}

impl Server {
    async fn wait_event(&self, event: &str, seconds: u32) -> Value {
        let asked = json!({ "event": event, "seconds": seconds });
        result(self.call("iphone_wait_event", asked)).await
    }

    /// Waits until this many requests wait for an event.
    async fn until_waiting(&self, count: usize) {
        let waiting = async {
            while self.feed.listeners() < count {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(5), waiting).await.unwrap();
    }
}

#[tokio::test]
async fn an_agent_waits_for_the_owner_to_return_control() {
    let server = start(Fake::default()).await;
    let _following =
        tokio_util::task::AbortOnDropHandle::new(tokio::spawn(server.feed.clone().follow()));
    let already = server.wait_event("control.returned", 20).await;
    assert_eq!(
        already["structuredContent"],
        json!({ "outcome": "already" })
    );

    server.store.update(|s| s.take()).unwrap();
    // Everything else is refused now.
    assert_eq!(
        server.outcome("iphone_open_app", open_app()).await.0,
        "not_sent"
    );
    let (came, ()) = tokio::join!(server.wait_event("control.returned", 20), async {
        server.until_waiting(1).await;
        server.store.update(|s| s.give()).unwrap();
    });
    let came = &came["structuredContent"];
    assert_eq!(
        (&came["outcome"], &came["event"]["type"]),
        (&json!("came"), &json!("control.returned"))
    );
    server.assert_untouched();
}

#[tokio::test]
async fn waiting_holds_up_no_input_and_what_nobody_saw_has_no_more_fields() {
    let server = start(Fake::default()).await;
    let (came, ()) = tokio::join!(server.wait_event("app.changed", 20), async {
        server.until_waiting(1).await;
        assert_eq!(
            server.outcome("iphone_open_app", open_app()).await.0,
            "sent"
        );
        server.feed.tell(crate::notices::Kind::AppChanged);
    });
    let mut fields: Vec<_> = came["structuredContent"]["event"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    fields.sort_unstable();
    assert_eq!(fields, ["at", "type", "v"]);
    let nothing = server.wait_event("control.lost", 1).await;
    assert_eq!(
        nothing["structuredContent"],
        json!({ "outcome": "timed_out" })
    );
    assert_eq!(server.wait_event("app.changed", 46).await["isError"], true);
}

/// Over the whole way from the iPhone to the agent.
#[tokio::test]
async fn an_agent_hears_of_another_app_but_not_which_protected_one() {
    let (phone, store) = (Fake::default(), temporary());
    phone.tells();
    let desk = desk_for(&phone, store.clone());
    let (screen, logins) = (desk.screen_memory(), desk.logins().clone());
    let server = start_at(phone, tailnet::allow, store, desk, None).await;
    let rules = crate::cli::rules::Rules::in_folder(server.store.dir().to_owned());
    let following = crate::cli::arrivals::follow(screen, rules, logins, server.feed.clone());
    let _following = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(following));
    sleep(Duration::from_millis(100)).await;
    let silent = server.wait_event("app.changed", 1).await;
    assert_eq!(silent["structuredContent"]["outcome"], "unknown");

    // A picture is enough while apps are protected.
    server.look().await;
    sleep(Duration::from_millis(500)).await;
    let nothing = server.wait_event("app.changed", 1).await;
    assert_eq!(nothing["structuredContent"]["outcome"], "timed_out");
    assert_eq!(server.tap().await.0, "sent");
    for (front, app) in [
        ("com.apple.Passwords", "hidden"),
        ("com.example.other", "com.example.other"),
    ] {
        let (came, ()) = tokio::join!(server.wait_event("app.changed", 20), async {
            server.until_waiting(1).await;
            server.phone.show(app_in_front(front));
        });
        let event = &came["structuredContent"]["event"];
        assert_eq!(
            (&event["app"], &event["place"]),
            (&json!(app), &json!("app"))
        );
        assert_eq!(event["after_input"], true);
        assert_eq!(came.to_string().contains(front), front == app, "{came}");
    }

    // For everybody else, an app that one agent logged in to is like a protected one.
    let since = server.store.read().unwrap().connections[&server.id].created;
    let agent = |id: &str| crate::cli::logins::Agent {
        id: id.into(),
        since,
    };
    for (by, app) in [("another", "hidden"), (&server.id, "com.example.shop")] {
        server.phone.show(app_in_front("com.example.other"));
        sleep(Duration::from_secs(1)).await;
        let dir = server.store.dir();
        crate::cli::logins::screens::close(dir, "com.example.shop", Some(&agent(by))).unwrap();
        let (came, ()) = tokio::join!(server.wait_event("app.changed", 20), async {
            server.until_waiting(1).await;
            server.phone.show(app_in_front("com.example.shop"));
        });
        assert_eq!(came["structuredContent"]["event"]["app"], app, "{came}");
        let still = server.wait_event("screen.changed", 1).await;
        let is_theirs = by == server.id;
        let outcome = if is_theirs { "timed_out" } else { "unknown" };
        assert_eq!(still["structuredContent"]["outcome"], outcome, "{by}");
    }
}

#[tokio::test]
async fn one_agent_can_only_wait_so_often_and_not_after_it_was_disconnected() {
    let server = start(Fake::default()).await;
    let wait = || server.wait_event("app.changed", 20);
    let (a, b, c, d, ()) = tokio::join!(wait(), wait(), wait(), wait(), async {
        server.until_waiting(4).await;
        assert_eq!(wait().await["isError"], true);
        server.store.update(|s| s.disconnect_all()).unwrap();
        // Before it has noticed that.
        server.feed.tell(crate::notices::Kind::AppChanged);
    });
    for answer in [a, b, c, d] {
        assert_eq!(answer["isError"], true, "{answer}");
        assert!(answer["structuredContent"].is_null());
    }
}

#[tokio::test]
async fn waiting_agents_leave_connections_for_the_others() {
    let server = start(Fake::default()).await;
    let agents: Vec<_> = (0..7)
        .map(|_| connect(&server.store, Rights::ALL, &server.site.resource()).1)
        .collect();
    let wait = |agent: &Tokens| {
        let asked = json!({ "event": "app.changed", "seconds": 45 });
        result(server.call_as(Some(&agent.access), "iphone_wait_event", asked))
    };
    let mut waiting = tokio::task::JoinSet::new();
    for agent in agents[..6].iter().flat_map(|agent| [agent; 4]) {
        waiting.spawn(wait(agent));
    }
    server.until_waiting(24).await;
    let refused = wait(&agents[6]).await;
    assert_eq!(refused["isError"], true, "{refused}");
    // Anything else still works.
    assert_eq!(
        server.outcome("iphone_open_app", open_app()).await.0,
        "sent"
    );
    waiting.shutdown().await;
    // Their places are free again.
    let again = async {
        loop {
            let asked = json!({ "event": "app.changed", "seconds": 1 });
            let call = server.call_as(Some(&agents[6].access), "iphone_wait_event", asked);
            if result(call).await["isError"] != true {
                return;
            }
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(Duration::from_secs(10), again).await.unwrap();
}

#[tokio::test]
async fn an_agent_that_may_not_see_only_hears_who_has_control() {
    let server = start(Fake::default()).await;
    let only_control = Rights {
        read: false,
        control: true,
    };
    let (_, tokens) = connect(&server.store, only_control, &server.site.resource());
    let wait = |event: Value| {
        let asked = json!({ "event": event, "seconds": 1 });
        server.call_as(Some(&tokens.access), "iphone_wait_event", asked)
    };
    for (event, outcome) in [
        ("control.returned", "already"),
        ("control.taken", "timed_out"),
        ("control.lost", "timed_out"),
        // Only hooks are told.
        ("invitation.used", "unknown"),
        ("invitation.reused", "unknown"),
    ] {
        let told = result(wait(event.into())).await;
        assert_eq!(told["structuredContent"]["outcome"], outcome, "{event}");
    }
    for event in ["app.changed".into(), "no.such.event".into(), Value::Null] {
        assert_eq!(wait(event).send().await.unwrap().status(), 403);
    }
}

#[tokio::test]
async fn a_server_that_stops_does_not_wait_for_those_who_wait() {
    let server = start(Fake::default()).await;
    let (answer, ()) = tokio::join!(server.wait_event("app.changed", 40), async {
        server.until_waiting(1).await;
        server.stop.cancel();
    });
    assert_eq!(answer["structuredContent"]["outcome"], "unknown");
    timeout(Duration::from_secs(5), server.done)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn the_page_of_the_last_server_gets_no_new_address() {
    let window = window().await;
    let Window {
        _view,
        _serving,
        store,
        ..
    } = window;
    let old = view::address(&store).unwrap();
    drop(_view);
    drop(_serving);
    let _next = handover::serve(&store).unwrap();
    let now = view::address(&store);
    assert!(now.is_err(), "old {old}, now {now:?}");
}

#[tokio::test]
async fn another_agents_picture_does_not_clear_a_change() {
    for pixels_only in [false, true] {
        let phone = Fake::default();
        phone.monitors_screen();
        let server = start(phone).await;
        let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
        let capture = server.look().await;
        if pixels_only {
            server.phone.redraw_without_notification();
        } else {
            server.phone.covers_app(keypad_tree());
        }
        let shot =
            result(server.call_as(Some(&other.access), "iphone_screenshot", json!({}))).await;
        assert_ne!(shot["isError"], true, "{shot}");
        let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture, "show": false });
        assert_eq!(
            server.outcome("iphone_tap", tap).await.0,
            "not_sent",
            "pixels_only={pixels_only}"
        );
        server.assert_untouched();
    }
}
