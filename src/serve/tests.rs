//! The whole server on a loopback address, which only tests can use, with a
//! fake iPhone behind it.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use url::Url;

use super::{
    access::{Access, Caller, Need},
    desk::Order,
    state::{ACCESS_TOKEN_LIFE, APPROVAL_LIFE, Tokens, temporary},
    *,
};
use crate::{
    fake::{Fake, SLOW, Trouble},
    phone::Point,
};

const NAME: &str = "orchard.example.ts.net";
const QUICK: Patience = Patience {
    connect: Duration::from_secs(1),
    order: Duration::from_secs(1),
};

struct Server {
    site: Site,
    address: SocketAddr,
    phone: Fake,
    store: Store,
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
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let sites = sites(address, &[NAME.into()], false).unwrap();
    let site = sites[0].clone();
    let store = temporary();
    let (id, tokens) = connect(&store, Rights::ALL, &site.resource());
    let desk = Desk::open(phone.clone(), Arc::new(store.clone()), QUICK).unwrap();
    let app = app(sites, desk, store.clone());
    let stop = CancellationToken::new();
    let listener = TailnetOnly { listener, allow };
    let done = tokio::spawn(connections::serve(listener, None, app, stop.clone()));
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

fn connect(store: &Store, rights: Rights, resource: &str) -> (String, Tokens) {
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
        let arguments = json!({ "x": 0.5, "y": 0.5 });
        let response = self.call_as(token, tool, arguments).send().await.unwrap();
        let challenge = response.headers().get("WWW-Authenticate");
        let challenge = challenge.map_or("", |c| c.to_str().unwrap()).to_owned();
        (response.status().as_u16(), challenge)
    }

    fn assert_untouched(&self) {
        assert_eq!(self.phone.connections(), 0);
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

const TOOLS: [&str; 7] = [
    "iphone_enter_text",
    "iphone_lock",
    "iphone_open_app",
    "iphone_screen_text",
    "iphone_screenshot",
    "iphone_status",
    "iphone_tap",
];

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
    let status = result(server.call("iphone_status", json!({}))).await;
    assert!(
        status["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("fake")
    );
    let text = result(server.call("iphone_screen_text", json!({}))).await;
    assert_eq!(
        text["content"][0]["text"],
        r#"0.500 0.250 Button "Pick an apple""#
    );
    assert!(server.phone.actions().is_empty(), "looking changes nothing");

    let sent = ("sent".to_owned(), false);
    for (tool, arguments) in [
        ("iphone_tap", json!({ "x": 0.5, "y": 0.25 })),
        ("iphone_open_app", json!({ "bundle_id": "com.example.app" })),
        ("iphone_enter_text", json!({ "text": "안녕" })),
        ("iphone_lock", json!({})),
    ] {
        assert_eq!(server.outcome(tool, arguments).await, sent, "{tool}");
    }
    assert_eq!(
        server.phone.actions(),
        ["tap 0.5 0.25", "open com.example.app", "type 안녕", "lock"]
    );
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
    let tap = json!({ "name": "iphone_tap", "arguments": { "x": 0, "y": 1 } });
    let tap = result(old("tools/call", tap)).await;
    assert_eq!(tap["structuredContent"]["outcome"], "sent");
    assert_eq!(server.phone.actions(), ["tap 0 1"]);
}

#[tokio::test]
async fn only_accepts_its_own_host_and_origin() {
    let server = start(Fake::default()).await;
    let port = server.address.port();
    let tap = || server.call("iphone_tap", json!({ "x": 0.5, "y": 0.5 }));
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
    assert_eq!(server.phone.connections(), 0);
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
    for (trouble, outcome, actions) in [
        (Trouble::Unreachable, "not_sent", 0),
        (Trouble::BeforeAction, "not_sent", 0),
        (Trouble::AfterAction, "unknown", 1),
        (Trouble::Silence, "unknown", 1),
    ] {
        let server = start(Fake::with(trouble)).await;
        let got = server
            .outcome("iphone_tap", json!({ "x": 0.5, "y": 0.5 }))
            .await;
        assert_eq!(got, (outcome.to_owned(), true), "{trouble:?}");
        // Time for a retry that must not come.
        sleep(Duration::from_millis(200)).await;
        assert_eq!(server.phone.actions().len(), actions, "{trouble:?}");
        assert_eq!(server.phone.connections(), 1, "{trouble:?}");
    }
}

#[tokio::test]
async fn a_point_off_the_screen_is_not_sent() {
    let server = start(Fake::default()).await;
    let got = server
        .outcome("iphone_tap", json!({ "x": 200, "y": 300 }))
        .await;
    assert_eq!(got, ("not_sent".to_owned(), true));
    assert_eq!(server.phone.connections(), 0);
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
    assert_eq!(server.phone.connections(), 0);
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

    fn record(&self, _: &Caller, _: &str, _: &str) {}
}

fn open_desk(phone: &Fake, access: impl Access) -> Desk {
    Desk::open(phone.clone(), Arc::new(access), Patience::default()).unwrap()
}

/// Waits until a request reaches the iPhone. With [`Trouble::Slow`] its action
/// then takes [`SLOW`].
async fn in_use(phone: &Fake) {
    while phone.connections() == 0 {
        sleep(Duration::from_millis(5)).await;
    }
}

fn tap(x: f64) -> Order {
    Order::Tap(Point::new(x, 0.0).unwrap())
}

fn caller() -> Caller {
    Caller {
        connection: "test".into(),
        app: "Test".into(),
    }
}

#[tokio::test]
async fn an_agent_that_leaves_stops_waiting_work_but_not_started_work() {
    let phone = Fake::with(Trouble::Slow);
    let desk = open_desk(&phone, Switch::default());
    let submit = |x| {
        let desk = desk.clone();
        tokio::spawn(async move { desk.submit(caller(), tap(x)).await })
    };
    let started = submit(0.0);
    in_use(&phone).await;
    let waiting = submit(1.0);
    sleep(SLOW / 3).await;
    started.abort();
    waiting.abort();
    // Handled after both, so nothing is still on its way.
    desk.submit(caller(), Order::Lock).await.unwrap();
    assert_eq!(phone.actions(), ["tap 0 0", "lock"]);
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
    let tap = server.raw("iphone_tap", json!({ "x": 0, "y": 0 }));
    let open = server.raw("iphone_open_app", json!({ "bundle_id": "com.example.app" }));
    let started = server.send(&tap).await;
    in_use(&server.phone).await;
    let waiting = server.send(&open).await;
    sleep(SLOW / 3).await;
    drop((started, waiting));
    sleep(SLOW).await;
    // Handled after both, so nothing is still on its way.
    server.outcome("iphone_lock", json!({})).await;
    assert_eq!(server.phone.actions(), ["tap 0 0", "lock"]);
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
    let begin = std::time::Instant::now();
    assert_eq!(server.outcome("iphone_lock", json!({})).await.0, "sent");
    assert!(begin.elapsed() < Duration::from_secs(3));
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
    let tap = server.raw("iphone_tap", json!({ "x": 0, "y": 0 }));
    let ends = async |part: &[u8]| {
        let mut answer = String::new();
        let mut stream = server.send(part).await;
        let read = stream.read_to_string(&mut answer);
        let _ = timeout(Duration::from_secs(10), read).await.unwrap();
        answer
    };
    let (silent, headers, body) = tokio::join!(
        ends(b""),
        ends(&tap[..30]),
        ends(&tap[..tap.len() - 1]) // all but the end of the body
    );
    assert!(silent.is_empty(), "{silent}");
    assert!(headers.is_empty(), "{headers}");
    assert!(body.starts_with("HTTP/1.1 408"), "{body}");
    assert_eq!(server.phone.connections(), 0);
}

#[tokio::test]
async fn one_agent_cannot_fill_the_queue() {
    let phone = Fake::with(Trouble::Slow);
    let desk = open_desk(&phone, Switch::default());
    let submit = |connection: &str| {
        let caller = Caller {
            connection: connection.into(),
            app: "Test".into(),
        };
        let desk = desk.clone();
        tokio::spawn(async move { desk.submit(caller, Order::Lock).await })
    };
    let busy: Vec<_> = (0..10).map(|_| submit("busy")).collect();
    in_use(&phone).await;
    let other = submit("other");
    let mut refused = 0;
    for waiting in busy {
        refused += usize::from(waiting.await.unwrap().is_err());
    }
    assert_eq!(refused, 6);
    other.await.unwrap().unwrap();
    // Its places are free again.
    submit("busy").await.unwrap().unwrap();
}

#[tokio::test]
async fn finishes_open_requests_before_it_stops() {
    let server = start(Fake::with(Trouble::Slow)).await;
    let lock = tokio::spawn(server.call("iphone_lock", json!({})).send());
    in_use(&server.phone).await;
    server.stop.cancel();
    let body = lock.await.unwrap().unwrap().text().await.unwrap();
    assert!(body.contains(r#""outcome":"sent""#), "{body}");
    server.done.await.unwrap();
    assert!(TcpStream::connect(server.address).await.is_err());
}

#[tokio::test]
async fn pausing_stops_waiting_and_running_requests() {
    let phone = Fake::with(Trouble::Silence);
    let access = Switch::default();
    let desk = open_desk(&phone, access.clone());
    let begin = std::time::Instant::now();
    let (running, waiting, ()) = tokio::join!(
        desk.submit(caller(), tap(0.0)),
        desk.submit(caller(), tap(1.0)),
        async {
            while phone.actions().is_empty() {
                sleep(Duration::from_millis(5)).await;
            }
            access.paused.store(true, Ordering::SeqCst);
        }
    );
    assert!(
        begin.elapsed() < Duration::from_secs(5),
        "waited for the iPhone"
    );
    assert!(matches!(running, Err(Error::Uncertain(_))), "{running:?}");
    assert!(matches!(waiting, Err(Error::Invalid(_))), "{waiting:?}");
    assert_eq!(phone.actions(), ["tap 0 0"]);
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
    result(server.call_as(Some(access), "iphone_lock", json!({}))).await;

    let refresh = [
        ("grant_type", "refresh_token"),
        ("client_id", client.as_str()),
        ("refresh_token", tokens["refresh_token"].as_str().unwrap()),
    ];
    let (status, next) = server.token(&refresh).await;
    assert_eq!(status, 200, "{next}");
    assert_eq!(server.refusal(Some(access), "iphone_tap").await.0, 401);
    let access = next["access_token"].as_str().unwrap();
    result(server.call_as(Some(access), "iphone_lock", json!({}))).await;
    assert_eq!(server.phone.actions(), ["lock", "lock"]);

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
    let twice = server.call("iphone_lock", json!({}));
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

    let before = server.phone.connections();
    server.store.wait(ACCESS_TOKEN_LIFE);
    let access = Some(&*server.tokens.access);
    assert_eq!(server.refusal(access, "iphone_tap").await.0, 401);
    assert_eq!(server.phone.connections(), before);
    assert!(server.phone.actions().is_empty());
}

#[tokio::test]
async fn seeing_and_controlling_are_separate_permissions() {
    let server = start(Fake::default()).await;
    let looks = ["iphone_status", "iphone_screenshot", "iphone_screen_text"];
    let acts = [
        "iphone_tap",
        "iphone_open_app",
        "iphone_lock",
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
}

#[tokio::test]
async fn pausing_refuses_everything_even_after_a_restart() {
    let server = start(Fake::default()).await;
    server.store.update(|s| s.paused = true).unwrap();
    let tap = json!({ "x": 0.5, "y": 0.5 });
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
    assert_eq!(server.outcome("iphone_lock", json!({})).await.0, "sent");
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
        let call = result(server.call("iphone_lock", json!({})));
        let (result, ()) = tokio::join!(call, stop);
        assert_eq!(result["structuredContent"]["outcome"], "unknown");
        let detail = result["structuredContent"]["detail"].as_str().unwrap();
        let why = if disconnect { "disconnected" } else { "paused" };
        assert!(detail.contains(why), "{detail}");
        assert_eq!(server.phone.actions(), ["lock"]);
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

#[tokio::test]
async fn protected_apps_can_be_neither_seen_nor_used() {
    let server = start(Fake::default()).await;
    let blocked = async || {
        for tool in ["iphone_screenshot", "iphone_screen_text"] {
            let look = result(server.call(tool, json!({}))).await;
            assert_eq!(look["isError"], true, "{tool}");
            assert_eq!(look["content"].as_array().unwrap().len(), 1);
            let text = look["content"][0]["text"].as_str().unwrap();
            assert!(text.contains("blocked"), "{text}");
        }
        for (tool, arguments) in [
            ("iphone_tap", json!({ "x": 0.5, "y": 0.5 })),
            (
                "iphone_open_app",
                json!({ "bundle_id": "com.example.other" }),
            ),
            ("iphone_enter_text", json!({ "text": "x" })),
            ("iphone_lock", json!({})),
        ] {
            let got = server.outcome(tool, arguments).await;
            assert_eq!(got, ("not_sent".to_owned(), true), "{tool}");
        }
        assert!(server.phone.actions().is_empty());
    };
    server.phone.show(Some("COM.apple.passwords"));
    blocked().await;
    // Nobody can tell which app is in front.
    server.phone.show(None);
    blocked().await;

    server.phone.show(Some("com.example.orchard"));
    let open = json!({ "bundle_id": "com.apple.Passwords" });
    assert_eq!(server.outcome("iphone_open_app", open).await.0, "not_sent");
    assert!(server.phone.actions().is_empty());
    // Neither with anything added to its name.
    for almost in ["com.apple.Passwords ", "com.apple.Passwords\0", "", "x"] {
        let open = json!({ "bundle_id": almost });
        assert_eq!(server.outcome("iphone_open_app", open).await.0, "not_sent");
    }
    assert!(server.phone.actions().is_empty());
    // It came to the front while the picture was taken.
    server.phone.show_during_look("com.apple.Passwords");
    let look = result(server.call("iphone_screenshot", json!({}))).await;
    assert_eq!(look["isError"], true);
    assert_eq!(look["content"][0]["type"], "text");
}

#[tokio::test]
async fn protecting_an_app_stops_what_runs_in_it() {
    let open = json!({ "bundle_id": "com.example.bank" });
    for (tool, arguments, app) in [
        ("iphone_lock", json!({}), "com.example.orchard"),
        ("iphone_open_app", open, "com.example.bank"),
    ] {
        let server = start(Fake::with(Trouble::Silence)).await;
        let protect = async {
            while server.phone.actions().is_empty() {
                sleep(Duration::from_millis(5)).await;
            }
            let protect = |s: &mut state::State| s.protected.insert(app.into());
            server.store.update(protect).unwrap();
        };
        let begin = std::time::Instant::now();
        let (result, ()) = tokio::join!(result(server.call(tool, arguments)), protect);
        assert!(begin.elapsed() < QUICK.order, "waited for the iPhone");
        assert_eq!(result["structuredContent"]["outcome"], "unknown");
        let detail = result["structuredContent"]["detail"].as_str().unwrap();
        assert!(detail.contains("protects"), "{detail}");
    }
}

#[tokio::test]
async fn a_failed_look_does_not_say_what_was_on_the_screen() {
    let server = start(Fake::with(Trouble::Look)).await;
    let look = async || {
        let look = result(server.call("iphone_screen_text", json!({}))).await;
        assert_eq!(look["isError"], true);
        look["content"][0]["text"].as_str().unwrap().to_owned()
    };
    assert!(look().await.contains("did not show its screen"));
    server.phone.show_during_look("com.apple.Passwords");
    assert!(look().await.contains("blocked"));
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
        ("iphone_enter_text", json!({ "text": "hunter2" })),
        ("iphone_tap", json!({ "x": 0.123, "y": 0.456 })),
        ("iphone_screen_text", json!({})),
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
            ("iphone_enter_text", "sent"),
            ("iphone_tap", "sent"),
            ("iphone_screen_text", "ok"),
            ("iphone_tap", "no_permission"),
        ]
    );
    assert!(entries[..4].iter().all(|e| e.app == "Agent" && e.time > 0));
    let read = |name| std::fs::read_to_string(server.store.dir().join(name)).unwrap();
    let log = ["logins.jsonl", "actions.jsonl", "activity.jsonl"].map(read);
    let log = log.concat();
    let secret = access.split('.').nth(1).unwrap();
    for hidden in ["hunter2", "0.123", "0.456", "apple", secret, &code] {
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
    let sites = sites(address, &[NAME.into()], true).unwrap();
    let site = sites[0].clone();
    let desk = Desk::open(Fake::default(), Arc::new(store.clone()), QUICK).unwrap();
    let allow = tailnet::allow;
    let stop = CancellationToken::new();
    let listener = TailnetOnly { listener, allow };
    let app = app(sites, desk, store);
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
    let listener = TailnetOnly { listener, allow };
    let stop = CancellationToken::new();
    let _stop = stop.clone().drop_guard();
    tokio::spawn(connections::serve(listener, Some(config), app, stop));
    let request = client.post(site.resource()).bearer_auth("secret").send();
    assert!(request.await.is_err());
    assert!(!got.load(Ordering::SeqCst));
}
