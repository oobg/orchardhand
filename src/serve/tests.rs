//! The whole server on a loopback address, which only tests can use, with a
//! fake iPhone behind it.

use std::sync::atomic::{AtomicBool, Ordering};

use axum::http::HeaderMap;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

use super::{
    access::{Caller, Need},
    desk::Order,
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
    address: SocketAddr,
    phone: Fake,
    stop: CancellationToken,
    done: tokio::task::JoinHandle<()>,
}

async fn start(phone: Fake) -> Server {
    start_with(phone, EveryoneOnTheTailnet, tailnet::allow).await
}

async fn start_with(phone: Fake, access: impl Access, allow: fn(IpAddr, IpAddr) -> bool) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let hosts = hosts(address, &[NAME.into()]).unwrap();
    let access: Arc<dyn Access> = Arc::new(access);
    let desk = Desk::open(phone.clone(), access.clone(), QUICK).unwrap();
    let stop = CancellationToken::new();
    let token = stop.clone();
    let listener = TailnetOnly { listener, allow };
    let done = tokio::spawn(connections::serve(
        listener,
        app(&hosts, desk, access),
        token,
    ));
    Server {
        address,
        phone,
        stop,
        done,
    }
}

fn http() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

impl Server {
    /// A tool call the way MCP 2026-07-28 sends it.
    fn call(&self, tool: &str, arguments: Value) -> reqwest::RequestBuilder {
        self.modern(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        )
        .header("Mcp-Name", tool)
    }

    fn modern(&self, method: &str, mut params: Value) -> reqwest::RequestBuilder {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        self.post(method, params)
            .header("MCP-Protocol-Version", "2026-07-28")
            .header("Mcp-Method", method)
    }

    fn post(&self, method: &str, params: Value) -> reqwest::RequestBuilder {
        http()
            .post(format!("http://{}{PATH}", self.address))
            .header("Accept", "application/json, text/event-stream")
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
    }

    async fn outcome(&self, tool: &str, arguments: Value) -> (String, bool) {
        let result = result(self.call(tool, arguments)).await;
        let outcome = result["structuredContent"]["outcome"].as_str();
        let outcome = outcome.unwrap_or_else(|| panic!("{result}")).to_owned();
        (outcome, result["isError"] == true)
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
    let found = result(server.modern("server/discover", json!({}))).await;
    assert!(found["instructions"].as_str().unwrap().contains("unknown"));
    assert_eq!(
        names(&result(server.modern("tools/list", json!({}))).await),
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
    let hello = result(server.post("initialize", hello)).await;
    assert_eq!(hello["protocolVersion"], "2025-06-18");
    let old = |method, params| {
        server
            .post(method, params)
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
    assert_eq!(server.phone.connections(), 0);
    assert!(server.phone.actions().is_empty());

    assert_eq!(status("Host", format!("{NAME}:{port}")).await, 200);
    assert_eq!(status("Origin", format!("http://{NAME}:{port}")).await, 200);
}

#[test]
fn extra_names_cannot_widen_the_host_check() {
    let address = SocketAddr::from(([100, 64, 0, 1], 7717));
    for bad in ["", "*", "http://a", "a:80", "a/b", "a b", "user@a"] {
        assert!(hosts(address, &[bad.into()]).is_err(), "{bad:?}");
    }
    assert_eq!(
        hosts(address, &["orchard".into()]).unwrap(),
        ["100.64.0.1:7717", "orchard:7717"]
    );
}

#[tokio::test]
async fn hangs_up_on_anyone_outside_the_tailnet() {
    // Loopback stands in for a LAN computer that reached the Tailscale address.
    let server = start_with(Fake::default(), EveryoneOnTheTailnet, |peer, _| {
        tailnet::in_range(peer)
    })
    .await;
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
    Caller("test".into())
}

#[tokio::test]
async fn an_agent_that_leaves_stops_waiting_work_but_not_started_work() {
    let phone = Fake::with(Trouble::Slow);
    let desk = open_desk(&phone, EveryoneOnTheTailnet);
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
async fn refuses_more_work_than_it_can_queue() {
    let phone = Fake::with(Trouble::Silence);
    let desk = open_desk(&phone, EveryoneOnTheTailnet);
    let mut waiting = Vec::new();
    for _ in 0..20 {
        let desk = desk.clone();
        waiting.push(tokio::spawn(async move {
            desk.submit(caller(), Order::Lock).await
        }));
    }
    sleep(Duration::from_millis(200)).await;
    let refused = waiting.iter().filter(|w| w.is_finished()).count();
    assert!((11..=12).contains(&refused), "{refused}");
    assert_eq!(phone.actions().len(), 1);
}

/// Stands in for the login and the pause that come later.
#[derive(Clone, Default)]
struct Strict {
    paused: Arc<AtomicBool>,
}

impl Access for Strict {
    fn identify(&self, headers: &HeaderMap) -> std::result::Result<Caller, StatusCode> {
        match headers.get("Authorization") {
            Some(token) if token == "Bearer good" => Ok(Caller("friend".into())),
            _ => Err(StatusCode::UNAUTHORIZED),
        }
    }

    fn permit(&self, caller: &Caller, need: Need) -> std::result::Result<(), String> {
        if need == Need::Act && self.paused.load(Ordering::SeqCst) {
            return Err(format!("paused for {}", caller.0));
        }
        Ok(())
    }
}

#[tokio::test]
async fn login_and_pause_have_a_place() {
    let access = Strict::default();
    let server = start_with(Fake::default(), access.clone(), tailnet::allow).await;
    let request = || server.call("iphone_lock", json!({}));
    let stranger = request().send().await.unwrap();
    assert_eq!(stranger.status(), 401);
    assert_eq!(server.phone.connections(), 0);

    access.paused.store(true, Ordering::SeqCst);
    let paused = result(request().header("Authorization", "Bearer good")).await;
    assert_eq!(paused["structuredContent"]["outcome"], "not_sent");
    assert_eq!(paused["structuredContent"]["detail"], "paused for friend");
    let status = server.call("iphone_status", json!({}));
    let status = result(status.header("Authorization", "Bearer good")).await;
    assert_ne!(status["isError"], true, "looking is a separate permission");
    assert!(server.phone.actions().is_empty());
}

#[tokio::test]
async fn pausing_also_stops_requests_that_already_wait() {
    let phone = Fake::with(Trouble::Slow);
    let access = Strict::default();
    let desk = open_desk(&phone, access.clone());
    let (started, waiting, ()) = tokio::join!(
        desk.submit(caller(), tap(0.0)),
        desk.submit(caller(), tap(1.0)),
        async {
            in_use(&phone).await;
            access.paused.store(true, Ordering::SeqCst);
        }
    );
    assert!(started.is_ok());
    assert!(matches!(waiting, Err(Error::Invalid(_))));
    assert_eq!(phone.actions(), ["tap 0 0"]);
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
