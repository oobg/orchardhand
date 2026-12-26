//! A pretend iPhone that speaks as the specification says. It shows that this
//! module follows the specification, not that the specification is right.

use std::{
    future::pending,
    sync::{Arc, Mutex},
};

use serde_json::Value as Json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    sync::Notify,
};

use super::{wire::dictionary, *};
use crate::control::Services;

const APP: &str = "PID:100";
const TARGET: &str = "page-7";

#[derive(Clone)]
struct Pretend {
    /// Stays silent when a message comes in another form.
    form: Form,
    /// Writes this many bytes at a time.
    piece: usize,
    /// Safari only appears after the first list.
    late: bool,
    has_safari: bool,
    taken: bool,
    /// Whether the tab opens.
    opens: bool,
    /// What the page says once its network is watched.
    events: Vec<Say>,
    /// The body of every request.
    body: Json,
    /// Closes the connection after the events.
    closes: bool,
}

#[derive(Clone)]
enum Say {
    /// From this target of the page.
    Page(&'static str, Json),
    /// About the targets.
    Outer(Json),
    /// Any message of the service.
    Relay(&'static str, Dictionary),
    /// Bytes as they are.
    Raw(Vec<u8>),
    /// Goes on when the test says so.
    Wait(Arc<Notify>),
}

impl Default for Pretend {
    fn default() -> Self {
        Self {
            form: Form::Plain,
            piece: usize::MAX,
            late: false,
            has_safari: true,
            taken: false,
            opens: true,
            events: Vec::new(),
            body: json!({"body": "{\"name\":\"SECRET\"}", "base64Encoded": false}),
            closes: false,
        }
    }
}

/// The selectors that arrived, and the commands to the page.
pub(crate) type Heard = Arc<Mutex<Vec<String>>>;

fn binary(value: Dictionary) -> Vec<u8> {
    let mut bytes = Vec::new();
    Value::from(value).to_writer_binary(&mut bytes).unwrap();
    bytes
}

fn framed(body: &[u8]) -> Vec<u8> {
    let length = u32::try_from(body.len()).unwrap();
    [&length.to_be_bytes(), body].concat()
}

fn message(selector: &str, argument: Dictionary) -> Dictionary {
    dictionary([
        ("__selector", selector.into()),
        ("__argument", argument.into()),
    ])
}

fn data(sender: &str, json: &Json) -> Dictionary {
    dictionary([
        (APPLICATION, APP.into()),
        ("WIRDestinationKey", sender.into()),
        ("WIRMessageDataTypeKey", "WIRMessageDataTypeFull".into()),
        ("WIRMessageDataKey", Value::Data(json.to_string().into())),
    ])
}

fn from_target(target: &str, json: &Json) -> Json {
    let params = json!({"targetId": target, "message": json.to_string()});
    json!({"method": "Target.dispatchMessageFromTarget", "params": params})
}

fn safari() -> Dictionary {
    dictionary([
        (APPLICATION, APP.into()),
        ("WIRApplicationBundleIdentifierKey", SAFARI.into()),
    ])
}

fn apps(all: Vec<Dictionary>) -> Dictionary {
    let all = all.into_iter().enumerate();
    let all: Dictionary = all
        .map(|(n, app)| (n.to_string(), Value::from(app)))
        .collect();
    dictionary([("WIRApplicationDictionaryKey", all.into())])
}

fn listing(app: &str, taken: bool) -> Dictionary {
    let page = |number: u64, kind: &str, title: &str| {
        let url = "https://shop.example/me%40mail.example?t=SECRET";
        let mut page = dictionary([
            (PAGE, number.into()),
            ("WIRTypeKey", kind.into()),
            ("WIRTitleKey", title.into()),
            ("WIRURLKey", url.into()),
        ]);
        if taken {
            page.insert(CONNECTION.into(), "someone else".into());
        }
        page.into()
    };
    let pages = dictionary([
        ("12", page(12, "WIRTypeWebPage", "Second")),
        ("3", page(3, "WIRTypeWebPage", "Shop\n\u{1b}[2J")),
        ("4", page(4, "WIRTypeServiceWorker", "No tab")),
    ]);
    dictionary([(APPLICATION, app.into()), ("WIRListingKey", pages.into())])
}

struct Phone {
    socket: DuplexStream,
    pretend: Pretend,
    heard: Heard,
}

impl Phone {
    async fn read(&mut self) -> Option<Vec<u8>> {
        let length = self.socket.read_u32().await.ok()?;
        let mut body = vec![0; length as usize];
        self.socket.read_exact(&mut body).await.ok()?;
        Some(body)
    }

    async fn write(&mut self, bytes: &[u8]) {
        for piece in bytes.chunks(self.pretend.piece) {
            let _ = self.socket.write_all(piece).await;
        }
    }

    async fn say(&mut self, selector: &str, argument: Dictionary) {
        let mut body = binary(message(selector, argument));
        if self.pretend.form == Form::Wrapped {
            // In two parts, as some versions do.
            let last = body.split_off(body.len() / 2);
            let part = dictionary([("WIRPartialMessageKey", Value::Data(body))]);
            self.write(&framed(&binary(part))).await;
            body = binary(dictionary([("WIRFinalMessageKey", Value::Data(last))]));
        }
        self.write(&framed(&body)).await;
    }

    async fn run(mut self) -> Option<()> {
        let hello: Dictionary = plist::from_bytes(&self.read().await?).unwrap();
        assert_eq!(hello["Request"].as_string(), Some("RSDCheckin"));
        for request in ["RSDCheckin", "StartService"] {
            let mut bytes = Vec::new();
            let answer = dictionary([("Request", request.into())]);
            Value::from(answer).to_writer_xml(&mut bytes).unwrap();
            self.write(&framed(&bytes)).await;
        }
        let mut sender = String::new();
        loop {
            let body = self.read().await?;
            let mut got: Dictionary = plist::from_bytes(&body).unwrap();
            let is_wrapped = got.contains_key("WIRFinalMessageKey");
            if is_wrapped != (self.pretend.form == Form::Wrapped) {
                continue;
            }
            if let Some(inner) = got.get("WIRFinalMessageKey").and_then(Value::as_data) {
                got = plist::from_bytes(inner).unwrap();
            }
            let selector = got["__selector"].as_string().unwrap().to_owned();
            let argument = got["__argument"].as_dictionary().unwrap();
            assert!(argument[CONNECTION].as_string().unwrap().len() == 36);
            self.heard.lock().unwrap().push(selector.clone());
            match selector.as_str() {
                "_rpc_reportIdentifier:" => {
                    let other = dictionary([
                        (APPLICATION, "PID:1".into()),
                        ("WIRApplicationBundleIdentifierKey", "com.example.a".into()),
                    ]);
                    let mut first = vec![other];
                    if self.pretend.has_safari && !self.pretend.late {
                        first.push(safari());
                    }
                    self.say("_rpc_reportCurrentState:", Dictionary::new())
                        .await;
                    let list = "_rpc_reportConnectedApplicationList:";
                    self.say(list, apps(first)).await;
                    if self.pretend.late {
                        self.say("_rpc_applicationConnected:", safari()).await;
                    }
                }
                "_rpc_forwardGetListing:" => {
                    // One that nobody asked for comes first.
                    let answer = "_rpc_applicationSentListing:";
                    self.say(answer, listing("PID:1", false)).await;
                    self.say(answer, listing(APP, self.pretend.taken)).await;
                }
                "_rpc_forwardSocketSetup:" => {
                    assert_eq!(argument[PAGE].as_unsigned_integer(), Some(3));
                    assert!(!argument.contains_key("WIRAutomaticallyPause"));
                    sender = argument[SENDER].as_string().unwrap().to_owned();
                    if self.pretend.opens {
                        self.say_outer(&sender, &created(TARGET)).await;
                    }
                }
                "_rpc_forwardSocketData:" => {
                    let json = argument["WIRSocketDataKey"].as_data().unwrap();
                    let json: Json = serde_json::from_slice(json).unwrap();
                    self.command(&sender, &json).await?;
                }
                _ => {}
            }
        }
    }

    async fn say_outer(&mut self, sender: &str, json: &Json) {
        self.say("_rpc_applicationSentData:", data(sender, json))
            .await;
    }

    async fn command(&mut self, sender: &str, outer: &Json) -> Option<()> {
        assert_eq!(outer["method"], "Target.sendMessageToTarget");
        self.say_outer(sender, &json!({"result": {}, "id": outer["id"]}))
            .await;
        let target = outer["params"]["targetId"].as_str().unwrap();
        let inner = outer["params"]["message"].as_str().unwrap();
        let inner: Json = serde_json::from_str(inner).unwrap();
        let method = inner["method"].as_str().unwrap();
        self.heard
            .lock()
            .unwrap()
            .push(format!("{target} {method}"));
        let result = match method {
            "Network.getResponseBody" => self.pretend.body.clone(),
            "Page.getCookies" => json!({"cookies": [{
                "name": "session", "value": "SECRET", "domain": "shop.example", "path": "/",
                "expires": 1_798_102_800_000_u64, "session": false, "httpOnly": true,
                "secure": false, "sameSite": "Lax",
            }, {"name": "SECRET@mail.example"}]}),
            _ => json!({}),
        };
        let answer = json!({"result": result, "id": inner["id"]});
        self.say_outer(sender, &from_target(target, &answer)).await;
        if method == "Network.enable" && target == TARGET {
            for say in self.pretend.events.clone() {
                match say {
                    Say::Page(target, event) => {
                        self.say_outer(sender, &from_target(target, &event)).await;
                    }
                    Say::Outer(json) => self.say_outer(sender, &json).await,
                    Say::Relay(selector, argument) => self.say(selector, argument).await,
                    Say::Raw(bytes) => self.write(&bytes).await,
                    Say::Wait(go_on) => go_on.notified().await,
                }
            }
            if self.pretend.closes {
                return None;
            }
        }
        Some(())
    }
}

fn created(target: &str) -> Json {
    let info = json!({"targetId": target, "type": "page", "isProvisional": target != TARGET});
    json!({"method": "Target.targetCreated", "params": {"targetInfo": info}})
}

fn answering(pretend: Pretend, heard: Heard) -> impl Fn() -> Opening + Send + Sync {
    move || {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let phone = Phone {
            socket: theirs,
            pretend: pretend.clone(),
            heard: heard.clone(),
        };
        tokio::spawn(phone.run());
        Box::pin(async { Ok(Box::new(ours) as Socket) })
    }
}

/// For the command: tab 3 with four requests.
pub(crate) fn services() -> (Services, Heard) {
    serving(Pretend {
        events: traffic(),
        ..Pretend::default()
    })
}

/// The same, and a redirect to a failure once the test says so. Then it ends.
pub(crate) fn services_with_more() -> (Services, Heard, Arc<Notify>) {
    let go_on = Arc::new(Notify::new());
    let mut again = sent("9", 20.1, "GET", "https://shop.example/paid");
    again["redirectResponse"] = json!({"status": 302, "headers": {}});
    let more = [
        Say::Wait(go_on.clone()),
        event(
            "requestWillBeSent",
            sent("9", 20.0, "POST", "https://shop.example/pay"),
        ),
        event("requestWillBeSent", again),
        received("9", 500),
        finished("9", 20.4),
    ];
    let (services, heard) = serving(Pretend {
        events: traffic().into_iter().chain(more).collect(),
        closes: true,
        ..Pretend::default()
    });
    (services, heard, go_on)
}

fn serving(pretend: Pretend) -> (Services, Heard) {
    let heard = Heard::default();
    let answering = answering(pretend, heard.clone());
    let services = Arc::new(move |service: &str| {
        assert_eq!(service, SERVICE);
        answering()
    });
    (services, heard)
}

async fn open(pretend: Pretend) -> (Result<Inspector>, Heard) {
    let heard = Heard::default();
    let connect = answering(pretend, heard.clone());
    let inspector = Inspector::over(connect, vec!["com.apple.Passbook".into()]).await;
    (inspector, heard)
}

fn seconds(n: u64) -> Asked {
    Asked {
        time: Duration::from_secs(n),
        ..Asked::default()
    }
}

async fn watch(pretend: Pretend, asked: Asked) -> (Result<Report>, Vec<String>) {
    let (inspector, heard) = open(pretend).await;
    let mut inspector = inspector.unwrap();
    let report = inspector
        .watch(3, &asked, || {}, pending(), pending())
        .await;
    let heard = heard.lock().unwrap().clone();
    (report, heard)
}

fn event(name: &str, params: Json) -> Say {
    Say::Page(
        TARGET,
        json!({"method": format!("Network.{name}"), "params": params}),
    )
}

fn sent(id: &str, at: f64, method: &str, url: &str) -> Json {
    json!({
        "requestId": id, "timestamp": at, "type": "XHR",
        "documentURL": "https://shop.example/", "loaderId": "load-1",
        "request": {
            "url": url, "method": method, "postData": "{\"pin\":\"SECRET\"}",
            "headers": {"Authorization": "Bearer SECRET", "Content-Type": "application/json"},
        },
    })
}

fn received(id: &str, status: u16) -> Say {
    let response = json!({
        "url": "https://shop.example/", "status": status, "statusText": "SECRET",
        "mimeType": "application/json", "source": "network",
        "headers": {"Set-Cookie": "session=SECRET; Secure", "Content-Type": "application/json"},
    });
    event(
        "responseReceived",
        json!({"requestId": id, "type": "XHR", "response": response}),
    )
}

fn finished(id: &str, at: f64) -> Say {
    event("loadingFinished", json!({"requestId": id, "timestamp": at}))
}

/// Four requests: a redirect, its target, a failure and one that never ends.
fn traffic() -> Vec<Say> {
    let mut again = sent("1", 10.5, "GET", "https://shop.example/home?s=SECRET");
    again["redirectResponse"] = json!({"status": 302, "headers": {"Location": "/home?s=SECRET"}});
    let failure = json!({
        "requestId": "2", "timestamp": 12.0,
        "errorText": "Could not connect to https://shop.example/cart?id=SECRET",
    });
    vec![
        event(
            "requestWillBeSent",
            sent("1", 10.0, "GET", "https://shop.example/?s=SECRET"),
        ),
        event("requestWillBeSent", again),
        event(
            "requestWillBeSent",
            sent("2", 11.0, "POST", "https://shop.example/cart?id=SECRET"),
        ),
        received("1", 500),
        event(
            "dataReceived",
            json!({"requestId": "1", "dataLength": 4000, "encodedDataLength": 1500}),
        ),
        finished("1", 12.75),
        event("loadingFailed", failure),
        event(
            "requestWillBeSent",
            sent("3", 12.0, "PUT", "https://shop.example/slow"),
        ),
        received("0", 200),
        event(
            "webSocketFrameReceived",
            json!({"response": {"payloadData": "SECRET"}}),
        ),
    ]
}

#[tokio::test(start_paused = true)]
async fn lists_tabs_without_opening_any() {
    for piece in [1, 7, usize::MAX] {
        for late in [false, true] {
            let pretend = Pretend {
                piece,
                late,
                ..Pretend::default()
            };
            let (inspector, heard) = open(pretend).await;
            let tabs = inspector.unwrap().tabs().await.unwrap();
            let shown: Vec<_> = tabs.iter().map(|t| (t.number, t.title.as_str())).collect();
            assert_eq!(shown, [(3, "Shop [2J"), (12, "Second")]);
            assert_eq!(
                tabs[0].address,
                "https://shop.example/[hidden 3, 1 to 15 characters]?t=[hidden 4, 1 to 15 characters]"
            );
            assert!(!tabs[0].taken);
            let heard = heard.lock().unwrap();
            assert_eq!(
                *heard,
                ["_rpc_reportIdentifier:", "_rpc_forwardGetListing:"]
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn another_site_cannot_compare_its_guesses() {
    let address = "https://shop.example/a?pin=1234";
    let mut from_other = sent("2", 1.0, "GET", address);
    from_other["documentURL"] = "https://other.example/".into();
    let to_other = sent("3", 1.0, "GET", "https://other.example/a?pin=1234");
    let pretend = Pretend {
        events: vec![
            event("requestWillBeSent", sent("1", 1.0, "GET", address)),
            event("requestWillBeSent", from_other),
            event("requestWillBeSent", to_other),
            event("requestWillBeSent", sent("4", 1.0, "GET", address)),
            // Late answers count for the site of their request.
            received("1", 200),
            received("2", 200),
            received("4", 200),
        ],
        ..Pretend::default()
    };
    let (report, _) = watch(pretend, seconds(5)).await;
    let requests = report.unwrap().requests;
    assert_eq!(requests[0].address, requests[3].address);
    assert_eq!(requests[0].request_headers, requests[3].request_headers);
    assert_eq!(requests[0].response_headers, requests[3].response_headers);
    for other in &requests[1..3] {
        let pin = |request: &Request| request.address.split_once('?').unwrap().1.to_owned();
        assert_ne!(pin(&requests[0]), pin(other));
        assert_ne!(requests[0].request_headers, other.request_headers);
    }
    assert_ne!(requests[0].response_headers, requests[1].response_headers);
}

#[tokio::test(start_paused = true)]
async fn puts_events_together_and_hides_values() {
    for form in [Form::Plain, Form::Wrapped] {
        let pretend = Pretend {
            form,
            events: traffic(),
            ..Pretend::default()
        };
        let asked = Asked {
            bodies: vec!["/home".into(), "/cart".into()],
            cookies: true,
            ..seconds(20)
        };
        let (report, heard) = watch(pretend, asked).await;
        let report = report.unwrap();
        // Everything that was ever sent. A second connection greets again.
        let heard = heard
            .into_iter()
            .skip_while(|m| m != "_rpc_forwardSocketSetup:");
        assert_eq!(
            heard.collect::<Vec<_>>(),
            [
                "_rpc_forwardSocketSetup:",
                "_rpc_forwardSocketData:",
                "page-7 Network.enable",
                "_rpc_forwardSocketData:",
                "page-7 Network.getResponseBody",
                "_rpc_forwardSocketData:",
                "page-7 Page.getCookies",
                "_rpc_forwardSocketData:",
                "page-7 Network.disable",
                "_rpc_forwardDidClose:",
            ]
        );
        let plain = report.plain();
        let expected = "\
Tab \"Shop [2J\", 20 seconds. 4 requests: 2 failed, 0 more slow, 1 not finished. The slowest took 2.2 seconds.
Failed:
2. GET shop.example/home: 500 server error, 2.2 seconds, 1.5 KB.
3. POST shop.example/cart: failed, Could not connect to https://shop.example/cart?id=[hidden], 1.0 seconds.
The others, in order:
1. GET shop.example/: 302 moved for now, sent on to another address, 500 milliseconds.
4. PUT shop.example/slow: not finished yet.
With a body in the details: 2, 3.
Cookies: 2.
session: [hidden 8, 1 to 15 characters], for shop.example/, not Secure, HttpOnly, SameSite Lax, expires 2026-12-24T09:00:00Z.
[hidden 9, 16 to 31 characters]: [empty], Secure not known, HttpOnly not known, SameSite not known, expiry not known.
Note: 1 answers belong to requests that are not in this list.
Note: 1 WebSocket messages were not read.
";
        assert_eq!(plain, expected);
        // The same value has the same number in all requests of a page.
        let expected = "\
Request 3 of 4.
Method: POST
Address: https://shop.example/cart?id=[hidden 5, 1 to 15 characters]
Result: failed
Reason: Could not connect to https://shop.example/cart?id=[hidden 5, 1 to 15 characters]
Time: 1.0 seconds, slow
Kind: XHR
Sent headers: 2.
Authorization: [hidden 6, 1 to 15 characters]
Content-Type: application/json
Received headers: 0.
Sent body:
pin: text [hidden 5, 1 to 15 characters]
Received body: not read. Listen again with --body.
";
        assert_eq!(report.requests[2].details(4), expected);
        let json = report.json();
        let parsed: Json = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["format"], "ohand.net");
        assert_eq!(parsed["requests"][1]["state"], "finished");
        assert_eq!(parsed["requests"][1]["body_bytes"], 4000);
        let names = |which: &str| {
            let headers = parsed["requests"][1][which].as_array().unwrap();
            headers
                .iter()
                .map(|h| h["name"].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names("request_headers"), ["Authorization", "Content-Type"]);
        // Nobody asked for the body of this one.
        assert!(parsed["requests"][3]["request_body"].is_null());
        for out in [plain, json, format!("{report:?}")] {
            assert!(!out.contains("SECRET") && !out.contains('\u{1b}'), "{out}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn follows_a_tab_into_another_process() {
    let new = "page-8";
    let on_new = |say| match say {
        Say::Page(_, event) => Say::Page(new, event),
        say => say,
    };
    let commit = json!({"oldTargetId": TARGET, "newTargetId": new});
    let events = vec![
        event(
            "requestWillBeSent",
            sent("1", 1.0, "GET", "https://a.example/old"),
        ),
        Say::Outer(created(new)),
        Say::Outer(json!({"method": "Target.didCommitProvisionalTarget", "params": commit})),
        Say::Outer(json!({"method": "Target.targetDestroyed", "params": {"targetId": TARGET}})),
        // The same number, but another request.
        on_new(event(
            "requestWillBeSent",
            sent("1", 2.0, "GET", "https://b.example/new"),
        )),
        on_new(finished("1", 2.1)),
        // From a target that is gone.
        finished("1", 3.0),
    ];
    let pretend = Pretend {
        events,
        ..Pretend::default()
    };
    let (report, heard) = watch(pretend, seconds(5)).await;
    let report = report.unwrap();
    let states: Vec<_> = report.requests.iter().map(|r| (r.state, r.ms)).collect();
    assert_eq!(states, [(State::Left, None), (State::Finished, Some(100))]);
    assert_eq!(report.counts.moved, 1);
    assert!(
        report
            .plain()
            .contains("The first requests after that may be missing")
    );
    assert!(heard.contains(&"page-8 Network.enable".into()));
    assert!(heard.contains(&"page-8 Network.disable".into()));
    assert!(!heard.contains(&"page-7 Network.disable".into()));
}

#[tokio::test(start_paused = true)]
async fn silence_is_not_the_same_as_no_requests() {
    let (report, _) = watch(Pretend::default(), seconds(5)).await;
    let report = report.unwrap();
    assert!(!report.heard);
    assert_eq!(report.unfamiliar, [""; 0]);
    let plain = report.plain();
    assert!(plain.contains("No network events received"), "{plain}");
    assert!(!plain.contains("0 requests"), "{plain}");
}

#[tokio::test(start_paused = true)]
async fn lets_go_on_every_way_out() {
    let goodbye = Some("_rpc_forwardDidClose:");
    // The tab does not open.
    let pretend = Pretend {
        opens: false,
        ..Pretend::default()
    };
    let (report, heard) = watch(pretend, seconds(5)).await;
    let error = report.unwrap_err().to_string();
    assert!(error.contains("did not open for reading"), "{error}");
    assert!(error.contains("The page may not allow it"), "{error}");
    assert_eq!(heard.last().map(String::as_str), goodbye);

    // The person stops it.
    let pretend = Pretend {
        events: traffic(),
        ..Pretend::default()
    };
    let (inspector, heard) = open(pretend.clone()).await;
    let mut inspector = inspector.unwrap();
    let stop = sleep(Duration::from_secs(2));
    let report = inspector
        .watch(3, &seconds(60), || {}, stop, pending())
        .await
        .unwrap();
    assert_eq!((report.ended, report.seconds), (Ended::Stopped, 2.0));
    assert_eq!(report.requests.len(), 4);
    assert_eq!(heard.lock().unwrap().last().map(String::as_str), goodbye);
    // The same connection still works.
    assert_eq!(inspector.tabs().await.unwrap().len(), 2);

    // The connection breaks, and what was heard stays.
    let closes = Pretend {
        closes: true,
        ..pretend
    };
    let (report, _) = watch(closes, seconds(60)).await;
    let report = report.unwrap();
    assert_eq!(report.ended, Ended::ConnectionLost);
    assert_eq!(report.requests.len(), 4);

    // Safari is closed.
    let app = dictionary([(APPLICATION, APP.into())]);
    let pretend = Pretend {
        events: vec![Say::Relay("_rpc_applicationDisconnected:", app)],
        ..Pretend::default()
    };
    let (report, _) = watch(pretend, seconds(60)).await;
    assert_eq!(report.unwrap().ended, Ended::SafariClosed);
}

#[tokio::test(start_paused = true)]
async fn says_what_to_do_when_it_cannot_begin() {
    let taken = Pretend {
        taken: true,
        ..Pretend::default()
    };
    let (report, heard) = watch(taken, seconds(5)).await;
    let error = report.unwrap_err().to_string();
    assert!(error.contains("another inspector"), "{error}");
    assert!(!heard.contains(&"_rpc_forwardSocketSetup:".into()));

    let none = Pretend {
        has_safari: false,
        ..Pretend::default()
    };
    let (inspector, _) = open(none).await;
    let error = inspector.unwrap().tabs().await.unwrap_err().to_string();
    assert!(
        error.contains("Open Safari") && error.contains("Advanced > Web Inspector"),
        "{error}"
    );

    let (inspector, _) = open(Pretend::default()).await;
    let mut inspector = inspector.unwrap();
    // A service worker is not a tab.
    for (number, time) in [(4, 5), (99, 5), (3, 601)] {
        assert!(
            inspector
                .watch(number, &seconds(time), || {}, pending(), pending())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn a_protected_safari_is_never_contacted() {
    for list in [["com.Apple.mobileSafari "], ["not an ID"]] {
        let connect = || -> Opening { panic!("connected") };
        assert!(
            Inspector::over(connect, list.map(String::from).to_vec())
                .await
                .is_err()
        );
    }
}

#[tokio::test(start_paused = true)]
async fn messages_that_cannot_be_used_are_counted() {
    let foreign = from_target(TARGET, &json!({"method": "Network.x", "params": {}}));
    let large = vec![0; 17 * 1024 * 1024];
    let events = vec![
        Say::Relay("_rpc_applicationSentData:", data("someone else", &foreign)),
        Say::Raw(framed(b"no property list")),
        Say::Raw(framed(&large)),
        event("requestWillBeSent", json!({"requestId": 5})),
        event(
            "requestWillBeSent",
            sent("1", 1.0, "GET", "https://a.example/a"),
        ),
        finished("1", 1.5),
    ];
    let pretend = Pretend {
        events,
        ..Pretend::default()
    };
    let (report, _) = watch(pretend, seconds(5)).await;
    let report = report.unwrap();
    assert_eq!((report.counts.unreadable, report.counts.too_large), (2, 1));
    assert_eq!(report.requests.len(), 1);
    assert_eq!(report.requests[0].state, State::Finished);
}

#[tokio::test(start_paused = true)]
async fn a_length_that_cannot_be_ends_the_connection() {
    for length in [0, u32::MAX] {
        let pretend = Pretend {
            events: vec![Say::Raw(length.to_be_bytes().to_vec())],
            ..Pretend::default()
        };
        let (report, _) = watch(pretend, seconds(5)).await;
        assert_eq!(report.unwrap().ended, Ended::ConnectionLost);
    }
}

#[tokio::test(start_paused = true)]
async fn keeps_only_so_many_requests_and_headers() {
    let headers: serde_json::Map<_, _> = (0..500)
        .map(|n| (format!("X-{n}"), Json::from("SECRET")))
        .collect();
    let mut events = Vec::new();
    for n in 0..2010 {
        let mut request = sent(&n.to_string(), 1.0, "GET", "https://a.example/a");
        if n == 0 {
            request["request"]["headers"] = headers.clone().into();
        }
        events.push(event("requestWillBeSent", request));
    }
    let pretend = Pretend {
        events,
        ..Pretend::default()
    };
    let (report, _) = watch(pretend, seconds(5)).await;
    let report = report.unwrap();
    assert_eq!((report.requests.len(), report.counts.not_kept), (2000, 10));
    assert_eq!(report.requests[0].request_headers.len(), 100);
}

#[tokio::test(start_paused = true)]
async fn says_why_a_body_is_missing() {
    let large = "x".repeat(2 * 1024 * 1024);
    let encoded = json!({"body": "eyJhIjoxfQ==", "base64Encoded": true});
    for (body, why) in [
        (
            json!({"body": large, "base64Encoded": false}),
            Some("too large to read"),
        ),
        (
            json!({"body": "<p>SECRET", "base64Encoded": false}),
            Some("not in a form that has names"),
        ),
        (json!({}), Some("Safari does not have it")),
        (encoded, None),
    ] {
        let pretend = Pretend {
            events: vec![
                event(
                    "requestWillBeSent",
                    sent("1", 1.0, "GET", "https://a.example/a"),
                ),
                received("1", 200),
                finished("1", 1.5),
            ],
            body,
            ..Pretend::default()
        };
        let asked = Asked {
            bodies: vec![String::new()],
            ..seconds(5)
        };
        let (report, _) = watch(pretend, asked).await;
        let report = report.unwrap();
        let body = report.requests[0].response_body.as_ref().unwrap();
        assert_eq!(body.missing.as_deref(), why);
        assert_eq!(body.fields.is_empty(), why.is_some());
        assert!(!report.plain().contains("SECRET"));
    }
}

#[tokio::test]
async fn ends_in_time_while_messages_keep_coming() {
    let mut one = framed(&binary(message("_rpc_other:", Dictionary::new())));
    one = one.repeat(50_000);
    let pretend = Pretend {
        events: vec![Say::Raw(one); 20],
        ..Pretend::default()
    };
    let began = std::time::Instant::now();
    let (report, _) = watch(pretend, seconds(1)).await;
    assert_eq!(report.unwrap().ended, Ended::TimeOver);
    assert!(began.elapsed() < Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn names_that_are_not_known_stop_nothing_and_are_listed() {
    let argument = dictionary([
        ("WIRSomethingNewKey", "SECRET".into()),
        ("kim@mail.example", "SECRET".into()),
        (APPLICATION, APP.into()),
    ]);
    let odd = dictionary([("WIROtherWrapperKey", "SECRET".into())]);
    let pretend = Pretend {
        events: vec![
            Say::Relay("_rpc_somethingNew:", argument),
            Say::Raw(framed(&binary(odd))),
            event(
                "requestWillBeSent",
                sent("1", 1.0, "GET", "https://a.example/a"),
            ),
            finished("1", 1.5),
        ],
        ..Pretend::default()
    };
    let (report, _) = watch(pretend, seconds(5)).await;
    let report = report.unwrap();
    assert_eq!(report.requests.len(), 1);
    assert_eq!(
        report.unfamiliar,
        [
            "(not a plain name)",
            "WIROtherWrapperKey",
            "WIRSomethingNewKey",
            "_rpc_somethingNew:"
        ]
    );
    let out = report.plain() + &report.json();
    assert!(!out.contains("SECRET") && !out.contains("kim@"), "{out}");
}

#[tokio::test(start_paused = true)]
async fn small_answers_have_no_exact_size() {
    for (bytes, shown) in [(1, None), (999, None), (1000, Some(1000))] {
        let sizes = json!({"requestId": "1", "dataLength": bytes, "encodedDataLength": bytes});
        let mut end = json!({"requestId": "1", "timestamp": 1.5});
        // The iPhone can say it in two places.
        if bytes == 999 {
            end["metrics"] = json!({
                "responseBodyBytesReceived": bytes, "responseBodyDecodedSize": bytes,
            });
        }
        let pretend = Pretend {
            events: vec![
                event(
                    "requestWillBeSent",
                    sent("1", 1.0, "GET", "https://a.example/a"),
                ),
                event("dataReceived", sizes),
                event("loadingFinished", end),
            ],
            ..Pretend::default()
        };
        let (report, _) = watch(pretend, seconds(5)).await;
        let report = report.unwrap();
        let request = &report.requests[0];
        assert_eq!((request.bytes, request.body_bytes), (shown, shown));
        assert_eq!(request.under_1_kb, shown.is_none());
        let end = if shown.is_some() {
            "1.0 KB."
        } else {
            "under 1 KB."
        };
        assert!(request.to_string().ends_with(end), "{request}");
    }
}

pub(crate) mod recording;
