//! A pretend home computer answers one question for an agent (#166).
//! Only the trusted side has a read credential and talks to the test server.

use super::*;
use crate::control::Link;

/// The status call reports the current link immediately, even during startup.
async fn after_first_attempt(phone: Fake) -> Server {
    let store = temporary();
    let desk = desk_for(&phone, store.clone());
    timeout(Duration::from_secs(15), async {
        let control = loop {
            if let Some(control) = desk.control() {
                break control;
            }
            tokio::task::yield_now().await;
        };
        let mut link = control.current_link();
        link.wait_for(|state| matches!(state, Link::Up | Link::Down { .. }))
            .await
            .unwrap();
    })
    .await
    .expect("the fake did not finish its first connection attempt");
    start_at(phone, tailnet::allow, store, desk, None).await
}

fn reader(server: &Server) -> (String, Tokens) {
    let rights = Rights {
        read: true,
        control: false,
    };
    connect(&server.store, rights, &server.site.resource())
}

/// The command is fixed. Its entire input is an empty JSON object.
/// Build a fresh reply so no text from the server reaches the caller.
async fn check(server: &Server, access: &str, input: &[u8]) -> Value {
    if input.len() > 64 || serde_json::from_slice::<Value>(input).ok() != Some(json!({})) {
        return json!({"error": "invalid_request"});
    }
    let request = server.call_as(Some(access), "iphone_status", json!({}));
    answer(connection(request)).await
}

async fn answer(probe: impl std::future::Future<Output = Option<bool>>) -> Value {
    match timeout(Duration::from_secs(15), probe).await {
        Ok(Some(value)) => json!({"connected": value}),
        _ => json!({"error": "unavailable"}),
    }
}

async fn connection(request: reqwest::RequestBuilder) -> Option<bool> {
    let response = request.send().await.ok()?.error_for_status().ok()?;
    let body = response.text().await.ok()?;
    let reply = rpc_message(&body)?;
    connected(&reply)
}

fn connected(reply: &Value) -> Option<bool> {
    let result = &reply["result"];
    if reply["id"] != 1 || reply.get("error").is_some() || result["isError"] != false {
        return None;
    }
    result["structuredContent"]["iphone"]["connected"].as_bool()
}

#[tokio::test(start_paused = true)]
async fn a_silent_server_gives_no_answer_after_fifteen_seconds() {
    let start = tokio::time::Instant::now();
    let reply = answer(std::future::pending()).await;
    assert_eq!(start.elapsed(), Duration::from_secs(15));
    assert_eq!(reply, json!({"error":"unavailable"}));
}

#[test]
fn a_message_or_an_error_cannot_stand_in_for_a_connection() {
    let mut reply = json!({"id":1,"result":{
        "isError":false,
        "content":[{"text":"connected"}],
        "structuredContent":{"iphone":{"connected":"true"}}
    }});
    assert_eq!(connected(&reply), None);
    reply["result"]["structuredContent"]["iphone"]["connected"] = json!(true);
    reply["result"]["isError"] = json!(true);
    assert_eq!(connected(&reply), None);
}

#[tokio::test]
async fn only_the_connection_bit_leaves_the_home_computer() {
    let server = after_first_attempt(Fake::default()).await;
    let (id, tokens) = reader(&server);
    let ask = async |input: &[u8]| check(&server, &tokens.access, input).await;

    for input in [
        "",
        "[]",
        "{}{}",
        r#"{"arguments":{}}"#,
        r#"{"name":"iphone_screenshot"}"#,
    ] {
        assert_eq!(
            ask(input.as_bytes()).await,
            json!({"error":"invalid_request"})
        );
    }
    assert!(journal::read(&server.store, 10).unwrap().is_empty());

    // Even a locked iPhone can be connected. Do not pass on the lock or battery state.
    server.phone.show(Front::Locked);
    server.phone.power(Power {
        percent: Some(12),
        charging: Some(false),
    });
    assert_eq!(ask(b"{}\n").await, json!({"connected":true}));
    log_ends_with(&server.store, "iphone_status", "ok").await;
    let entries = journal::read(&server.store, 10).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].times, 1);
    assert!(entries[0].connection == id);

    let unavailable = json!({"error":"unavailable"});
    server.store.update(|s| s.take()).unwrap();
    assert_eq!(ask(b"{}").await, unavailable);
    server.store.update(|s| s.give()).unwrap();
    assert_eq!(ask(b"{}").await, json!({"connected":true}));
    server.store.update(|s| s.connections.remove(&id)).unwrap();
    assert_eq!(ask(b"{}").await, unavailable);
    assert_eq!(server.phone.looks(), 0);
    server.assert_untouched();
}

#[tokio::test]
async fn losing_the_phone_and_refusing_the_caller_are_different() {
    let offline = after_first_attempt(Fake::with(Trouble::Unreachable)).await;
    let (_, tokens) = reader(&offline);
    assert_eq!(
        check(&offline, &tokens.access, b"{}").await,
        json!({"connected":false})
    );

    // As in hangs_up_on_anyone_outside_the_tailnet, loopback stands in for a LAN peer.
    let outside = start_with(Fake::default(), |peer, _| tailnet::in_range(peer)).await;
    let (_, tokens) = reader(&outside);
    assert_eq!(
        check(&outside, &tokens.access, b"{}").await,
        json!({"error":"unavailable"})
    );
    assert!(journal::read(&outside.store, 10).unwrap().is_empty());
}
