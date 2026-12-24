//! The whole server on a loopback address, which only tests can use, with a
//! fake iPhone behind it.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};
use url::Url;

use super::{
    access::{Access, Caller, Need},
    desk::{Answer, Order},
    state::{ACCESS_TOKEN_LIFE, PAIRING_CODE_LIFE, Tokens, temporary},
    *,
};
use crate::{
    control::{Front, Outcome, Press, keys::Layout},
    fake::{Fake, SLOW, Trouble},
    phone::Point,
};

const NAME: &str = "orchard.example.ts.net";
const APP: &str = "com.example.orchard";
const VAULT: &str = "com.apple.Passwords";

fn quick() -> Limits {
    Limits {
        queue: Duration::from_secs(1),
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
    /// A connection with all permissions.
    id: String,
    tokens: Tokens,
    stop: CancellationToken,
    done: tokio::task::JoinHandle<Result<()>>,
}

async fn start(phone: Fake) -> Server {
    start_with(phone, tailnet::allow).await
}

async fn start_with(phone: Fake, allow: fn(IpAddr, IpAddr) -> bool) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let sites = sites(address, &[NAME.into()], false).unwrap();
    let site = sites[0].clone();
    let store = temporary();
    let (id, tokens) = connect(&store, Rights::ALL, &site.resource());
    let desk = desk_for(&phone, store.clone());
    let app = app(sites, desk, store.clone());
    let stop = CancellationToken::new();
    let done = tokio::spawn(serve(TailnetOnly { listener, allow }, app, stop.clone()));
    Server {
        site,
        address,
        phone,
        store,
        id,
        tokens,
        stop,
        done,
    }
}

fn desk_for(phone: &Fake, access: impl Access) -> Desk {
    let phone = phone.clone();
    Desk::open(move || phone.clone(), Arc::new(access), quick()).unwrap()
}

fn connect(store: &Store, rights: Rights, resource: &str) -> (String, Tokens) {
    let (now, resource) = (store.now(), resource.to_owned());
    store
        .update(|s| s.connect(now, "Test".into(), "test".into(), rights, resource))
        .unwrap()
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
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
    let message = body
        .lines()
        .map(|line| line.strip_prefix("data:").unwrap_or(line).trim())
        .find(|line| line.starts_with('{'))
        .unwrap_or_else(|| panic!("no message in {body:?}"));
    let mut message: Value = serde_json::from_str(message).unwrap();
    assert!(message["error"].is_null(), "{message}");
    message["result"].take()
}

const TOOLS: [&str; 6] = [
    "iphone_enter_text",
    "iphone_open_app",
    "iphone_screenshot",
    "iphone_scroll",
    "iphone_status",
    "iphone_tap",
];

/// Arguments for opening an app, which needs no screenshot.
fn open_app() -> Value {
    json!({ "bundle_id": APP })
}

fn names(list: &Value) -> Vec<&str> {
    let tools = list["tools"].as_array().unwrap();
    let mut names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    names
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
        (
            "iphone_open_app",
            json!({ "bundle_id": "com.example.other" }),
        ),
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
        assert!(sites(address, &[bad.into()], false).is_err(), "{bad:?}");
    }
    let names = ["Orchard".to_owned()];
    let site = |s: &str| Site(s.into());
    assert_eq!(
        sites(address, &names, false).unwrap(),
        [site("http://100.64.0.1:7717"), site("http://orchard:7717")]
    );
    assert_eq!(
        sites(address, &names, true).unwrap(),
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
        let connection = tokio::net::TcpStream::connect((ip, server.address.port()));
        let connection = tokio::time::timeout(Duration::from_secs(3), connection).await;
        assert!(!matches!(connection, Ok(Ok(_))), "a LAN address answered");
    }
}

#[tokio::test]
async fn says_whether_an_action_was_sent_and_never_repeats_it() {
    let taps = async |trouble, outcome: &str, touched: bool| {
        let server = start(Fake::with(trouble)).await;
        assert_eq!(server.tap().await, (outcome.to_owned(), true));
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
    // Without a picture in between, one capture is enough for a keypad.
    server.phone.show(app_in_front(APP));
    for _ in 0..3 {
        let tap = json!({ "x": 0.5, "y": 0.5, "capture": new, "show": false });
        assert_eq!(server.outcome("iphone_tap", tap).await.0, "sent");
    }
    assert_eq!(server.phone.actions().len(), 6);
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

/// No accounts, only a switch.
#[derive(Clone, Default)]
struct Switch {
    paused: Arc<AtomicBool>,
}

impl Access for Switch {
    fn permit(&self, _: &Caller, _: Need) -> std::result::Result<(), String> {
        if self.paused.load(Ordering::SeqCst) {
            return Err("paused".into());
        }
        Ok(())
    }

    fn is_protected(&self, _: &str) -> std::result::Result<bool, String> {
        Ok(false)
    }

    fn trusts_captures(&self) -> std::result::Result<bool, String> {
        Ok(false)
    }

    fn record(&self, _: &Caller, _: &str, _: &str) {}
}

/// Waits until the iPhone received something. With [`Trouble::Slow`] it is then
/// busy for [`SLOW`].
async fn in_use(phone: &Fake) {
    while phone.actions().is_empty() {
        sleep(Duration::from_millis(5)).await;
    }
}

fn open(bundle_id: &str) -> Order {
    Order::Open {
        bundle_id: bundle_id.into(),
        capture: None,
    }
}

fn caller() -> Caller {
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
    desk.submit(caller(), open("com.example.third")).await;
    assert_eq!(
        phone.actions(),
        ["open com.example.first", "open com.example.third"]
    );
}

#[tokio::test]
async fn refuses_more_work_than_it_can_queue() {
    let phone = Fake::with(Trouble::Silence);
    let desk = desk_for(&phone, Switch::default());
    let first = tokio::spawn({
        let desk = desk.clone();
        async move { desk.submit(caller(), open(APP)).await }
    });
    in_use(&phone).await;
    let mut waiting = Vec::new();
    for _ in 0..20 {
        let desk = desk.clone();
        waiting.push(tokio::spawn(async move {
            desk.submit(caller(), open(APP)).await
        }));
    }
    sleep(Duration::from_millis(200)).await;
    let refused = waiting.iter().filter(|w| w.is_finished()).count();
    assert_eq!(refused, 12);
    assert!(!first.is_finished());
    assert_eq!(phone.actions().len(), 1);
}

#[tokio::test]
async fn finishes_open_requests_before_it_stops() {
    let server = start(Fake::with(Trouble::Slow)).await;
    let open = tokio::spawn(server.call("iphone_open_app", open_app()).send());
    in_use(&server.phone).await;
    server.stop.cancel();
    let body = open.await.unwrap().unwrap().text().await.unwrap();
    assert!(body.contains(r#""outcome":"sent""#), "{body}");
    server.done.await.unwrap().unwrap();
    assert!(
        tokio::net::TcpStream::connect(server.address)
            .await
            .is_err()
    );
}

/// The two ways to hold something down for long.
async fn long_input(desk: &Desk, typing: bool) -> Order {
    let capture = look(desk).await;
    if typing {
        Order::Type {
            text: "long text ".repeat(20),
            keyboard: Layout::English,
            capture,
        }
    } else {
        Order::Tap {
            at: Point::new(0.5, 0.5).unwrap(),
            press: Press::Long(Duration::from_secs(8)),
            capture,
            show: true,
        }
    }
}

#[tokio::test]
async fn pausing_lets_go_of_what_is_held_down() {
    let pause = async |typing: bool| {
        let phone = Fake::default();
        let access = Switch::default();
        let desk = desk_for(&phone, access.clone());
        let order = long_input(&desk, typing).await;
        let (running, waiting, ()) = tokio::join!(
            desk.submit(caller(), order),
            desk.submit(caller(), open(APP)),
            async {
                in_use(&phone).await;
                access.paused.store(true, Ordering::SeqCst);
            }
        );
        assert_eq!(outcome(&running), Outcome::Unknown);
        assert_eq!(outcome(&waiting), Outcome::NotSent);
        sleep(Duration::from_millis(500)).await;
        assert!(!phone.is_held(), "typing: {typing}");
        let actions = phone.actions();
        sleep(Duration::from_millis(500)).await;
        assert_eq!(phone.actions(), actions, "nothing comes later");
        // The next input needs a new look, by the control module's rule too.
        access.paused.store(false, Ordering::SeqCst);
        let blind = desk.submit(caller(), open(APP)).await;
        assert_eq!(outcome(&blind), Outcome::NotSent, "{blind:?}");
        look(&desk).await;
        let seen = desk.submit(caller(), open(APP)).await;
        assert_eq!(outcome(&seen), Outcome::Sent, "{seen:?}");
    };
    tokio::join!(pause(false), pause(true));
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
                desk.close().await;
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

#[tokio::test]
async fn an_app_can_only_be_named_by_its_id() {
    let phone = Fake::default();
    let desk = desk_for(&phone, Switch::default());
    for name in ["Passwords", "", "com.example.a b", "com.example/은행"] {
        let answer = desk.submit(caller(), open(name)).await;
        assert_eq!(outcome(&answer), Outcome::NotSent, "{name}");
    }
    assert!(phone.actions().is_empty());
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

    /// Opens the approval page and returns its secret name.
    async fn page(&self, client: &str, changes: &[(&str, Option<&str>)]) -> String {
        let response = self.authorize(client, changes).send().await.unwrap();
        assert_eq!(response.status(), 200);
        let page = response.text().await.unwrap();
        let id = page.split("name=\"page\" value=\"").nth(1).unwrap();
        id.split('"').next().unwrap().to_owned()
    }

    async fn decide(&self, fields: &[(&str, &str)]) -> reqwest::Response {
        let request = http().post(self.url("/authorize")).form(fields);
        request.header("Origin", &self.site.0).send().await.unwrap()
    }

    fn code(&self) -> String {
        let now = self.store.now();
        self.store.update(|s| s.new_code(now)).unwrap().unwrap()
    }

    /// The whole approval: returns the authorization code.
    async fn approve(&self, client: &str) -> String {
        let page = self.page(client, &[]).await;
        let fields = [
            ("page", page.as_str()),
            ("code", &self.code()),
            ("read", "on"),
            ("control", "on"),
            ("action", "allow"),
        ];
        let back = returned(&self.decide(&fields).await);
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
async fn approval_needs_the_code_from_this_computer() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    let page = server.page(&client, &[]).await;
    let try_code = async |code: &str| {
        let fields = [
            ("page", page.as_str()),
            ("code", code),
            ("read", "on"),
            ("action", "allow"),
        ];
        let response = server.decide(&fields).await;
        assert_eq!(response.status(), 200, "let in with {code:?}");
        response.text().await.unwrap()
    };
    assert!(try_code("123456").await.contains("no valid code"));
    let old = server.code();
    server.store.wait(PAIRING_CODE_LIFE);
    assert!(try_code(&old).await.contains("no valid code"));
    let code = server.code();
    for _ in 0..3 {
        let page = try_code("wrong").await;
        assert!(page.contains("is wrong"));
        // What the owner chose stays chosen.
        assert!(page.contains("name=\"read\" checked") && page.contains("name=\"control\">"));
    }
    assert!(try_code(&code).await.contains("Too many wrong codes"));
    // Registering again does not help.
    let page = server.page(&server.register("Again").await, &[]).await;
    let fields = [
        ("page", &*page),
        ("code", &code),
        ("read", "on"),
        ("action", "allow"),
    ];
    let text = server.decide(&fields).await.text().await.unwrap();
    assert!(text.contains("Too many wrong codes"));

    let gone = server
        .decide(&[("page", "guess"), ("action", "allow")])
        .await;
    assert_eq!(gone.status(), 400);
    assert_eq!(server.store.read().unwrap().connections.len(), 1);
}

#[tokio::test]
async fn the_owner_can_deny_and_a_page_works_once() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    let page = server.page(&client, &[]).await;
    let deny = [("page", page.as_str()), ("action", "deny")];
    let back = returned(&server.decide(&deny).await);
    assert_eq!(back["error"], "access_denied");
    assert_eq!(server.decide(&deny).await.status(), 400);
    let page = server.page(&client, &[]).await;
    server.store.wait(601);
    let late = server.decide(&[("page", &page), ("action", "deny")]).await;
    assert_eq!(late.status(), 400);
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
        "See the screen",
        "Control it",
    ] {
        assert!(page.contains(shown), "{shown}");
    }
    let read_only = [("scope", Some("iphone.read"))];
    let page = server.authorize(&client, &read_only).send().await.unwrap();
    assert!(!page.text().await.unwrap().contains("Control it"));
}

#[tokio::test]
async fn an_agent_gets_only_what_was_asked_and_chosen() {
    let server = start(Fake::default()).await;
    let client = server.register("Agent").await;
    let page = server
        .page(&client, &[("scope", Some("iphone.read"))])
        .await;
    let fields = [
        ("page", page.as_str()),
        ("code", &server.code()),
        ("read", "on"),
        ("control", "on"), // was not on the page
        ("action", "allow"),
    ];
    let code = returned(&server.decide(&fields).await)["code"].clone();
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

// --- Tokens, permissions, pausing, protected apps ----------------------------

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
    let looks = ["iphone_status", "iphone_screenshot"];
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
async fn pausing_refuses_everything_even_after_a_restart() {
    let server = start(Fake::default()).await;
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": server.look().await });
    server.store.update(|s| s.paused = true).unwrap();
    let paused = ("not_sent".to_owned(), true);
    assert_eq!(server.outcome("iphone_tap", tap).await, paused);
    let look = result(server.call("iphone_screenshot", json!({}))).await;
    assert_eq!(look["isError"], true);
    assert!(
        Store::open(server.store.dir())
            .unwrap()
            .read()
            .unwrap()
            .paused
    );
    server.assert_untouched();
    server.store.update(|s| s.paused = false).unwrap();
    assert_eq!(
        server.outcome("iphone_open_app", open_app()).await.0,
        "sent"
    );
}

#[tokio::test]
async fn pausing_or_disconnecting_stops_a_running_action() {
    for disconnect in [false, true] {
        let server = start(Fake::with(Trouble::Silence)).await;
        let stop = async {
            while server.phone.actions().is_empty() {
                sleep(Duration::from_millis(5)).await;
            }
            let change = |s: &mut state::State| {
                if disconnect {
                    s.connections.clear();
                } else {
                    s.paused = true;
                }
            };
            server.store.update(change).unwrap();
        };
        let call = result(server.call("iphone_open_app", open_app()));
        let (result, ()) = tokio::join!(call, stop);
        assert_eq!(result["structuredContent"]["outcome"], "unknown");
        let detail = result["structuredContent"]["detail"].as_str().unwrap();
        let why = if disconnect { "disconnected" } else { "paused" };
        assert!(detail.contains(why), "{detail}");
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
    let look = result(server.call("iphone_screenshot", json!({}))).await;
    assert_eq!(look["isError"], true);
    assert_eq!(look["content"].as_array().unwrap().len(), 1);
    let text = look["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("blocked"), "{text}");
    for (tool, mut arguments) in [
        ("iphone_tap", json!({ "x": 0.5, "y": 0.5 })),
        ("iphone_scroll", json!({ "direction": "up" })),
        (
            "iphone_open_app",
            json!({ "bundle_id": "com.example.other" }),
        ),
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

    server.phone.show(app_in_front(APP));
    let open = json!({ "bundle_id": VAULT });
    assert_eq!(server.outcome("iphone_open_app", open).await.0, "not_sent");
    server.assert_untouched();
    // It came to the front while the picture was taken.
    server.phone.show_during_look(app_in_front(VAULT));
    let look = result(server.call("iphone_screenshot", json!({}))).await;
    assert_eq!(look["isError"], true);
    assert_eq!(look["content"][0]["type"], "text");
}

#[tokio::test]
async fn a_tap_that_leads_to_a_protected_app_shows_no_picture() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    server.phone.show_during_look(app_in_front(VAULT));
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    let tap = result(server.call("iphone_tap", tap)).await;
    assert_eq!(tap["structuredContent"]["outcome"], "sent");
    assert_eq!(tap["content"].as_array().unwrap().len(), 1, "{tap}");
    assert!(!tap.to_string().contains(VAULT));
    assert_blocked(&server, capture + 1).await;
}

#[tokio::test]
async fn only_the_owner_can_allow_inputs_that_rely_on_a_capture() {
    let server = start(Fake::default()).await;
    server.phone.show(Front::Hidden);
    assert_blocked(&server, 1).await;

    server.store.update(|s| s.trust_captures = true).unwrap();
    let status = result(server.call("iphone_status", json!({}))).await;
    let status = status["content"][0]["text"].as_str().unwrap();
    assert!(status.contains("rely on a capture alone"), "{status}");
    // Not without a capture, and each capture is good for one input.
    let open = result(server.call("iphone_open_app", open_app())).await;
    assert_eq!(open["structuredContent"]["outcome"], "not_sent");
    assert_eq!(server.tap().await.0, "sent");
    let capture = server.look().await;
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture, "show": false });
    assert_eq!(server.outcome("iphone_tap", tap.clone()).await.0, "sent");
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "not_sent");
    let open = json!({ "bundle_id": APP, "capture": server.look().await });
    assert_eq!(server.outcome("iphone_open_app", open).await.0, "sent");
    // A protected app is refused where it has a name, and a locked iPhone always.
    let open = json!({ "bundle_id": VAULT, "capture": server.look().await });
    assert_eq!(server.outcome("iphone_open_app", open).await.0, "not_sent");
    let capture = server.look().await;
    server.phone.show(Front::Locked);
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "not_sent");
    server.phone.show(Front::Unclear("two apps".into()));
    assert_blocked(&server, capture).await;
    server.phone.show(Front::Hidden);

    // Being allowed to control is not enough.
    let control = Rights {
        read: false,
        control: true,
    };
    let (_, tokens) = connect(&server.store, control, &server.site.resource());
    let open = json!({ "bundle_id": APP, "capture": server.look().await });
    let open = result(server.call_as(Some(&tokens.access), "iphone_open_app", open)).await;
    assert_eq!(open["structuredContent"]["outcome"], "not_sent");

    let entries = journal::read(&server.store, 100).unwrap();
    let marked = |e: &&journal::Entry| e.result == "sent (app not checked)";
    assert_eq!(entries.iter().filter(marked).count(), 3);

    let capture = server.look().await;
    server.store.update(|s| s.trust_captures = false).unwrap();
    assert_blocked(&server, capture).await;
}

#[tokio::test]
async fn taking_the_permission_back_stops_a_running_input() {
    let server = start(Fake::with(Trouble::Silence)).await;
    server.phone.show(Front::Hidden);
    server.store.update(|s| s.trust_captures = true).unwrap();
    let open = json!({ "bundle_id": APP, "capture": server.look().await });
    let (open, ()) = tokio::join!(result(server.call("iphone_open_app", open)), async {
        in_use(&server.phone).await;
        server.store.update(|s| s.trust_captures = false).unwrap();
    });
    assert_eq!(open["structuredContent"]["outcome"], "unknown");
    let why = open["structuredContent"]["detail"].as_str().unwrap();
    assert!(why.contains("blocked"), "{why}");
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
    let log = std::fs::read_to_string(server.store.dir().join("activity.jsonl")).unwrap();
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
    let config = tls::load(&cert, &key).unwrap();
    assert!(tls::load(&key, &cert).is_err());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let sites = sites(address, &[NAME.into()], true).unwrap();
    let site = sites[0].clone();
    let desk = desk_for(&Fake::default(), store.clone());
    let allow = tailnet::allow;
    let stop = CancellationToken::new();
    let https = tls::Https::new(TailnetOnly { listener, allow }, config);
    let done = tokio::spawn(serve(https, app(sites, desk, store), stop.clone()));

    // Someone who never finishes the handshake holds up nobody.
    let _silent = tokio::net::TcpStream::connect(address).await.unwrap();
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
    done.await.unwrap().unwrap();
}
