//! How long requests take, and how often they ask what is in front.

use base64::{Engine, prelude::BASE64_STANDARD};

use super::{
    commands::{address, both, folder},
    timing::Times,
    *,
};
use crate::{
    cli::{
        answer::{Ending, Request},
        keeper,
    },
    fake::Pace,
};

const fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// Close to what was measured on a real iPhone over a relayed connection.
const SLOW_LINK: Pace = Pace {
    front: ms(1000),
    ready: ms(1200),
    touch: ms(5),
    launch: ms(400),
    picture: ms(1600),
    change: ms(170),
    settle: ms(400),
};
/// The same iPhone when it answers quickly.
pub(super) const FAST_LINK: Pace = Pace {
    front: ms(250),
    ready: ms(700),
    ..SLOW_LINK
};

fn seven_taps(capture: u64, show: bool) -> Value {
    let steps: Vec<_> = (1..=7)
        .map(|i| json!({ "action": "tap", "x": 0.1 * f64::from(i), "y": 0.8 }))
        .collect();
    json!({ "steps": steps, "capture": capture, "show": show })
}

/// Prints a table. For a person who compares two versions:
/// `cargo test --release --lib how_long -- --ignored --nocapture`
#[tokio::test]
#[ignore = "takes a minute and checks nothing"]
async fn how_long_requests_take() {
    // Drawing the first picture takes seconds in a debug build.
    crate::fake::full_size();
    // Most of it is waiting, so they do not slow each other down.
    let tables = tokio::join!(
        table("slow link", SLOW_LINK, false),
        table("slow link, protected apps", SLOW_LINK, true),
        table("fast link", FAST_LINK, false),
        table("fast link, protected apps", FAST_LINK, true),
    );
    println!("{}{}{}{}", tables.0, tables.1, tables.2, tables.3);
}

async fn table(title: &str, pace: Pace, protects: bool) -> String {
    let server = start(Fake::at_pace(pace)).await;
    if !protects {
        server.store.update(|s| s.protected.clear()).unwrap();
    }
    let mut table = format!("\n{title}\n");
    for name in [
        "status",
        "open",
        "screenshot",
        "small",
        "batch",
        "batch again",
        "tap",
    ] {
        let (tool, arguments) = match name {
            "status" => ("iphone_status", json!({})),
            "open" => ("iphone_open_app", open_app()),
            "screenshot" => ("iphone_screenshot", json!({})),
            "small" => ("iphone_screenshot", json!({ "small": true })),
            "tap" => {
                let capture = server.look().await;
                let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
                ("iphone_tap", tap)
            }
            _ => ("iphone_batch", seven_taps(server.look().await, true)),
        };
        let asked = server.phone.questions();
        let began = std::time::Instant::now();
        let answer = result(server.call(tool, arguments)).await;
        let took = began.elapsed().as_millis();
        let asked = server.phone.questions() - asked;
        let size = answer.to_string().len() / 1024;
        let time = match &answer["structuredContent"]["time"] {
            Value::Null => {
                answer["content"].as_array().unwrap().last().unwrap()["text"].to_string()
            }
            time => time.to_string(),
        };
        table += &format!("{name:12} {took:5} ms, {asked:2} questions, {size:5} KB: {time}\n");
    }
    table
}

/// As slow as nothing, but with pictures of a real size.
const AT_ONCE: Pace = Pace {
    front: ms(0),
    ready: ms(0),
    touch: ms(0),
    launch: ms(0),
    picture: ms(0),
    change: ms(0),
    settle: ms(0),
};

#[tokio::test]
async fn an_answer_says_how_long_it_took_and_nothing_else() {
    let server = start(Fake::at_pace(AT_ONCE)).await;
    let is_total = |line: &Value| {
        let line = line["text"].as_str().unwrap();
        let ms = line
            .strip_prefix("Time: ")
            .and_then(|l| l.strip_suffix(" ms"));
        ms.is_some_and(|ms| ms.parse::<u64>().is_ok())
    };
    let look = result(server.call("iphone_screenshot", json!({}))).await;
    assert!(is_total(&look["content"][2]), "{}", look["content"][2]);
    let status = result(server.call("iphone_status", json!({}))).await;
    let line = status["content"].as_array().unwrap().last().unwrap();
    assert!(is_total(line), "{line}");
    let batch = result(server.call("iphone_batch", seven_taps(1, true))).await;
    let time = batch["structuredContent"]["time"].as_object().unwrap();
    assert!(time.len() == 1 && time["total"].is_u64(), "{time:?}");
}

#[tokio::test]
async fn the_desk_knows_where_the_time_went() {
    let pace = Pace {
        front: ms(60),
        picture: ms(120),
        ..AT_ONCE
    };
    let desk = desk_for(&Fake::at_pace(pace), Switch::default());
    let look = desk.submit_timed(caller(), Order::Screenshot, None, None);
    let (Answer::View(view), times) = look.await else {
        panic!()
    };
    assert!(times.front >= 60 && times.picture >= 120, "{times:?}");
    let tap = |i| Move::Tap {
        at: Point::new(0.1 * f64::from(i), 0.8).unwrap(),
        press: Press::Once,
    };
    let batch = Order::Batch {
        steps: (1..=7).map(tap).collect(),
        capture: Some(view.capture),
        then: Then::Picture,
    };
    let (_, times) = desk.submit_timed(caller(), batch, None, None).await;
    assert!(times.front >= 60 && times.picture >= 120, "{times:?}");
    // A finger is down for 50 ms.
    assert!(times.input >= 7 * 50 && times.wait > 0, "{times:?}");
    let Times {
        total,
        queue,
        front,
        ready,
        input,
        wait,
        picture,
        shrink,
        other,
    } = times;
    let parts = queue + front + ready + input + wait + picture + shrink + other;
    assert!(parts <= total && parts * 10 > total * 8, "{times:?}");
}

#[tokio::test]
async fn a_picture_is_small_enough_to_send_quickly() {
    let server = start(Fake::at_pace(AT_ONCE)).await;
    let look = result(server.call("iphone_screenshot", json!({}))).await;
    let png = BASE64_STANDARD
        .decode(look["content"][0]["data"].as_str().unwrap())
        .unwrap();
    // Width and height are at the start of every PNG.
    let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    assert_eq!((number(16), number(20)), (603, 1311));
    assert!(png.len() < crate::fake::full_size().len());
    // One pixel for each point.
    let small = result(server.call("iphone_screenshot", json!({ "small": true }))).await;
    let small = small["content"][0]["data"].as_str().unwrap();
    assert!(small.len() < BASE64_STANDARD.encode(&png).len() * 2 / 3);
    let png = BASE64_STANDARD.decode(small).unwrap();
    let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    assert_eq!((number(16), number(20)), (402, 874));
}

/// Only then the desk looks at the rules for the last time.
#[tokio::test]
async fn the_desk_makes_pictures_smaller() {
    let desk = desk_for(&Fake::at_pace(AT_ONCE), Switch::default());
    let look = desk.submit_timed(caller(), Order::Screenshot, Some(960), None);
    let (Answer::View(view), times) = look.await else {
        panic!()
    };
    let number = |at: usize| u32::from_be_bytes(view.png[at..at + 4].try_into().unwrap());
    assert_eq!((number(16), number(20)), (402, 874));
    assert!(times.shrink > 0, "{times:?}");
}

/// What comes after an app was opened does not have to wait for it.
#[tokio::test]
async fn gets_ready_while_an_app_opens() {
    let pace = Pace {
        front: ms(300),
        ready: ms(300),
        ..AT_ONCE
    };
    for is_protecting in [true, false] {
        let server = start(Fake::at_pace(pace)).await;
        if !is_protecting {
            server.store.update(|s| s.protected.clear()).unwrap();
        }
        let open = result(server.call("iphone_open_app", open_app())).await;
        assert_eq!(server.phone.preparations(), 1);
        assert!(server.phone.asked_while_getting_ready() > 0);
        let capture = open["structuredContent"]["capture"].as_u64().unwrap();
        let batch = result(server.call("iphone_batch", seven_taps(capture, false))).await;
        assert_eq!(batch["structuredContent"]["outcome"], "sent");
        assert_eq!(server.phone.preparations(), 1, "it was ready already");
    }
}

/// The same as for a picture: not while the screen still changes.
#[tokio::test]
async fn text_after_a_tap_is_read_when_the_screen_is_still() {
    let pace = Pace {
        change: ms(300),
        settle: ms(300),
        ..AT_ONCE
    };
    let phone = Fake::at_pace(pace);
    phone.shows(keypad_tree());
    let server = start(phone).await;
    let screen = read_now(&server).await;
    // What it says once it is drawn.
    let mut later = keypad_tree();
    later.elements[2].name = Some("Later".into());
    let (tap, ()) = tokio::join!(
        result(server.call(
            "iphone_tap",
            json!({ "name": "Secret plan", "screen": screen, "answer": "text" })
        )),
        async {
            wait_while!(!server.phone.actions().iter().any(|a| a.starts_with("up")));
            sleep(ms(350)).await;
            server.phone.shows(later);
        }
    );
    let text = read_after(&tap).unwrap_or_else(|| panic!("{tap}"));
    assert!(text.contains("Later"), "{text}");
    // Also when it was read a second time.
    assert_belongs_to_who_asked(&server, &tap, "Later").await;
}

/// Getting ready shows on the iPhone, so it only happens for something.
#[tokio::test]
async fn an_app_at_the_end_of_a_batch_is_opened_without_getting_ready() {
    for (show, more) in [(false, false), (true, false), (false, true)] {
        let server = start(Fake::default()).await;
        server.store.update(|s| s.protected.clear()).unwrap();
        let mut steps = vec![json!({ "action": "open_app", "app": APP })];
        if more {
            steps.push(json!({ "action": "pause", "seconds": 0.1 }));
        }
        let batch = json!({ "steps": steps, "show": show });
        let done = result(server.call("iphone_batch", batch)).await;
        assert_eq!(done["structuredContent"]["outcome"], "sent", "{done}");
        assert_eq!(server.phone.is_ready(), show || more, "{show} {more}");
    }
}

/// Each of these takes about a second on a real iPhone.
#[tokio::test]
async fn asks_what_is_in_front_only_as_often_as_needed() {
    let server = start(Fake::default()).await;
    let mut asked = 0;
    let mut since = || {
        let now = server.phone.questions();
        now - std::mem::replace(&mut asked, now)
    };
    let capture = server.look().await;
    assert_eq!(since(), 2, "before and after a picture");
    // The first one also asks before it gets ready for touches.
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "sent");
    assert_eq!(since(), 4);
    let capture = capture + 1;
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
    let done = result(server.call("iphone_tap", tap)).await;
    assert_eq!(images(&done), 1, "{done}");
    assert_eq!(
        since(),
        3,
        "right before a tap, after it, and after the picture"
    );
    let open = json!({ "app": APP, "show": false });
    let done = result(server.call("iphone_open_app", open)).await;
    assert_eq!((images(&done), since()), (0, 2), "{done}");
    // Nobody has seen the screen since.
    let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture + 1 });
    assert_eq!(server.outcome("iphone_tap", tap).await.0, "not_sent");
}

#[tokio::test]
async fn a_reading_asks_what_is_in_front_only_by_itself() {
    let server = start(keypad()).await;
    server.look().await;
    let before = server.phone.questions();
    read_now(&server).await;
    // Right before it and right after it.
    assert_eq!(server.phone.questions() - before, 2);
}

/// The iPhone tells about another app much sooner than it answers.
#[tokio::test]
async fn news_of_another_app_stops_a_batch_through_the_server() {
    let slow = Pace {
        front: ms(1500),
        ..AT_ONCE
    };
    let taps_after = async |tells: bool| {
        let server = start(Fake::at_pace(slow)).await;
        if tells {
            server.phone.tells();
        }
        let capture = server.look().await;
        let lifts = || {
            let actions = server.phone.actions();
            actions.iter().filter(|a| a.starts_with("up")).count()
        };
        // If the batch ends before the first tap, report its answer
        // instead of waiting forever for a lift that cannot happen.
        server
            .phone
            .show_after_lift(app_in_front("com.example.other"));
        let done = result(server.call("iphone_batch", seven_taps(capture, false))).await;
        let text = done.to_string();
        assert!(text.contains("no longer the one"), "{text}");
        lifts().checked_sub(1).unwrap_or_else(|| panic!("{text}"))
    };
    let after = tokio::join!(taps_after(true), taps_after(false));
    assert_eq!(after, (0, 2));
}

#[tokio::test]
async fn an_input_is_refused_when_something_else_came_to_the_front() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    for (front, why) in [
        (app_in_front("com.example.other"), "no longer the one"),
        (app_in_front(VAULT), "protects the app"),
        (Front::Home, "no longer the one"),
        (Front::Locked, "is locked"),
    ] {
        server.phone.show(front);
        let tap = json!({ "x": 0.5, "y": 0.5, "capture": capture });
        let tap = result(server.call("iphone_tap", tap)).await;
        assert_eq!(tap["structuredContent"]["outcome"], "not_sent");
        let detail = tap["structuredContent"]["detail"].as_str().unwrap();
        assert!(detail.contains(why), "{detail}");
        let batch = result(server.call("iphone_batch", seven_taps(capture, true))).await;
        assert_eq!(batch["structuredContent"]["outcome"], "not_sent");
        let reason = batch["structuredContent"]["stopped"]["reason"]
            .as_str()
            .unwrap();
        assert!(reason.contains(why), "{reason}");
        assert_eq!(images(&batch), 0);
    }
    server.assert_untouched();
}

/// Leaving a protected app is up to the user, so opening another one is refused too.
#[tokio::test]
async fn a_batch_that_opens_an_app_first_does_not_leave_a_protected_one() {
    let server = start(Fake::default()).await;
    let capture = server.look().await;
    server.phone.show(app_in_front(VAULT));
    let steps = json!([{ "action": "open_app", "app": APP }, { "action": "home" }]);
    let batch = json!({ "steps": steps, "capture": capture });
    let batch = result(server.call("iphone_batch", batch)).await;
    assert_eq!(batch["structuredContent"]["outcome"], "not_sent", "{batch}");
    server.assert_untouched();
}

/// The way through the queue of the server may not be felt.
#[tokio::test]
async fn the_queue_adds_less_than_20_ms() {
    let both = both(Fake::default()).await;
    let alone = folder();
    let keeping = {
        let (dir, address) = (alone.clone(), address(&alone));
        let idle = Duration::from_secs(60);
        tokio::spawn(async move { keeper::keep(&dir, address, Fake::default(), idle).await })
    };
    wait_while!(keeper::describe(&alone).await.is_none());
    let (first, second) = (address(&alone), both.address.clone());
    let mut times = [Vec::new(), Vec::new()];
    // In turns, so that both meet the same load.
    for _ in 0..21 {
        for (at, (dir, address)) in [(&alone, &first), (&both.dir, &second)].iter().enumerate() {
            let began = std::time::Instant::now();
            let answer = keeper::ask(dir, address, &Request::Apps, &|_| {}, &|| {}).await;
            times[at].push(began.elapsed());
            assert_eq!(answer.unwrap().outcome, Ending::Ok);
        }
    }
    keeping.abort();
    let _ = std::fs::remove_dir_all(&alone);
    times.iter_mut().for_each(|times| times.sort());
    let [without, with] = times.map(|times| times[10]);
    println!("without the server {without:?}, with it {with:?}");
    assert!(
        with < without + Duration::from_millis(20),
        "{without:?} {with:?}"
    );
}
