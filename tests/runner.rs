//! Runs the runner backend against a fake WebDriverAgent.

use orchardhand::{
    phone::{Error, Phone, Point, Reach},
    runner::{Runner, RunnerAt},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::mpsc,
};

/// Serves `reply(path)` and reports each request as (path, body).
async fn fake(
    reply: fn(&str) -> (u16, Value),
) -> (Runner, mpsc::UnboundedReceiver<(String, Value)>) {
    let (at, requests) = server(move |path| Some(reply(path))).await;
    (at.reach().await.unwrap(), requests)
}

/// None closes the connection after receiving the whole request.
async fn server(
    mut reply: impl FnMut(&str) -> Option<(u16, Value)> + Send + 'static,
) -> (RunnerAt, mpsc::UnboundedReceiver<(String, Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let (seen, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let mut stream = BufReader::new(listener.accept().await.unwrap().0);
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let path = line.split(' ').nth(1).unwrap().to_owned();
            let mut length = 0;
            loop {
                let mut header = String::new();
                stream.read_line(&mut header).await.unwrap();
                if header.trim().is_empty() {
                    break;
                }
                let header = header.to_lowercase();
                if let Some(n) = header.strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            stream.read_exact(&mut body).await.unwrap();
            let response = reply(&path);
            // Recorded before answering, so a finished call is always visible.
            let _ = seen.send((path, serde_json::from_slice(&body).unwrap_or(Value::Null)));
            let Some((status, answer)) = response else {
                continue;
            };
            let location = if matches!(status, 307 | 308) {
                "Location: /session/s2/wda/keys\r\n"
            } else {
                ""
            };
            let answer = answer.to_string();
            let response = format!(
                "HTTP/1.1 {status} X\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (RunnerAt(url), requests)
}

fn healthy(path: &str) -> (u16, Value) {
    let value = match path {
        "/status" => json!({ "ready": true, "os": { "version": "27.0" } }),
        "/wda/screen" => json!({ "screenSize": { "width": 400, "height": 800 } }),
        "/session" => json!({ "sessionId": "s1", "capabilities": {} }),
        "/screenshot" => json!("iVBORw=="),
        "/source?format=json" => json!({
            "type": "Application", "label": "Demo", "isVisible": "1",
            "rect": { "x": 0, "y": 0, "width": 400, "height": 800 },
            "children": [
                { "type": "Button", "label": "OK", "isVisible": "1",
                  "rect": { "x": 100, "y": 200, "width": 200, "height": 40 } },
                { "type": "Button", "label": "Hidden", "isVisible": "0",
                  "rect": { "x": 0, "y": 0, "width": 10, "height": 10 } },
                { "type": "Cell", "label": "Below the fold", "isVisible": "1",
                  "rect": { "x": 0, "y": 900, "width": 400, "height": 40 } },
                { "type": "Other", "label": null, "isVisible": "1",
                  "rect": { "x": 0, "y": 0, "width": 10, "height": 10 } },
            ],
        }),
        _ => Value::Null,
    };
    (200, json!({ "value": value, "sessionId": null }))
}

#[tokio::test]
async fn reads_status_and_screenshot() {
    let (mut phone, _) = fake(healthy).await;
    assert_eq!(phone.status().await.unwrap(), "ready (runner, iOS 27.0)");
    assert_eq!(phone.screenshot().await.unwrap(), b"\x89PNG");
}

#[tokio::test]
async fn reads_only_visible_labelled_elements_on_screen() {
    let (mut phone, _) = fake(healthy).await;
    let screen: Vec<String> = phone
        .read()
        .await
        .unwrap()
        .iter()
        .map(|n| n.to_string())
        .collect();
    assert_eq!(
        screen,
        [
            r#"0.500 0.500 Application "Demo""#,
            r#"0.500 0.275 Button "OK""#
        ]
    );
}

#[tokio::test]
async fn taps_in_points_and_types_in_one_session() {
    let (mut phone, mut requests) = fake(healthy).await;
    phone.tap(Point::new(0.5, 0.25).unwrap()).await.unwrap();
    phone.type_text("안녕").await.unwrap();
    let mut seen = Vec::new();
    while let Ok(request) = requests.try_recv() {
        seen.push(request);
    }
    let paths: Vec<&str> = seen.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/wda/screen",
            "/session",
            "/session/s1/wda/tap",
            "/session/s1/wda/keys"
        ]
    );
    assert_eq!(seen[2].1, json!({ "x": 200.0, "y": 200.0 }));
    assert_eq!(seen[3].1, json!({ "value": ["안녕"] }));
}

#[tokio::test]
async fn reports_what_the_runner_said_went_wrong() {
    let (mut phone, _) = fake(|_| {
        (
            500,
            json!({ "value": { "error": "unknown error", "message": "screen is locked" } }),
        )
    })
    .await;
    let error = phone.screenshot().await.unwrap_err();
    assert!(
        matches!(&error, Error::Device(m) if m == "screen is locked"),
        "{error}"
    );
}

#[tokio::test]
async fn connection_errors_do_not_reveal_the_address() {
    let port = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut phone = Runner::new(&format!("http://127.0.0.1:{port}")).unwrap();
    let error = phone.status().await.unwrap_err();
    assert!(matches!(error, Error::Connect(_)));
    assert!(!error.to_string().contains(&port.to_string()), "{error}");
}

#[tokio::test]
async fn an_action_that_may_have_happened_is_uncertain_and_never_repeated() {
    // The runner reports a failure for the tap itself.
    let (mut phone, mut requests) = fake(|path| {
        if path.ends_with("/tap") {
            (
                500,
                json!({ "value": { "error": "timeout", "message": "slow" } }),
            )
        } else {
            healthy(path)
        }
    })
    .await;
    let error = phone.tap(Point::new(0.5, 0.5).unwrap()).await.unwrap_err();
    assert!(matches!(error, Error::Uncertain(_)), "{error}");
    let mut taps = 0;
    while let Ok((path, _)) = requests.try_recv() {
        taps += usize::from(path.ends_with("/tap"));
    }
    assert_eq!(taps, 1);
}

#[tokio::test]
async fn an_action_whose_preparation_failed_was_not_sent() {
    let (mut phone, _) = fake(|path| match path {
        "/session" => (
            500,
            json!({ "value": { "error": "x", "message": "no session" } }),
        ),
        path => healthy(path),
    })
    .await;
    let error = phone.type_text("hi").await.unwrap_err();
    assert!(matches!(error, Error::Device(_)), "{error}");
}

#[tokio::test]
async fn an_answer_lost_on_the_way_back_is_uncertain() {
    let (at, mut requests) = server(|path| (!path.ends_with("/tap")).then(|| healthy(path))).await;
    let mut phone = at.reach().await.unwrap();
    let error = phone.tap(Point::new(0.5, 0.5).unwrap()).await.unwrap_err();
    assert!(matches!(error, Error::Uncertain(_)), "{error}");
    assert_eq!(requests.try_recv().unwrap().0, "/wda/screen");
    assert_eq!(requests.try_recv().unwrap().0, "/session");
    assert_eq!(requests.try_recv().unwrap().0, "/session/s1/wda/tap");
    assert!(requests.try_recv().is_err());
}

#[tokio::test]
async fn a_new_session_receives_only_the_new_input() {
    let keys = "/session/s1/wda/keys";
    for (during, status) in [
        ("/session", None),
        (keys, None),
        (keys, Some(307)),
        (keys, Some(308)),
    ] {
        let mut first = true;
        let (at, mut requests) = server(move |path| {
            if first && path == during {
                first = false;
                return status.map(|code| (code, Value::Null));
            }
            if !first && path == "/session" {
                return Some((200, json!({"value": {"sessionId": "s2"}})));
            }
            Some(healthy(path))
        })
        .await;
        let mut phone = at.reach().await.unwrap();
        let error = phone.type_text("old").await.unwrap_err();
        assert_eq!(matches!(error, Error::Uncertain(_)), during == keys);
        drop(phone);
        let mut next = at.reach().await.unwrap();
        next.type_text("new").await.unwrap();

        let session = (
            "/session".to_owned(),
            json!({"capabilities": {"alwaysMatch": {}}}),
        );
        assert_eq!(requests.try_recv().unwrap(), session);
        if during == keys {
            assert_eq!(
                requests.try_recv().unwrap(),
                (during.into(), json!({"value": ["old"]}))
            );
        }
        assert_eq!(requests.try_recv().unwrap(), session);
        assert_eq!(
            requests.try_recv().unwrap(),
            ("/session/s2/wda/keys".into(), json!({"value": ["new"]}))
        );
        assert!(requests.try_recv().is_err());
    }
}
