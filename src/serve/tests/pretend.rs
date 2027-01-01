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
    let number = handover::take(&commands).unwrap().count;
    handover::answer(&commands, number, true);
    let _serving = handover::serve(&store).unwrap();
    assert_eq!(handover::released(&store, number), Some(true));
    for (take, released) in [(number - 1, true), (number, false)] {
        handover::answer(&store, take, released);
        assert_eq!(handover::released(&store, number), Some(true));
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

/// Nobody can replace or delete the file until this is dropped.
#[cfg(target_os = "macos")]
struct Fixed(std::path::PathBuf);

#[cfg(target_os = "macos")]
impl Fixed {
    fn new(file: std::path::PathBuf) -> Self {
        Self::flag("uchg", &file);
        assert!(std::fs::remove_file(&file).is_err());
        Self(file)
    }

    fn flag(flag: &str, file: &std::path::Path) {
        let mut chflags = std::process::Command::new("/usr/bin/chflags");
        assert!(chflags.arg(flag).arg(file).status().unwrap().success());
    }
}

#[cfg(target_os = "macos")]
impl Drop for Fixed {
    fn drop(&mut self) {
        Self::flag("nouchg", &self.0);
    }
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn the_page_shows_only_what_was_confirmed_about_the_latest_take() {
    let window = window().await;
    let store = &window.store;
    handover::take(store).unwrap();
    window.until(|now| now["released"] == true).await;
    let fixed = Fixed::new(store.dir().join("handover.json"));
    starts_over(store);
    let take = handover::take(store).unwrap();
    for (released, _) in shown(&window).await {
        assert_ne!(released, true);
    }
    let wait = || handover::wait(store, &take, Duration::from_millis(200));
    assert_eq!(wait(), LetGo::NoAnswer);

    // Once it can be written again.
    drop(fixed);
    handover::take(store).unwrap();
    window.until(|now| now["released"] == true).await;
}

/// As an earlier version writes the number of a take, and an answer.
fn earlier_version(store: &Store, take: u64) {
    let file = store.dir().join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    (state["paused"], state["pauses"]) = (true.into(), take.into());
    std::fs::write(file, state.to_string()).unwrap();
    let answer = json!({"take": take, "released": true, "id": uuid::Uuid::new_v4()});
    std::fs::write(store.dir().join("handover.json"), answer.to_string()).unwrap();
}

/// Puts a number into the settings.
fn number(store: &Store, take: u64) {
    let file = store.dir().join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    (state["paused"], state["pauses"]) = (false.into(), take.into());
    std::fs::write(file, state.to_string()).unwrap();
}

#[test]
fn the_owner_can_take_control_whatever_the_last_number_was() {
    let dir = folder();
    let store = Store::open(&dir).unwrap();
    let rules = crate::cli::rules::Rules::in_folder(dir.clone());
    let end = u64::MAX;
    for last in [0, 1, 1 << 62, 1 << 63, end - 2048, end - 1023, end - 1, end] {
        number(&store, last);
        let count = handover::take(&store).unwrap().count;
        assert!(count != last && count != 0);
        assert_eq!(rules.takes().unwrap(), (count, true));
        handover::answer(&store, count, true);
        assert_eq!(handover::released(&store, count), Some(true), "{last}");

        // The same while the settings cannot be changed.
        number(&store, last);
        let lock = store.lock(true).unwrap();
        let mut before = last;
        for _ in 0..2 {
            let take = handover::take(&store).unwrap();
            assert!(take.trouble.is_some() && take.count != 0 && take.count != before);
            assert_eq!(rules.takes().unwrap(), (take.count, true));
            before = take.count;
        }
        drop(lock);
        assert!(handover::give(&store).unwrap());
        assert_eq!(rules.takes().unwrap(), (before, false));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn takes_from_the_same_settings_get_different_numbers() {
    let dir = folder();
    let state = Store::open(&dir).unwrap().read().unwrap();
    let numbers: std::collections::BTreeSet<u64> =
        (0..4096).map(|_| state.clone().take().0).collect();
    assert_eq!(numbers.len(), 4096);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_command_accepts_a_higher_number_only_for_the_latest_take() {
    let dir = folder();
    let store = Store::open(&dir).unwrap();
    let _serving = handover::serve(&store).unwrap();
    let first = handover::take(&store).unwrap();
    let wait = |take| handover::wait(&store, take, Duration::from_millis(200));
    for more in [1, 1024, 1 << 40] {
        handover::answer(&store, first.count + more, true);
        assert_eq!(wait(&first), LetGo::NoAnswer, "{more}");
        assert_eq!(handover::released(&store, first.count), None);
    }
    // The owner takes it again before the first take has an answer.
    let second = handover::take(&store).unwrap();
    handover::answer(&store, second.count, true);
    assert_eq!(wait(&first), LetGo::Released);
    assert_eq!(wait(&second), LetGo::Released);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_count_from_an_earlier_version_is_not_confirmed_on_the_page() {
    let dir = folder();
    let store = Store::open(&dir).unwrap();
    let number = handover::take(&store).unwrap().count;
    for take in [1, 2, 1024, number + 1, number + 1024] {
        earlier_version(&store, take);
        assert_eq!(store.read().unwrap().takes(), take);
        assert_eq!(handover::released(&store, take), Some(false), "{take}");
    }
    // The next take is a new one again.
    let next = handover::take(&store).unwrap().count;
    assert!(next > number);
    assert_eq!(handover::released(&store, next), None);
    handover::answer(&store, next, true);
    assert_eq!(handover::released(&store, next), Some(true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_take_without_the_settings_is_confirmed_as_well() {
    let window = window().await;
    let store = &window.store;
    let lock = store.lock(true).unwrap();
    let take = handover::take(store).unwrap();
    assert!(take.trouble.is_some());
    window.until(|now| now["released"] == true).await;
    drop(lock);
    // Another one of that kind is not meant by the same answer.
    let answer = std::fs::read(store.dir().join("handover.json")).unwrap();
    std::fs::remove_dir_all(store.dir().join("taken")).unwrap();
    let other = Store::open(store.dir()).unwrap();
    let _lock = store.lock(true).unwrap();
    assert!(window.desk.close().await);
    let again = handover::take(&other).unwrap();
    assert_eq!(again.count, take.count);
    std::fs::write(store.dir().join("handover.json"), answer).unwrap();
    assert_eq!(handover::released(store, again.count), Some(false));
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
