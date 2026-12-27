//! A separate process sends one real stateless MCP call over loopback. Its
//! only input is a synthetic request on a private pipe, never argv or logs.
use super::*;
use crate::control::{
    Connect, Link,
    iphone::synthetic::{CALC, OTHER, Phone, SECRET, StopFault},
};
use crate::notices::{Kind, Side};
use sha2::{Digest, Sha256};
use std::process::Stdio;
use tokio::process::{Child, Command};
use tokio_util::task::AbortOnDropHandle;

fn fingerprint(event: &Value) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(event).unwrap()))
}

#[tokio::test]
#[ignore = "only invoked through the private child pipe"]
async fn agent() {
    if std::env::var_os("OHAND_RECEIPT_CHILD").is_none() {
        return;
    }
    let (url, token, body): (String, String, Value) =
        serde_json::from_reader(std::io::stdin().lock()).unwrap();
    let url = Url::parse(&url).unwrap();
    assert_eq!(url.scheme(), "http");
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    assert_eq!(url.path(), PATH);
    assert_eq!(body["params"]["name"], "iphone_wait_event");
    let reply = http()
        .post(url)
        .bearer_auth(token)
        .header("Accept", "application/json, text/event-stream")
        .header("Mcp-Name", "iphone_wait_event")
        .header("Mcp-Method", "tools/call")
        .header("MCP-Protocol-Version", "2026-07-28")
        .json(&body)
        .send()
        .await
        .unwrap();
    let code = reply.status().as_u16();
    if code == 401 || code == 403 {
        println!("RECEIPT {code}");
        return;
    }
    assert_eq!(code, 200);
    let text = reply.text().await.unwrap();
    assert!(!text.contains(SECRET) && !text.contains(OTHER));
    assert!(!text.contains("image/png") && !text.contains("image/jpeg"));
    let messages: Vec<Value> = text.lines().filter_map(rpc_message).collect();
    assert_eq!(messages.len(), 1);
    let response = &messages[0];
    assert_eq!(response["id"], body["id"]);
    let result = &response["result"];
    assert_eq!(images(result), 0);
    let data = &result["structuredContent"];
    if result["isError"] == true {
        assert!(data.is_null());
        println!("RECEIPT denied");
    } else if data["outcome"] == "came" {
        let event = &data["event"];
        assert_eq!(event["type"], "app.changed");
        assert!(event["seq"].is_null() && event["subscription"].is_null());
        assert!(
            (event["place"] == "home" && event["app"].is_null())
                || (event["place"] == "app" && event["app"] == "hidden")
        );
        println!("RECEIPT came {}", fingerprint(event));
    } else {
        assert!(data["event"].is_null());
        assert!(matches!(
            data["outcome"].as_str(),
            Some("timed_out" | "unknown")
        ));
        println!("RECEIPT {}", data["outcome"].as_str().unwrap());
    }
}

async fn agent_wait(server: &Rig, token: &str, seconds: u32) -> Child {
    let body = json!({
        "jsonrpc":"2.0", "id":uuid::Uuid::new_v4().to_string(), "method":"tools/call",
        "params":{"name":"iphone_wait_event","arguments":{"event":"app.changed","seconds":seconds},
        "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28",
        "io.modelcontextprotocol/clientInfo":{"name":"test","version":"1"},
        "io.modelcontextprotocol/clientCapabilities":{}}}
    });
    let input = serde_json::to_vec(&(server.site.resource(), token, body)).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.env_clear();
    for key in ["SystemRoot", "TMP", "TEMP", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut child = command
        .env("OHAND_RECEIPT_CHILD", "1")
        .args([
            "--ignored",
            "--exact",
            "serve::tests::receipt::agent",
            "--nocapture",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    assert_ne!(child.id().unwrap(), std::process::id());
    child.stdin.take().unwrap().write_all(&input).await.unwrap();
    child
}

async fn receipt(child: Child) -> String {
    let output = timeout(Duration::from_secs(12), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "isolated MCP client rejected the reply"
    );
    let text = String::from_utf8(output.stdout).unwrap();
    let rows: Vec<_> = text
        .lines()
        .filter_map(|s| s.split_once("RECEIPT ").map(|(_, row)| row))
        .collect();
    assert_eq!(rows.len(), 1);
    rows[0].to_owned()
}

async fn until(condition: impl Fn() -> bool) {
    timeout(Duration::from_secs(8), async {
        while !condition() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

struct Rig {
    phone: Phone,
    desk: Desk,
    store: Store,
    site: Site,
    feed: Feed,
    _server: AbortOnDropHandle<()>,
    _following: AbortOnDropHandle<()>,
}

impl Rig {
    async fn new(app_at_start: Option<&'static str>) -> Self {
        let store = temporary();
        store
            .update(|s| {
                s.protect(SECRET.into());
                s.protect(OTHER.into());
            })
            .unwrap();
        let phone = Phone::new(app_at_start);
        let used = phone.clone();
        let home = (
            store.dir().to_owned(),
            super::commands::address(store.dir()),
        );
        let desk = Desk::open(move || used, Arc::new(store.clone()), quick(), Some(home)).unwrap();
        until(|| desk.control().is_some_and(|c| matches!(c.link(), Link::Up))).await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sites = sites(
            listener.local_addr().unwrap(),
            &[NAME.into()],
            Trust::Nothing,
        )
        .unwrap();
        let site = sites[0].clone();
        let stop = CancellationToken::new();
        let feed = Feed::new(store.dir(), stop.clone()).with_the_connection();
        let voice = Voice::new(store.clone(), None, feed.clone(), stop.clone());
        let router = app(
            sites,
            desk.clone(),
            store.clone(),
            feed.clone(),
            store.dir().into(),
            voice,
        );
        let listener = TailnetOnly {
            listener,
            allow: tailnet::allow,
            only: None,
        };
        let server = tokio::spawn(connections::serve(listener, None, router, stop));
        let rules = crate::cli::rules::Rules::in_folder(store.dir().to_owned());
        let following = tokio::spawn(crate::cli::arrivals::follow(
            desk.screen_memory(),
            rules,
            desk.logins().clone(),
            feed.clone(),
        ));
        // The first rules snapshot must precede every synthetic baseline.
        until(|| feed.observed_channel.lock().unwrap().is_some()).await;
        assert_eq!(feed.listeners(), 0);
        Self {
            phone,
            desk,
            store,
            site,
            feed,
            _server: AbortOnDropHandle::new(server),
            _following: AbortOnDropHandle::new(following),
        }
    }
    fn reader(&self) -> (String, Tokens) {
        connect(
            &self.store,
            Rights {
                read: true,
                control: false,
            },
            &self.site.resource(),
        )
    }
    async fn wait(&self, seconds: u32, n: usize) -> Child {
        let child = agent_wait(self, &self.reader().1.access, seconds).await;
        until(|| self.feed.listeners() == n).await;
        child
    }
    async fn ready(&self, channel: u64) {
        until(|| {
            *self.feed.observed_channel.lock().unwrap() == Some(channel)
                && self.phone.services() == 1
        })
        .await;
        assert_eq!(self.phone.counts().on as u64, channel);
        assert_eq!(self.phone.services(), 1);
    }
    async fn closed(&self, n: usize) {
        until(|| {
            let c = self.phone.counts();
            c.closed == n && c.started == c.stopped && self.phone.services() == 0
        })
        .await;
        let c = self.phone.counts();
        assert_eq!(
            (c.overlap, c.closing, c.pictures, c.input, c.asks),
            (0, 0, 0, 0, 0)
        );
        assert_eq!(c.started, c.stopped);
    }
    fn quiet(&self) {
        let c = self.phone.counts();
        assert_eq!((c.connected, c.stream, c.pictures, c.input), (1, 0, 0, 0));
        assert_eq!(self.phone.film().unwrap().begun(), 0);
    }
    async fn ended(&self) {
        until(|| self.feed.listeners() == 0).await;
        until(|| self.phone.counts().off == 1).await;
        self.closed(self.phone.counts().attempts).await;
        self.quiet();
    }
}

async fn app_notice(rx: &mut tokio::sync::broadcast::Receiver<crate::notices::Notice>) -> Value {
    timeout(Duration::from_secs(4), async {
        loop {
            let mut n = rx.recv().await.unwrap();
            if n.kind == Kind::AppChanged {
                n.seq = None;
                return serde_json::to_value(n).unwrap();
            }
        }
    })
    .await
    .unwrap()
}

fn no_app(rx: &mut tokio::sync::broadcast::Receiver<crate::notices::Notice>) {
    loop {
        match rx.try_recv() {
            Ok(n) => assert_ne!(n.kind, Kind::AppChanged),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => return,
            Err(_) => panic!("lost evidence"),
        }
    }
}

#[tokio::test]
async fn same_departure_after_registration() {
    let r = Rig::new(Some(CALC)).await;
    let unrelated = Rig::new(Some(CALC)).await;
    let other = unrelated.wait(5, 1).await;
    let [_, mut events] = r.feed.listen_for_hooks();
    let mut child = r.wait(5, 1).await;
    r.ready(1).await;
    unrelated.ready(1).await;
    let before = r.phone.counts();
    let known = r.feed.observed_side() == Some(Side::App(CALC.into()));
    assert_eq!(r.feed.listeners(), 1);
    assert!(child.try_wait().unwrap().is_none());
    no_app(&mut events);
    r.phone.change(3, CALC, 4);
    let result = receipt(child).await;
    assert_eq!(receipt(other).await, "unknown");
    unrelated.ended().await;
    r.ended().await;
    let c = r.phone.counts();
    assert_eq!((c.fired, c.asks), (1, 0));
    assert_eq!(
        (before.on, before.lists, before.locks, known),
        (1, 1, 1, true)
    );
    assert_eq!(
        (c.attempts, c.on, c.sent, c.lists, c.locks, c.off),
        (1, 1, 1, 1, 2, 1)
    );
    let event = app_notice(&mut events).await;
    assert_eq!(event["place"], "home");
    assert_eq!(result, format!("came {}", fingerprint(&event)));
    no_app(&mut events);
    println!(
        "pending=1 baseline={known} {c:?} matched={} unrelated=unknown",
        result.starts_with("came ")
    );
}

#[tokio::test]
async fn query_after_service_end_or_open_failure_is_not_a_push() {
    for refuse in [false, true] {
        let r = Rig::new(Some(CALC)).await;
        if refuse {
            r.phone.refuse();
        }
        // A command can still reveal an app change to hooks after service loss.
        let control = r.desk.control().unwrap();
        assert_eq!(control.front().await.unwrap(), Front::App(CALC.into()));
        until(|| r.feed.observed_side() == Some(Side::App(CALC.into()))).await;
        let [_, mut events] = r.feed.listen_for_hooks();
        let child = r.wait(4, 1).await;
        if !refuse {
            r.ready(1).await;
            r.phone.end();
        }
        until(|| {
            r.phone.counts().attempts == 1
                && r.desk.screen_memory().shown().signs().waiting.is_none()
                && *r.feed.observed_channel.lock().unwrap() == Some(0)
        })
        .await;
        r.phone.answer_home();
        assert_eq!(control.front().await.unwrap(), Front::Home);
        let observed = app_notice(&mut events).await;
        assert_eq!(observed["place"], "home");
        let result = receipt(child).await;
        assert_eq!(result, "unknown");
        let c = r.phone.counts();
        assert_eq!((c.sent, c.fired, c.asks), (0, 0, 2));
        assert_eq!(c.attempts, 1);
        assert_eq!(c.lists, 2 + usize::from(!refuse));
        assert_eq!(r.feed.listeners(), 0);
        r.quiet();
    }
}

#[tokio::test]
async fn dead_service_is_replaced_without_crossing_waits() {
    let r = Rig::new(Some(CALC)).await;
    let old = r.wait(6, 1).await;
    r.ready(1).await;
    r.phone.end();
    r.closed(1).await;
    until(|| r.desk.screen_memory().shown().signs().waiting.is_none()).await;
    let new = r.wait(4, 2).await;
    r.ready(2).await;
    r.phone.change(3, CALC, 4);
    let result = receipt(new).await;
    assert_eq!(receipt(old).await, "unknown");
    r.ended().await;
    let c = r.phone.counts();
    assert_eq!((c.asks, c.fired), (0, 1));
    assert!(result.starts_with("came "));
    assert_eq!((c.attempts, c.on, c.sent, c.off, c.lists), (2, 2, 1, 1, 2));
}

#[tokio::test]
async fn cancel_revoke_or_expire_one_reader_while_another_waits() {
    for mode in ["cancel", "revoke", "deadline"] {
        let r = Rig::new(Some(CALC)).await;
        let keep = r.wait(6, 1).await;
        let (id, token) = r.reader();
        let mut leave = agent_wait(&r, &token.access, if mode == "deadline" { 1 } else { 6 }).await;
        until(|| r.feed.listeners() == 2).await;
        r.ready(1).await;
        match mode {
            "cancel" => leave.kill().await.unwrap(),
            "revoke" => {
                r.store
                    .update(|s| s.connections.get_mut(&id).unwrap().rights.read = false)
                    .unwrap();
                assert_eq!(receipt(leave).await, "denied");
            }
            _ => assert_eq!(receipt(leave).await, "unknown"),
        }
        until(|| r.feed.listeners() == 1).await;
        assert_eq!(r.phone.counts().off, 0);
        r.phone.change(3, CALC, 4);
        let result = receipt(keep).await;
        r.ended().await;
        let c = r.phone.counts();
        assert_eq!((c.asks, c.fired), (0, 1));
        assert!(result.starts_with("came "), "{mode}");
        assert_eq!((c.attempts, c.on, c.lists, c.sent, c.off), (1, 1, 1, 1, 1));
    }
}

#[tokio::test]
async fn protected_and_locked_transitions() {
    for mode in ["hidden", "both", "lock"] {
        let app = match mode {
            "hidden" => None,
            "both" => Some(SECRET),
            _ => Some(CALC),
        };
        let r = Rig::new(app).await;
        let [_, mut events] = r.feed.listen_for_hooks();
        let child = r.wait(4, 1).await;
        r.ready(1).await;
        match mode {
            "hidden" => r.phone.change(3, SECRET, 8),
            "both" => {
                r.phone.change(3, SECRET, 4);
                r.phone.change(4, OTHER, 8);
            }
            _ => {
                r.phone.locked();
                r.phone.change(3, CALC, 4);
            }
        }
        let result = receipt(child).await;
        r.ended().await;
        let c = r.phone.counts();
        assert_eq!(c.sent, c.fired);
        assert_eq!((c.lists, c.locks, c.asks), (1, 2, 0));
        if mode == "lock" {
            let mut saw_lock = false;
            while let Ok(n) = events.try_recv() {
                assert_ne!(n.kind, Kind::AppChanged);
                saw_lock |= n.kind == Kind::Locked;
            }
            assert!(saw_lock);
        }
        if mode == "hidden" {
            let notice = app_notice(&mut events).await;
            assert_eq!(notice["app"], "hidden");
            assert_eq!(result, format!("came {}", fingerprint(&notice)));
        } else {
            assert_eq!(result, "unknown");
        }
        no_app(&mut events);
    }
}

#[tokio::test]
async fn wrong_resource_or_no_read_permission_never_opens_a_service() {
    let r = Rig::new(Some(CALC)).await;
    let other = Rig::new(Some(CALC)).await;
    let (_, blind) = connect(
        &r.store,
        Rights {
            read: false,
            control: true,
        },
        &r.site.resource(),
    );
    assert_eq!(
        receipt(agent_wait(&r, &other.reader().1.access, 1).await).await,
        "401"
    );
    assert_eq!(receipt(agent_wait(&r, &blind.access, 1).await).await, "403");
    assert_eq!(r.feed.listeners(), 0);
    assert_eq!(r.phone.counts().attempts, 0);
    r.quiet();
}

#[tokio::test]
async fn revocation_at_broadcast_blocks_only_that_reader() {
    let r = Rig::new(Some(CALC)).await;
    let keep = r.wait(5, 1).await;
    let (id, token) = r.reader();
    let revoked = agent_wait(&r, &token.access, 5).await;
    until(|| r.feed.listeners() == 2).await;
    let store = r.store.clone();
    let ran = Arc::new(AtomicBool::new(false));
    let seen = ran.clone();
    *r.feed.before_app.lock().unwrap() = Some(Box::new(move || {
        store
            .update(|s| s.connections.get_mut(&id).unwrap().rights.read = false)
            .unwrap();
        seen.store(true, Ordering::SeqCst);
    }));
    r.ready(1).await;
    r.phone.change(3, CALC, 4);
    let (a, b) = tokio::join!(receipt(keep), receipt(revoked));
    r.ended().await;
    assert!(ran.load(Ordering::SeqCst));
    assert!(a.starts_with("came "));
    assert_eq!(b, "denied");
}

#[tokio::test]
async fn stream_replaces_idle_without_inheriting_its_wait() {
    let r = Rig::new(None).await;
    let [_, mut events] = r.feed.listen_for_hooks();
    let old = r.wait(5, 1).await;
    r.ready(1).await;
    r.quiet();
    assert!(r.phone.film().unwrap().fronts().is_none());
    assert!(r.desk.screen_memory().shown().signs().fronts.is_none());

    let viewer = r.desk.control().unwrap().watch().unwrap();
    r.ready(2).await;
    assert_eq!(r.phone.counts().off, 1);
    let new = r.wait(4, 2).await;
    no_app(&mut events);
    r.phone.change(3, SECRET, 8);
    let notice = app_notice(&mut events).await;
    assert_eq!(notice["app"], "hidden");
    // Keep subsequent stream health checks consistent with the notification.
    r.phone.answer_private();
    assert_eq!(receipt(new).await, format!("came {}", fingerprint(&notice)));
    let front = viewer
        .fronts()
        .unwrap()
        .borrow()
        .as_ref()
        .unwrap()
        .front
        .clone();
    assert_eq!(front, Front::App(SECRET.into()));
    assert!(matches!(
        r.desk.may_show(Some(&front)),
        Err(Hidden::Protected)
    ));
    assert_eq!(receipt(old).await, "unknown");
    assert_eq!(r.feed.listeners(), 0);
    assert_eq!(r.phone.counts().off, 1);
    assert!(viewer.frames.is_empty() && viewer.fronts().is_some());
    no_app(&mut events);
    drop(viewer);
    r.closed(2).await;
    let c = r.phone.counts();
    assert_eq!((c.started, c.on, c.off, c.sent, c.fired), (1, 2, 2, 1, 1));
}

#[tokio::test]
async fn stream_survives_cancellation_and_its_wait_cannot_cross_release() {
    let r = Rig::new(Some(CALC)).await;
    let viewer = r.desk.control().unwrap().watch().unwrap();
    r.ready(1).await;
    let mut last = r.wait(6, 1).await;
    last.kill().await.unwrap();
    until(|| r.feed.listeners() == 0).await;
    assert_eq!(r.phone.counts().off, 0);
    assert!(viewer.frames.is_empty() && viewer.fronts().is_some());

    let old = r.wait(8, 1).await;
    let mut leaving = r.wait(6, 2).await;
    leaving.kill().await.unwrap();
    until(|| r.feed.listeners() == 1).await;
    assert_eq!(r.phone.counts().off, 0);
    let film = r.phone.film().unwrap();
    assert!(!film.idle_offered());
    drop(viewer);
    r.closed(1).await;
    until(|| film.idle_offered()).await;
    assert!(film.fronts().is_none());
    let [_, mut events] = r.feed.listen_for_hooks();
    let fresh = r.wait(4, 2).await;
    r.ready(2).await;
    no_app(&mut events);
    r.phone.change(3, CALC, 4);
    let notice = app_notice(&mut events).await;
    assert_eq!(notice["place"], "home");
    assert_eq!(
        receipt(fresh).await,
        format!("came {}", fingerprint(&notice))
    );
    r.closed(2).await;
    assert_eq!(receipt(old).await, "unknown");
    assert_eq!(r.feed.listeners(), 0);
    let c = r.phone.counts();
    assert_eq!((c.started, c.on, c.off, c.sent, c.fired), (1, 2, 2, 1, 1));
    no_app(&mut events);
}

#[tokio::test]
async fn last_idle_reader_stops_monitoring_on_cancel_revoke_or_deadline() {
    for mode in ["cancel", "revoke", "deadline"] {
        let r = Rig::new(Some(CALC)).await;
        let (id, token) = r.reader();
        let mut last = agent_wait(&r, &token.access, if mode == "deadline" { 2 } else { 5 }).await;
        until(|| r.feed.listeners() == 1).await;
        r.ready(1).await;
        match mode {
            "cancel" => last.kill().await.unwrap(),
            "revoke" => {
                r.store
                    .update(|s| s.connections.get_mut(&id).unwrap().rights.read = false)
                    .unwrap();
                assert_eq!(receipt(last).await, "denied");
            }
            _ => assert_eq!(receipt(last).await, "unknown"),
        }
        r.ended().await;
        let c = r.phone.counts();
        assert_eq!(
            (c.attempts, c.on, c.off, c.lists, c.locks, c.sent),
            (1, 1, 1, 1, 1, 0),
            "{mode}"
        );
        assert!(r.desk.screen_memory().shown().signs().waiting.is_none());
    }
}

#[tokio::test]
async fn last_cancel_cannot_switch_off_a_new_stream() {
    let r = Rig::new(Some(CALC)).await;
    let mut last = r.wait(6, 1).await;
    r.ready(1).await;
    let release = r.phone.hold_off();
    last.kill().await.unwrap();
    until(|| r.feed.listeners() == 0 && r.phone.counts().closing == 1).await;
    let viewer = r.desk.control().unwrap().watch().unwrap();
    // Opening the empty media session has already scheduled the new listener.
    until(|| r.phone.counts().started == 1).await;
    let c = r.phone.counts();
    assert_eq!((c.attempts, c.on, c.off, c.closing), (1, 1, 0, 1));
    release.send(()).unwrap();
    r.ready(2).await;
    let fresh = r.wait(5, 1).await;
    let [_, mut events] = r.feed.listen_for_hooks();
    r.phone.change(3, CALC, 4);
    let notice = app_notice(&mut events).await;
    r.phone.answer_home();
    assert_eq!(notice["place"], "home");
    assert_eq!(
        receipt(fresh).await,
        format!("came {}", fingerprint(&notice))
    );
    assert_eq!(r.phone.counts().off, 1);
    assert!(viewer.frames.is_empty() && viewer.fronts().is_some());
    drop(viewer);
    r.closed(2).await;
    let c = r.phone.counts();
    assert_eq!((c.started, c.on, c.off, c.sent, c.fired), (1, 2, 2, 1, 1));
    assert_eq!(r.feed.listeners(), 0);
}

#[tokio::test]
async fn stream_reopens_a_dead_service_without_rebinding_old_readers() {
    let r = Rig::new(None).await;
    let viewer = r.desk.control().unwrap().watch().unwrap();
    r.ready(1).await;
    let first = viewer.fronts().unwrap();
    let old = r.wait(8, 1).await;
    r.phone.end();
    until(|| first.has_changed().is_err() && r.phone.counts().closed == 1).await;
    // Normal stream upkeep reopens only the listener.
    r.ready(2).await;
    assert!(!first.same_channel(&viewer.fronts().unwrap()));
    assert_eq!(r.phone.counts().started, 1);
    let [_, mut events] = r.feed.listen_for_hooks();
    let fresh = r.wait(4, 2).await;
    r.phone.change(3, SECRET, 8);
    let notice = app_notice(&mut events).await;
    r.phone.answer_private();
    assert_eq!(notice["app"], "hidden");
    assert_eq!(
        receipt(fresh).await,
        format!("came {}", fingerprint(&notice))
    );
    assert_eq!(receipt(old).await, "unknown");
    assert!(viewer.frames.is_empty());
    no_app(&mut events);
    drop(viewer);
    r.closed(2).await;
    let c = r.phone.counts();
    // The failed transport could not receive OFF.
    assert_eq!(
        (c.started, c.attempts, c.on, c.off, c.sent, c.fired),
        (1, 2, 2, 1, 1, 1)
    );
    assert_eq!(r.feed.listeners(), 0);
}

// Hold the confirmation on the first socket until the second subscription
// has a baseline. A lost reply never gets written, even after that point.
async fn replace_after_unanswered_stop(r: &Rig, fault: StopFault) -> Child {
    let mut old = r.wait(8, 1).await;
    r.ready(1).await;
    let (asked, release) = r.phone.stop_fault(fault);
    old.kill().await.unwrap();
    timeout(Duration::from_secs(5), asked)
        .await
        .unwrap()
        .unwrap();
    until(|| r.feed.listeners() == 0).await;
    let fresh = r.wait(6, 1).await;
    r.ready(2).await;
    until(|| r.phone.counts().stop_eof == 1).await;
    if fault != StopFault::LostReply {
        release.send(()).unwrap();
    }
    until(|| r.phone.counts().closed == 1).await;
    let c = r.phone.counts();
    assert_eq!(c.unanswered, usize::from(fault == StopFault::LostReply));
    assert_eq!(c.late_rejected, usize::from(fault != StopFault::LostReply));
    assert_eq!(
        (c.attempts, c.on, c.off, c.sent, c.fired, c.lists),
        (2, 2, 1, 0, 0, 2)
    );
    assert_eq!(r.feed.listeners(), 1);
    fresh
}

#[tokio::test]
async fn late_or_lost_stop_reply_does_not_end_the_next_wait() {
    for fault in [StopFault::LateReply, StopFault::LostReply] {
        let r = Rig::new(Some(CALC)).await;
        let [_, mut events] = r.feed.listen_for_hooks();
        let fresh = replace_after_unanswered_stop(&r, fault).await;
        no_app(&mut events);
        r.phone.change(3, CALC, 4);
        let event = app_notice(&mut events).await;
        assert_eq!(event["place"], "home");
        assert_eq!(
            receipt(fresh).await,
            format!("came {}", fingerprint(&event))
        );
        r.closed(2).await;
        r.quiet();
        let c = r.phone.counts();
        assert_eq!(
            (c.on, c.off, c.fired, c.sent, c.lists, c.locks),
            (2, 2, 1, 1, 2, 3)
        );
        assert_eq!(r.feed.listeners(), 0);
        no_app(&mut events);
    }
}

// A counterexample to assuming that OFF is per socket. No claim that a
// particular device behaves this way. Silence must not become a fake event.
#[tokio::test]
async fn late_device_wide_stop_can_silence_one_wait_without_inventing_a_change() {
    let r = Rig::new(Some(CALC)).await;
    let [_, mut events] = r.feed.listen_for_hooks();
    let silent = replace_after_unanswered_stop(&r, StopFault::LateSwitch).await;
    r.phone.change(3, CALC, 4);
    until(|| r.phone.counts().suppressed == 1).await;
    assert_eq!(receipt(silent).await, "unknown");
    r.closed(2).await;
    assert_eq!(r.phone.counts().sent, 0);
    assert_eq!(r.feed.listeners(), 0);
    no_app(&mut events);

    // The missed transition is now the baseline. It must not be replayed.
    r.phone.answer_home();
    let retry = r.wait(5, 1).await;
    r.ready(3).await;
    assert_eq!(r.feed.observed_side(), Some(Side::Home));
    no_app(&mut events);
    r.phone.change(3, SECRET, 8);
    let event = app_notice(&mut events).await;
    assert_eq!(event["app"], "hidden");
    assert_eq!(
        receipt(retry).await,
        format!("came {}", fingerprint(&event))
    );
    r.closed(3).await;
    r.quiet();
    let c = r.phone.counts();
    assert_eq!(
        (c.on, c.off, c.fired, c.sent, c.lists, c.locks),
        (3, 3, 2, 1, 3, 4)
    );
    assert_eq!(r.feed.listeners(), 0);
    no_app(&mut events);
}

#[tokio::test]
async fn missing_display_discards_the_provisional_channel_and_restores_idle_waits() {
    let r = Rig::new(Some(CALC)).await;
    let [_, mut events] = r.feed.listen_for_hooks();
    let old = r.wait(9, 1).await;
    r.ready(1).await;
    let film = r.phone.film().unwrap();
    let release = r.phone.hold_missing_display();
    let viewer = r.desk.control().unwrap().watch().unwrap();
    until(|| {
        r.phone.counts().display_missing == 1
            && viewer.fronts().is_some_and(|f| f.borrow().is_some())
    })
    .await;
    let provisional = viewer.fronts().unwrap();
    assert!(!film.idle_offered());
    let gap = r.wait(7, 2).await;
    // Only this provisional service hears the departure. Its new foreground
    // must neither complete an old wait nor be replayed on the idle channel.
    r.phone.change(3, CALC, 4);
    until(|| {
        provisional
            .borrow()
            .as_ref()
            .is_some_and(|h| h.front == Front::Home)
    })
    .await;
    r.phone.answer_home();
    no_app(&mut events);
    release.send(()).unwrap();
    until(|| film.idle_offered() && provisional.has_changed().is_err()).await;
    assert!(viewer.frames.is_empty() && viewer.fronts().is_none());
    drop(viewer);
    r.closed(2).await;
    let c = r.phone.counts();
    assert_eq!((c.on, c.off, c.sent, c.started, c.stopped), (2, 2, 1, 0, 0));
    assert_eq!(c.display_errors, 1);
    assert!(matches!(r.desk.control().unwrap().link(), Link::Up));
    no_app(&mut events);

    // Failed show() did not publish the provisional channel to arrivals.
    // This is the third service but only the second published channel.
    let fresh = r.wait(5, 3).await;
    until(|| *r.feed.observed_channel.lock().unwrap() == Some(2) && r.phone.services() == 1).await;
    assert_eq!(r.phone.counts().on, 3);
    assert_eq!(r.feed.observed_side(), Some(Side::Home));
    no_app(&mut events);
    r.phone.change(3, SECRET, 8);
    let event = app_notice(&mut events).await;
    assert_eq!(event["app"], "hidden");
    assert_eq!(
        receipt(fresh).await,
        format!("came {}", fingerprint(&event))
    );
    r.closed(3).await;
    let (before, during) = tokio::join!(receipt(old), receipt(gap));
    assert_eq!((before.as_str(), during.as_str()), ("unknown", "unknown"));
    let c = r.phone.counts();
    assert_eq!(
        (c.attempts, c.on, c.off, c.sent, c.fired, c.connected),
        (3, 3, 3, 2, 2, 1)
    );
    assert_eq!(
        (
            c.stream,
            c.display_missing,
            c.started,
            c.stopped,
            r.feed.listeners()
        ),
        (1, 1, 0, 0, 0)
    );
    no_app(&mut events);
}
