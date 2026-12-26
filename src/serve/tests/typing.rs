//! Text by the number of a screen that the agent read, without a picture.

use super::{
    batch::{message_field, name_step, type_step},
    *,
};
use crate::control::tree::{Orientation, RawElement, RawTree};

const TEXT: &str = "zebraquagga";
const CONFIRMED: &str = "read afterwards, and all of the text is there";

async fn chat() -> Server {
    let server = start(Fake::default()).await;
    server.phone.shows(message_field(""));
    server
}

fn keys(server: &Server) -> usize {
    let actions = server.phone.actions();
    actions.iter().filter(|a| a.starts_with("key")).count()
}

/// The field shows this once the keys have arrived.
async fn call_and_show(server: &Server, tool: &str, order: Value, shown: RawTree) -> Value {
    let writes = async {
        while keys(server) < TEXT.len() {
            sleep(Duration::from_millis(5)).await;
        }
        server.phone.shows(shown);
        std::future::pending::<()>().await;
    };
    tokio::select! {
        answer = result(server.call(tool, order)) => answer,
        () = writes => unreachable!(),
    }
}

#[tokio::test]
async fn an_agent_types_by_the_number_of_a_screen_and_hears_that_it_is_there() {
    let server = chat().await;
    let order = json!({ "text": TEXT, "screen": read_now(&server).await, "answer": "text" });
    let typed = call_and_show(&server, "iphone_enter_text", order, message_field(TEXT)).await;
    let report = &typed["structuredContent"];
    assert_eq!(report["outcome"], "sent", "{typed}");
    let detail = report["detail"].as_str().unwrap();
    assert!(detail.contains(CONFIRMED), "{detail}");
    assert!(!typed.to_string().contains(TEXT), "{typed}");
    assert_eq!((server.phone.looks(), images(&typed)), (0, 0));
    // The answer has the number for the next one.
    assert!(!screen_in(&typed).is_empty());
    let log = logged_actions(&server.store, "iphone_enter_text", "sent").await;
    assert!(!log.contains(TEXT), "{log}");
}

/// As the tool says: tap the field by its name, and type on the screen from that answer.
#[tokio::test]
async fn the_answer_to_a_tap_has_the_number_to_type_on() {
    let server = start(Fake::default()).await;
    let mut before = upright("");
    before.elements.truncate(1);
    before.elements[0].traits = Some(1 << 18);
    server.phone.shows(before);
    let tap = json!({ "name": "Message", "screen": read_now(&server).await, "answer": "text" });
    let gets_the_cursor = async {
        while server.phone.actions().is_empty() {
            sleep(Duration::from_millis(5)).await;
        }
        server.phone.shows(upright(""));
        std::future::pending::<()>().await;
    };
    let tapped = tokio::select! {
        answer = result(server.call("iphone_tap", tap)) => answer,
        () = gets_the_cursor => unreachable!(),
    };
    assert_eq!(tapped["structuredContent"]["outcome"], "sent", "{tapped}");
    let order = json!({ "text": TEXT, "screen": screen_in(&tapped), "answer": "text" });
    let typed = call_and_show(&server, "iphone_enter_text", order, upright(TEXT)).await;
    let report = &typed["structuredContent"];
    assert_eq!(report["outcome"], "sent", "{typed}");
    assert!(typed.to_string().contains(CONFIRMED), "{typed}");
    assert_eq!(server.phone.looks(), 0);
}

#[tokio::test]
async fn a_number_from_before_the_owner_had_control_does_not_count() {
    let server = chat().await;
    let order = json!({ "text": TEXT, "screen": read_now(&server).await });
    server.store.update(state::State::take).unwrap();
    server.store.update(state::State::give).unwrap();
    let refused = result(server.call("iphone_enter_text", order)).await;
    assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
    server.assert_untouched();
}

#[tokio::test]
async fn an_agent_hears_when_the_field_has_another_text_or_none() {
    for shown in ["", "zebraquaggas"] {
        let server = chat().await;
        let order = json!({ "text": TEXT, "screen": read_now(&server).await, "answer": "nothing" });
        let typed = call_and_show(&server, "iphone_enter_text", order, message_field(shown)).await;
        let report = &typed["structuredContent"];
        assert_ne!(report["outcome"], "not_sent", "{typed}");
        let detail = report["detail"].as_str().unwrap();
        assert!(!detail.contains(CONFIRMED), "{detail}");
        assert!(!detail.contains(shown) || shown.is_empty(), "{detail}");
    }
}

#[tokio::test]
async fn a_text_by_reading_only_goes_where_the_agent_saw_the_cursor() {
    let password = || {
        let mut tree = message_field("");
        tree.elements[0].name = Some("Password".into());
        tree
    };
    let no_cursor = || {
        let mut tree = message_field("");
        tree.elements[0].traits = Some(1 << 18);
        tree
    };
    let unclear = || {
        let mut tree = message_field("");
        tree.elements[0].name = None;
        tree
    };
    for (tree, why) in [
        (password(), "hides its text"),
        (unclear(), "ask the user to type there"),
        (no_cursor(), "tap one by its name"),
    ] {
        let server = start(Fake::default()).await;
        server.phone.shows(tree);
        let order = json!({ "text": TEXT, "screen": read_now(&server).await });
        let refused = result(server.call("iphone_enter_text", order)).await;
        assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
        assert!(!refused.to_string().contains("picture"), "{refused}");
        assert!(refused.to_string().contains(why), "{refused}");
        server.assert_untouched();
    }
}

#[tokio::test]
async fn a_text_for_another_screen_is_not_typed_and_the_new_one_comes_back() {
    let server = chat().await;
    let screen = read_now(&server).await;
    let mut next = message_field("");
    next.elements.push(RawElement {
        name: Some("Delete everything?".into()),
        frame: Some([20.0, 100.0, 350.0, 40.0]),
        traits: Some(1 << 6),
        ..RawElement::default()
    });
    server.phone.shows(next);
    let order = |screen: &str| json!({ "text": TEXT, "screen": screen, "answer": "nothing" });
    let changed = result(server.call("iphone_enter_text", order(&screen))).await;
    let report = &changed["structuredContent"];
    assert_eq!(report["outcome"], "not_sent", "{changed}");
    let detail = report["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("nothing was typed") && detail.contains("Delete everything?"),
        "{detail}"
    );
    assert!(detail.contains(crate::elements::NOTE), "{detail}");
    server.assert_untouched();

    // Its number counts, but only for who got it.
    let screen = screen_in(&changed);
    let (_, other) = connect(&server.store, Rights::ALL, &server.site.resource());
    let read = server.call_as(Some(&other.access), "iphone_read_screen", json!({}));
    assert_ne!(result(read).await["isError"], true);
    let theirs = server.call_as(Some(&other.access), "iphone_enter_text", order(&screen));
    let theirs = result(theirs).await;
    assert_eq!(theirs["structuredContent"]["outcome"], "not_sent");
    assert!(theirs.to_string().contains("last 8"), "{theirs}");
    server.assert_untouched();
    let typed = result(server.call("iphone_enter_text", order(&screen))).await;
    assert_ne!(typed["structuredContent"]["outcome"], "not_sent", "{typed}");
    assert_eq!(keys(&server), TEXT.len());

    // Once something was sent, it takes a new reading.
    let again = result(server.call("iphone_enter_text", order(&screen))).await;
    assert_eq!(again["structuredContent"]["outcome"], "not_sent", "{again}");
    assert_eq!(keys(&server), TEXT.len());
    log_ends_with(&server.store, "iphone_enter_text", "not_sent").await;
    // Refusals have a file of their own.
    let log = json!(journal::read(&server.store, usize::MAX).unwrap()).to_string();
    assert!(!log.contains("Delete") && !log.contains(TEXT), "{log}");
}

#[tokio::test]
async fn a_text_needs_one_of_the_two_numbers() {
    let server = chat().await;
    let (screen, capture) = (read_now(&server).await, server.look().await);
    for (order, why) in [
        (json!({ "text": "a" }), "iphone_read_screen"),
        (
            json!({ "text": "a", "keyboard": "english" }),
            "iphone_read_screen",
        ),
        (
            json!({ "text": "a", "keyboard": "english", "screen": screen, "capture": capture }),
            "not both",
        ),
        (json!({ "text": "a", "capture": capture }), "`keyboard`"),
    ] {
        let refused = result(server.call("iphone_enter_text", order)).await;
        let report = &refused["structuredContent"];
        assert_eq!(report["outcome"], "not_sent", "{refused}");
        assert!(
            report["detail"].as_str().unwrap().contains(why),
            "{refused}"
        );
    }
    server.assert_untouched();
}

#[tokio::test]
async fn a_text_by_reading_needs_both_permissions_and_no_protected_app() {
    let server = chat().await;
    let screen = read_now(&server).await;
    let control = Rights {
        read: false,
        control: true,
    };
    let (_, tokens) = connect(&server.store, control, &server.site.resource());
    let order = json!({ "text": TEXT, "screen": screen });
    let blind = server.call_as(Some(&tokens.access), "iphone_enter_text", order.clone());
    let blind = result(blind).await;
    assert_eq!(
        blind["structuredContent"]["detail"],
        access::NO_PERMISSION,
        "{blind}"
    );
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
        for is_late in [false, true] {
            let server = chat().await;
            let order = json!({ "text": TEXT, "screen": read_now(&server).await });
            let store = server.store.clone();
            let change = move || store.update(change).unwrap();
            if is_late {
                server.phone.before_input(change);
            } else {
                server.phone.after_reading(change);
            }
            let refused = result(server.call("iphone_enter_text", order)).await;
            assert_eq!(server.phone.actions(), [""; 0], "{refused}");
            assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
        }
    }
    server
        .store
        .update(|s| {
            s.protected.insert(APP.into());
        })
        .unwrap();
    let refused = result(server.call("iphone_enter_text", order)).await;
    assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
    assert!(!refused.to_string().contains("Message"), "{refused}");
    server.assert_untouched();
}

/// What a tap by name needs: which way the iPhone is turned, and nothing in the same place.
fn upright(text: &str) -> RawTree {
    let mut tree = message_field(text);
    tree.orientation = Some(Orientation::Portrait);
    for (i, key) in (0u8..).zip(&mut tree.elements[1..]) {
        key.frame = Some([40.0 * f64::from(i), 700.0, 30.0, 40.0]);
    }
    tree
}

#[tokio::test]
async fn a_batch_of_names_types_without_a_picture() {
    let server = start(Fake::default()).await;
    server.phone.shows(upright(""));
    read_now(&server).await;
    let steps = json!([name_step("Message"), type_step(TEXT)]);
    let order = json!({ "steps": steps, "answer": "text" });
    let done = call_and_show(&server, "iphone_batch", order, upright(TEXT)).await;
    let report = &done["structuredContent"];
    assert_eq!(report["outcome"], "sent", "{done}");
    assert_eq!(report["done"], 2);
    assert_eq!((server.phone.looks(), images(&done)), (0, 0));
}

#[tokio::test]
async fn a_batch_without_a_picture_has_no_points_and_begins_with_a_name() {
    let server = start(Fake::default()).await;
    server.phone.shows(upright(""));
    read_now(&server).await;
    let point = json!({ "action": "tap", "x": 0.5, "y": 0.5 });
    let scroll = json!({ "action": "scroll", "direction": "down" });
    let into = json!({ "action": "type", "text": "a", "name": "Message" });
    for steps in [
        json!([point]),
        json!([name_step("Message"), scroll]),
        json!([{ "action": "home" }, scroll]),
        json!([name_step("Message"), { "action": "if_name", "name": "To", "then": [point] }]),
        json!([
            name_step("Message"),
            { "action": "repeat_until_name", "name": "To", "steps": [scroll] },
        ]),
        json!([into]),
        json!([{ "action": "pause", "seconds": 0 }, into]),
    ] {
        let refused = result(server.call("iphone_batch", json!({ "steps": steps }))).await;
        assert_eq!(refused["structuredContent"]["outcome"], "not_sent");
        assert!(
            refused.to_string().contains("without `capture`"),
            "{refused}"
        );
    }
    server.assert_untouched();
}
