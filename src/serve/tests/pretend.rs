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
