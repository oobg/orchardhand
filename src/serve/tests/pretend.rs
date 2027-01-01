//! A server with a pretend iPhone next to the background process of the commands, which
//! has the real one. Here that one is a fake too.

use super::{
    commands::{address, folder},
    *,
};
use crate::{
    cli::{
        answer::{Keyboard, Request},
        keeper,
    },
    serve::handover::{self, LetGo},
};

fn pretending(dir: &std::path::Path) -> Store {
    let mut store = Store::open(dir).unwrap();
    store.pretends = true;
    store
}

async fn take(store: &Store) -> LetGo {
    let store = store.clone();
    let taken = tokio::task::spawn_blocking(move || {
        let take = handover::take(&store).unwrap();
        handover::wait(&store, &take, Duration::from_secs(40))
    });
    taken.await.unwrap()
}

/// Presses for a moment on the pretend iPhone.
async fn press(desk: &Desk, store: &Store) {
    let (connection, _) = connect(store, Rights::ALL, "http://100.64.0.1:7717/mcp");
    let app = "Test".into();
    let caller = Caller { connection, app };
    let Answer::View(view) = desk.submit(caller.clone(), Order::Screenshot).await else {
        panic!("no picture");
    };
    let order = Order::Tap {
        at: Point::new(0.5, 0.5).unwrap(),
        press: Press::Long(Duration::from_secs(2)),
        capture: view.capture,
        then: Then::Picture,
    };
    assert_eq!(outcome(&desk.submit(caller, order).await), Outcome::Sent);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_background_process_answers_for_the_real_iphone() {
    for (trouble, wanted) in [
        (Trouble::Lift, LetGo::NotConfirmed),
        (Trouble::None, LetGo::Released),
    ] {
        let (dir, real, pretend) = (folder(), Fake::with(trouble), Fake::default());
        let (at, to, used) = (dir.clone(), address(&dir), real.clone());
        let idle = Duration::from_secs(60);
        let keeping = tokio::spawn(async move { keeper::keep(&at, to, used, idle).await });
        wait_while!(keeper::describe(&dir).await.is_none());
        let store = pretending(&dir);
        let _serving = handover::serve(&store).unwrap();
        let desk = desk_for(&pretend, store.clone());

        // Both are in use when the owner takes control.
        let (other, its) = (desk.clone(), store.clone());
        let pressing = tokio::spawn(async move { press(&other, &its).await });
        in_use(&pretend).await;
        let (at, to) = (dir.clone(), address(&dir));
        let typing = tokio::spawn(async move {
            let text = Request::Type {
                text: "a".repeat(900),
                keyboard: Some(Keyboard::English),
                keep_words: false,
                multiline: false,
                paste: false,
                capture: None,
                show: false,
            };
            let ask = async |request| keeper::ask(&at, &to, &request, &|_| {}, &|| {}).await;
            ask(Request::Screen).await.unwrap();
            ask(text).await.unwrap()
        });
        in_use(&real).await;
        assert!(!pressing.is_finished());
        pressing.await.unwrap();
        assert!(!typing.is_finished());
        assert!(handover::may_be_held(&dir));

        assert_eq!(take(&store).await, wanted);
        assert!(!real.is_held() || trouble == Trouble::Lift);
        let code = typing.await.unwrap().reason.map(|why| why.code);
        assert_eq!(code.as_deref(), Some("taken_over"));
        assert_eq!(handover::may_be_held(&dir), trouble == Trouble::Lift);

        assert!(desk.close().await);
        keeper::stop(&dir).await.unwrap();
        keeping.await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pretend_server_alone_confirms_every_take() {
    let dir = folder();
    let store = pretending(&dir);
    let _serving = handover::serve(&store).unwrap();
    let phone = Fake::default();
    let desk = desk_for(&phone, store.clone());
    for _ in 0..2 {
        press(&desk, &store).await;
        assert_eq!(take(&store).await, LetGo::Released);
        assert_eq!(take(&store).await, LetGo::Released);
        assert!(!phone.is_held() && !handover::may_be_held(&dir));
        assert!(handover::give(&store).unwrap());
    }
    assert!(desk.close().await);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pretend_server_leaves_the_answers_about_the_real_iphone() {
    let dir = folder();
    let (commands, store) = (Store::open(&dir).unwrap(), pretending(&dir));
    handover::answer(&commands, 2, true);
    let _serving = handover::serve(&store).unwrap();
    assert_eq!(handover::released(&store, 2), Some(true));
    for (take, released) in [(1, true), (2, false)] {
        handover::answer(&store, take, released);
        assert_eq!(handover::released(&store, 2), Some(true));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the page shows about the take, for a while.
async fn shown(window: &Window) -> Vec<(Value, Value)> {
    let mut answer = window.get("/live").send().await.unwrap();
    let mut seen = Vec::new();
    let _ = timeout(Duration::from_secs(1), async {
        loop {
            let more = answer.chunk().await.unwrap().unwrap();
            let lines = std::str::from_utf8(&more).unwrap().lines();
            let now = lines.filter_map(|line| serde_json::from_str::<Value>(line).ok());
            seen.extend(now.map(|now| (now["released"].clone(), now["held"].clone())));
        }
    })
    .await;
    assert!(!seen.is_empty());
    seen
}

fn starts_over(store: &Store) {
    std::fs::remove_file(store.dir().join("state.json")).unwrap();
    Store::open(store.dir()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_shows_no_confirmation_from_before_the_settings_started_over() {
    // Before the server starts, and while it runs.
    let dir = folder();
    let store = pretending(&dir);
    handover::answer(&Store::open(&dir).unwrap(), 1, true);
    starts_over(&store);
    let _commands = keeper::claim(&dir).unwrap().unwrap();
    let phone = Fake::default();
    let desk = desk_for(&phone, store.clone());
    let before = window_of(phone, store, desk).await;
    let during = window().await;
    handover::take(&during.store).unwrap();
    during.until(|now| now["released"] == true).await;
    starts_over(&during.store);
    for window in [before, during] {
        handover::mark_held(window.store.dir(), uuid::Uuid::new_v4());
        handover::take(&window.store).unwrap();
        for (released, held) in shown(&window).await {
            assert_ne!(released, true);
            assert_eq!(held, true);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_sees_a_mark_next_to_a_confirmation() {
    let window = window().await;
    let store = &window.store;
    handover::take(store).unwrap();
    window.until(|now| now["released"] == true).await;
    assert!(
        shown(&window)
            .await
            .iter()
            .all(|now| now.0 == true && now.1 == false)
    );
    let takes = store.read().unwrap().takes();
    handover::mark_held(store.dir(), uuid::Uuid::new_v4());
    assert_eq!(handover::released(store, takes), Some(false));
    let now = window.until(|now| now["released"] == false).await;
    assert_eq!(now["held"], true);
    handover::checked(store.dir()).unwrap();
    let now = window.until(|now| now["released"] == true).await;
    assert_eq!(now["held"], false);

    // An agent that taps later is no doubt.
    handover::give(store).unwrap();
    window.phone.trouble(Trouble::Slow);
    let ((), now) = tokio::join!(press(&window.desk, store), async {
        in_use(&window.phone).await;
        assert!(handover::may_be_held(store.dir()));
        window.until(|now| !now["working"].is_null()).await
    });
    assert_eq!(
        (&now["released"], &now["held"]),
        (&Value::Null, &json!(false))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_background_process_that_ends_keeps_no_owner_waiting() {
    for (is_held, wanted) in [(false, LetGo::Released), (true, LetGo::NotConfirmed)] {
        let dir = folder();
        let store = pretending(&dir);
        let _serving = handover::serve(&store).unwrap();
        let desk = desk_for(&Fake::default(), store.clone());
        let commands = keeper::claim(&dir).unwrap().unwrap();
        if is_held {
            handover::mark_held(&dir, uuid::Uuid::new_v4());
        }
        let owner = store.clone();
        let taking = tokio::spawn(async move { take(&owner).await });
        sleep(Duration::from_secs(1)).await;
        assert!(!taking.is_finished());
        drop(commands);
        let said = timeout(Duration::from_secs(10), taking).await;
        assert_eq!(said.expect("still waiting").unwrap(), wanted);
        assert!(desk.close().await);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
