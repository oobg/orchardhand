//! Outstanding replies and closing a recording.
use super::*;

fn asked(bodies: &[&str], cookies: bool, time: u64) -> Asked {
    Asked {
        time: Duration::from_secs(time),
        bodies: bodies.iter().map(|b| (*b).to_owned()).collect(),
        cookies,
    }
}

fn one(id: &str) -> Say {
    event(
        "requestWillBeSent",
        sent(id, 1.0, "GET", "https://shop.example/home"),
    )
}

/// What was sent to the page once the owner had refused.
async fn sent_after_refusal(events: Vec<Say>, go_on: Arc<Notify>) -> Vec<String> {
    let pretend = Pretend {
        events,
        ..Pretend::default()
    };
    let (inspector, heard) = open(pretend).await;
    let mut inspector = inspector.unwrap();
    let before = Arc::new(Mutex::new(0));
    let (at, all) = (before.clone(), heard.clone());
    let refused = async move {
        sleep(Duration::from_secs(1)).await;
        *at.lock().unwrap() = all.lock().unwrap().len();
        go_on.notify_one();
    };
    let report = inspector
        .watch(3, &asked(&["/home"], true, 60), || {}, pending(), refused)
        .await;
    assert!(report.is_err(), "nothing may be handed out");
    let from = *before.lock().unwrap();
    let heard = heard.lock().unwrap()[from..].to_vec();
    heard.into_iter().filter(|m| !m.starts_with('_')).collect()
}

#[tokio::test(start_paused = true)]
async fn refusal_asks_for_no_body() {
    let go_on = Arc::new(Notify::new());
    let events = vec![
        one("1"),
        received("1", 200),
        Say::Wait(go_on.clone()),
        finished("1", 1.5),
    ];
    let sent = sent_after_refusal(events, go_on).await;
    assert_eq!(sent, ["page-7 Network.disable"]);
}

#[tokio::test(start_paused = true)]
async fn refusal_opens_no_other_target() {
    let go_on = Arc::new(Notify::new());
    let events = vec![
        one("1"),
        Say::Wait(go_on.clone()),
        Say::Outer(created("page-8")),
    ];
    let sent = sent_after_refusal(events, go_on).await;
    assert_eq!(sent, ["page-7 Network.disable"]);
}

/// A quiet page: the control for the two above.
#[tokio::test(start_paused = true)]
async fn refusal_closes_a_quiet_page() {
    let go_on = Arc::new(Notify::new());
    let events = vec![one("1"), Say::Wait(go_on.clone())];
    let sent = sent_after_refusal(events, go_on).await;
    assert_eq!(sent, ["page-7 Network.disable"]);
}

/// The answer with a body comes only after the last wait for it.
fn late(go_on: &Arc<Notify>) -> Pretend {
    Pretend {
        events: vec![
            one("1"),
            received("1", 200),
            finished("1", 1.5),
            Say::Wait(go_on.clone()),
        ],
        ..Pretend::default()
    }
}

#[tokio::test(start_paused = true)]
async fn late_body_keeps_the_report() {
    let go_on = Arc::new(Notify::new());
    let (inspector, _) = open(late(&go_on)).await;
    let mut inspector = inspector.unwrap();
    let asked = asked(&["/home"], false, 5);
    let later = async {
        // 5 seconds to listen, 3 for the last answers, then up to 1 for the goodbye.
        sleep(Duration::from_millis(8500)).await;
        go_on.notify_one();
        pending::<()>().await
    };
    let report = tokio::select! {
        report = inspector.watch(3, &asked, || {}, pending(), pending()) => report.unwrap(),
        () = later => unreachable!(),
    };
    assert_eq!(report.requests.len(), 1);
}

pub(crate) fn late_services() -> (Services, Heard, Arc<Notify>) {
    let go_on = Arc::new(Notify::new());
    let (services, heard) = serving(late(&go_on));
    (services, heard, go_on)
}

#[tokio::test(start_paused = true)]
async fn nothing_that_began_after_the_stop_is_kept() {
    let go_on = Arc::new(Notify::new());
    let events = vec![one("1"), Say::Wait(go_on.clone()), one("2")];
    let (inspector, _) = open(Pretend {
        events,
        ..Pretend::default()
    })
    .await;
    let mut inspector = inspector.unwrap();
    let stop = async {
        sleep(Duration::from_secs(2)).await;
        go_on.notify_one();
    };
    let report = inspector
        .watch(3, &asked(&[], true, 60), || {}, stop, pending())
        .await
        .unwrap();
    assert_eq!((report.ended, report.seconds), (Ended::Stopped, 2.0));
    assert_eq!(report.requests.len(), 1);
}

/// The owner refuses while the last answers are awaited after a normal stop.
#[tokio::test(start_paused = true)]
async fn refusal_while_waiting_for_bodies_only_releases_the_tab() {
    let go = Arc::new(Notify::new());
    let mut events = vec![one("1"), received("1", 200), finished("1", 1.5)];
    events.extend([
        Say::Wait(go.clone()),
        Say::Outer(created("page-8")),
        event(
            "requestWillBeSent",
            sent("2", 3.0, "GET", "https://shop.example/home"),
        ),
        finished("2", 3.5),
    ]);
    let (inspector, heard) = open(Pretend {
        events,
        ..Pretend::default()
    })
    .await;
    let mut inspector = inspector.unwrap();
    let refused = async {
        sleep(Duration::from_secs(3)).await;
        go.notify_one();
    };
    let stop = sleep(Duration::from_secs(2));
    let report = inspector
        .watch(3, &asked(&["/home"], false, 60), || {}, stop, refused)
        .await;
    assert!(report.is_err());
    let heard = heard.lock().unwrap();
    let page: Vec<_> = heard.iter().filter(|m| m.starts_with("page-")).collect();
    // The body was asked for before the stop.
    assert_eq!(
        page,
        [
            "page-7 Network.enable",
            "page-7 Network.getResponseBody",
            "page-7 Network.disable"
        ]
    );
    assert_eq!(heard.last().unwrap(), "_rpc_forwardDidClose:");
}

/// A body that comes within the last wait still belongs to the report.
#[tokio::test(start_paused = true)]
async fn a_body_received_during_the_last_wait_is_kept() {
    let go = Arc::new(Notify::new());
    let (inspector, _) = open(late(&go)).await;
    let mut inspector = inspector.unwrap();
    let request = asked(&["/home"], false, 60);
    let release = async {
        sleep(Duration::from_secs(3)).await;
        go.notify_one();
        pending::<()>().await
    };
    let report = tokio::select! {
        r = inspector.watch(3, &request, || {}, sleep(Duration::from_secs(2)), pending()) => r.unwrap(),
        () = release => unreachable!(),
    };
    assert_eq!(report.ended, Ended::Stopped);
    let body = report.requests[0].response_body.as_ref().unwrap();
    assert_eq!((body.fields.len(), &body.missing), (1, &None));
}

#[tokio::test(start_paused = true)]
async fn oversized_body_before_and_after_report() {
    for split in [false, true] {
        for late_answer in [false, true] {
            oversized_reply(split, late_answer).await;
        }
    }
}
async fn oversized_reply(split: bool, late_answer: bool) {
    let go = Arc::new(Notify::new());
    let mut phone = late(&go);
    if split {
        for key in [
            "WIRPartialMessageKey",
            "WIRPartialMessageKey",
            "WIRFinalMessageKey",
        ] {
            let data = Value::Data(vec![0; 9 * 1024 * 1024]);
            phone
                .events
                .push(Say::Raw(framed(&binary(dictionary([(key, data)])))));
        }
    } else {
        phone
            .events
            .push(Say::Raw(framed(&vec![0; 17 * 1024 * 1024])));
    }
    let (inspector, heard) = open(phone).await;
    let mut inspector = inspector.unwrap();
    let action = asked(&["/home"], false, 5);
    let release = async {
        sleep(Duration::from_millis(if late_answer { 8500 } else { 6000 })).await;
        go.notify_one();
        pending::<()>().await
    };
    let report = tokio::select! {
        r = inspector.watch(3, &action, || {}, pending(), pending()) => r.unwrap(),
        () = release => unreachable!(),
    };
    assert_eq!(report.ended, Ended::TimeOver);
    assert_eq!(report.requests.len(), 1);
    assert_eq!(report.counts.too_large, if late_answer { 0 } else { 1 });
    let sent = heard.lock().unwrap();
    assert!(sent.iter().any(|s| s == "page-7 Network.getResponseBody"));
    assert!(sent.iter().any(|s| s == "page-7 Network.disable"));
    assert_eq!(
        sent.last().map(String::as_str),
        Some("_rpc_forwardDidClose:")
    );
}

pub(crate) fn disconnect_on_greeting() -> (Services, Heard, Arc<Notify>) {
    let heard = Heard::default();
    let calls = heard.clone();
    let end = Arc::new(Notify::new());
    let release = end.clone();
    let open = move |_: &'static str| -> Opening {
        let first = {
            let mut calls = calls.lock().unwrap();
            let first = calls.is_empty();
            calls.push("opening".into());
            first
        };
        let (ours, theirs) = tokio::io::duplex(8192);
        let mut phone = Phone {
            socket: theirs,
            pretend: Pretend::default(),
            heard: calls.clone(),
        };
        let release = release.clone();
        tokio::spawn(async move {
            phone.read().await?;
            for name in ["RSDCheckin", "StartService"] {
                let mut data = Vec::new();
                Value::from(dictionary([("Request", name.into())]))
                    .to_writer_xml(&mut data)
                    .unwrap();
                phone.write(&framed(&data)).await;
            }
            phone.read().await?;
            phone.heard.lock().unwrap().push("greeting".into());
            if first {
                release.notified().await;
            }
            Some(())
        });
        Box::pin(async { Ok(Box::new(ours) as Socket) })
    };
    (Arc::new(open), heard, end)
}
