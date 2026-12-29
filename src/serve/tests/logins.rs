//! `ohand login` while the server runs, with a pretend vault and a pretend iPhone.

use std::path::{Path, PathBuf};

use super::{
    commands::{Both, address, both_having, folder},
    *,
};
use crate::{
    cli::{
        answer::{Answer as Told, Ending, Go, Move as Step, Press, Request},
        keeper, logins,
        rules::Rules,
        session::Session,
        setup::words::Language,
        wire::{self, FromKeeper, ToKeeper},
    },
    fake::Pace,
    vault::{Asked, Entry, Failure, Place, Secret, Vault},
};

const PASSWORD: &str = "Xq7 ~Zebra";

/// Stands in for 1Password.
#[derive(Default)]
struct Pretend {
    /// How long the owner takes to agree.
    takes: Duration,
    asked: AtomicU64,
    supplied: AtomicU64,
    finished: CancellationToken,
    on_supply: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// The owner agrees only once a test says so.
    agrees: Option<tokio::sync::Notify>,
}

impl Pretend {
    fn new(takes: Duration) -> Arc<Self> {
        Arc::new(Self {
            takes,
            ..Self::default()
        })
    }

    /// Nobody agrees before [`Self::agree`].
    fn asking() -> Arc<Self> {
        Arc::new(Self {
            agrees: Some(tokio::sync::Notify::new()),
            ..Self::default()
        })
    }

    fn was_asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst) != 0
    }

    fn agree(&self) {
        self.agrees.as_ref().unwrap().notify_one();
    }
}

impl Vault for Pretend {
    fn program(&self) -> std::result::Result<PathBuf, Failure> {
        Ok("/opt/pretend/op".into())
    }

    fn password<'a>(&'a self, _: &'a Path, _: &'a Place) -> Asked<'a, Secret> {
        Box::pin(async {
            let _done = self.finished.clone().drop_guard();
            self.asked.fetch_add(1, Ordering::SeqCst);
            sleep(self.takes).await;
            if let Some(agrees) = &self.agrees {
                agrees.notified().await;
            }
            let secret = Secret::new(zeroize::Zeroizing::new(PASSWORD.into()))?;
            self.supplied.fetch_add(1, Ordering::SeqCst);
            if let Some(then) = self.on_supply.lock().unwrap().take() {
                then();
            }
            Ok(secret)
        })
    }

    fn entries<'a>(&'a self, _: &'a Path) -> Asked<'a, Vec<Entry>> {
        let shop = Entry {
            place: Place {
                vault: "v1".into(),
                item: "shop1".into(),
            },
            title: "Shop".into(),
            vault: "Private".into(),
            sites: Vec::new(),
        };
        Box::pin(async { Ok(vec![shop]) })
    }
}

/// A page with an empty password field, and an English keyboard.
fn sign_in() -> RawTree {
    let element = |name: &str, traits, frame| RawElement {
        name: Some(name.into()),
        frame: Some(frame),
        traits: Some(traits),
        ..RawElement::default()
    };
    let (cursor, field, secret) = (1 << 21, 1 << 18, 1 << 24);
    let mut elements = vec![element(
        "Password",
        field | secret | cursor,
        [20.0, 200.0, 350.0, 40.0],
    )];
    for (y, row) in ["qwertyuiop", "asdfghjkl", "zxcvbnm"].iter().enumerate() {
        for (x, key) in row.chars().enumerate() {
            let (x, y) = ((x * 36 + y * 10) as f64, 600.0 + (y * 50) as f64);
            let key = element(&key.to_string(), 1 << 33 | 1 << 5, [x, y, 30.0, 40.0]);
            elements.push(key);
        }
    }
    RawTree {
        size: Some((390.0, 844.0)),
        orientation: Some(crate::control::tree::Orientation::Portrait),
        app_name: Some("Orchard".into()),
        elements,
        has_ids: true,
        has_ended: true,
        ..RawTree::default()
    }
}

/// Every key takes this long.
fn slow_keys(phone: &Fake, touch: Duration) {
    phone.set_pace(Pace {
        front: Duration::ZERO,
        ready: Duration::ZERO,
        touch,
        launch: Duration::ZERO,
        picture: Duration::ZERO,
        change: Duration::ZERO,
        settle: Duration::ZERO,
    });
}

async fn allow(dir: &Path) {
    let person = logins::Person::new(Language::English, |_| {
        Box::pin(async { Some("yes".into()) })
    });
    let vault = Pretend::new(Duration::ZERO);
    let allowed = logins::allow(
        dir,
        &*vault,
        Some(&person),
        "Shop",
        APP,
        None,
        Language::English,
    );
    allowed.await.unwrap();
}

/// The owner allowed it, and the app shows its page.
async fn ready(vault: Arc<Pretend>) -> Both {
    ready_with(vault, quick()).await
}

async fn ready_with(vault: Arc<Pretend>, limits: Limits) -> Both {
    let (dir, phone) = (folder(), Fake::default());
    phone.shows(sign_in());
    allow(&dir).await;
    both_having(dir, phone, limits, |_| {}, vault).await
}

fn login() -> Request {
    Request::Login {
        entry: "Shop".into(),
        submit: false,
    }
}

fn code(answer: &Told) -> &str {
    answer.reason.as_ref().map_or("", |why| &why.code)
}

fn line(action: &str, result: &str) -> (String, String, String) {
    ("commands".into(), action.into(), result.into())
}

// Actions can include the keys of a password.
fn assert_actions(actual: &[String], expected: &[String]) {
    assert!(actual == expected, "unexpected phone actions");
}

#[test]
fn a_key_mismatch_has_a_fixed_diagnostic() {
    let failure = std::panic::catch_unwind(|| {
        assert_actions(&["key 123".into(), "key 124".into()], &[]);
    })
    .expect_err("accepted different actions");
    assert!(failure.downcast_ref::<&str>() == Some(&"unexpected phone actions"));
}

#[tokio::test]
async fn a_password_is_typed_while_the_server_runs() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    let answer = both.ask(login()).await;
    assert_eq!(answer.outcome, Ending::Sent);
    let phone = &both.server.phone;
    assert_eq!(phone.actions().len(), PASSWORD.len());
    assert!(!phone.is_held());

    // Who and what, but neither the entry nor how long the password is.
    assert!(both.logged() == [line("login", "sent")]);
    assert!(answer.timing.is_empty() && answer.calls.is_empty());
    let events = serde_json::to_string(&both.desk.live().events()).unwrap();
    assert!(events.contains("input.text"));
    assert!(events.contains(r#""length":null"#));
    for secret in [PASSWORD, "Shop"] {
        assert!(!events.contains(secret));
    }

    // The one try is the same with and without the server.
    let again = both.ask(login()).await;
    assert_eq!(code(&again), "tried_already");
    assert_eq!(phone.actions().len(), PASSWORD.len());
}

#[tokio::test]
async fn a_check_of_a_login_asks_no_vault_and_leaves_no_entry_in_the_log() {
    let vault = Pretend::new(Duration::ZERO);
    let both = ready(vault.clone()).await;
    let phone = &both.server.phone;
    let armed = phone.preparations();
    for (entry, ending) in [("Shop", Ending::Ok), ("Bank", Ending::Failed)] {
        let check = Request::CheckLogin {
            entry: entry.into(),
        };
        let answer = both.ask(check).await;
        assert_eq!(answer.outcome, ending);
        let events = serde_json::to_string(&both.desk.live().events()).unwrap();
        assert!(!events.contains(entry));
    }
    assert!(!vault.was_asked());
    assert!(phone.actions().is_empty());
    assert_eq!(phone.preparations(), armed);
    let logged = both.logged();
    let names: Vec<_> = logged
        .iter()
        .map(|(_, action, _)| action.as_str())
        .collect();
    assert_eq!(names, ["check_login"; 2]);
    // The check did not use up the one try.
    assert_eq!(both.ask(login()).await.outcome, Ending::Sent);
}

#[tokio::test]
async fn an_entry_that_is_not_allowed_is_refused_by_the_server_too() {
    let vault = Pretend::new(Duration::ZERO);
    let both = ready(vault.clone()).await;
    let other = Request::Login {
        entry: "Bank".into(),
        submit: false,
    };
    let answer = both.ask(other).await;
    assert_eq!(answer.outcome, Ending::NotSent);
    assert!(!vault.was_asked());
    assert!(both.server.phone.actions().is_empty());
}

#[tokio::test]
async fn the_page_shows_nothing_from_while_a_password_is_typed() {
    let vault = Pretend::asking();
    let both = ready(vault.clone()).await;
    let (phone, store) = (both.server.phone.clone(), both.server.store.clone());
    // Then nothing else keeps the picture back.
    store.update(|s| s.protected.clear()).unwrap();
    slow_keys(&phone, Duration::from_millis(100));
    let window = window_of(phone.clone(), store, both.desk.clone()).await;
    both.ask(Request::Screen).await;
    assert_eq!(frame(&window, EVER).await, Some(1));

    let pictures = window.watch().await;
    let mut video = pictures.get("/video").send().await.unwrap();
    first_frame(&mut video).await;
    let answer = async {
        let answer = both.ask(login()).await;
        assert_eq!(answer.outcome, Ending::Sent);
    };
    let hidden = async {
        window.until(|now| now["hidden"] == "password").await;
        // What was sent before that may still be on its way.
        let on_its_way = async { while video.chunk().await.unwrap().is_some() {} };
        let _ = timeout(Duration::from_millis(200), on_its_way).await;
        assert!(both.desk.logins().is_running());
        vault.agree();
        // Without the signs of life, the next one is a picture.
        first_frame(&mut video).await;
        std::time::Instant::now()
    };
    let ((), next) = tokio::join!(answer, hidden);
    // A picture that comes sooner could be from before the last key.
    let after = next.duration_since(both.desk.logins().ended().unwrap());
    assert!(after >= Duration::from_secs(2), "{after:?}");

    // Afterwards the page goes on as before.
    window.until(|now| now["hidden"].is_null()).await;
    assert_eq!(pictures.get("/still").send().await.unwrap().status(), 200);
}

/// The same with what a real iPhone sends, which says itself when it was made.
#[tokio::test]
async fn the_video_of_an_iphone_shows_nothing_from_while_a_password_is_typed() {
    let vault = Pretend::asking();
    let both = ready(vault.clone()).await;
    let (phone, store) = (both.server.phone.clone(), both.server.store.clone());
    store.update(|s| s.protected.clear()).unwrap();
    slow_keys(&phone, Duration::from_millis(100));
    let film = reporting_film(&phone);
    let (screen, desk) = (Arc::new(film.clone()), both.desk.clone());
    let window = window_showing(screen, Language::English, phone, store, desk).await;
    both.ask(Request::Screen).await;

    // What a frame shows: before the login, during it with the moment after it, or later.
    let logins = both.desk.logins().clone();
    let films = async {
        loop {
            let is_soon_after =
                |ended: std::time::Instant| ended.elapsed() < Duration::from_secs(2);
            let shows = match logins.ended() {
                _ if logins.is_running() => 2,
                None => 1,
                Some(ended) if is_soon_after(ended) => 2,
                Some(_) => 3,
            };
            let now = tokio::time::Instant::now();
            film.show(VideoFrame {
                is_key: true,
                data: [shows].into(),
                came: now,
                made: Some(now),
            });
            sleep(Duration::from_millis(20)).await;
        }
    };
    let pictures = window.watch().await;
    let mut video = pictures.get("/video").send().await.unwrap();
    let watches = async {
        // Each has a head of five bytes.
        let (mut data, mut before) = (Vec::new(), false);
        loop {
            data.extend(video.chunk().await.unwrap().unwrap());
            while data.len() >= 5 {
                let length = data[4] as usize;
                if data.len() < 5 + length {
                    break;
                }
                match data[5..5 + length] {
                    [] => {}
                    [1] => before = true,
                    [3] => {
                        assert!(before, "it showed nothing before the login");
                        return;
                    }
                    _ => panic!("frame from the login"),
                }
                data.drain(..5 + length);
            }
        }
    };
    let logs_in = async {
        window.until(|now| now["hidden"].is_null()).await;
        sleep(Duration::from_millis(500)).await;
        let agrees = async {
            window.until(|now| now["hidden"] == "password").await;
            vault.agree();
        };
        let (answer, ()) = tokio::join!(both.ask(login()), agrees);
        assert_eq!(answer.outcome, Ending::Sent);
    };
    let done = async { tokio::join!(watches, logs_in) };
    tokio::select! {
        () = films => unreachable!(),
        done = timeout(EVER, done) => assert!(done.is_ok(), "it never goes on"),
    }
}

/// The video can have more than the screen at its edges.
#[tokio::test]
async fn the_page_hears_the_size_of_the_screen_once_there_was_a_picture() {
    let both = ready(Pretend::asking()).await;
    let (phone, store) = (both.server.phone.clone(), both.server.store.clone());
    let film = Film::default();
    let (screen, desk) = (Arc::new(film.clone()), both.desk.clone());
    let window = window_showing(screen, Language::English, phone.clone(), store, desk).await;
    let pictures = window.watch().await;
    let mut video = pictures.get("/video").send().await.unwrap();
    let still = include_bytes!("../view/pretend-light.png");
    film.has_size_of(still);
    // Something has to come from the iPhone before the page is told.
    film.show(VideoFrame {
        is_key: false,
        data: [1].into(),
        came: tokio::time::Instant::now(),
        made: None,
    });
    let told = async {
        let mut data = Vec::new();
        while data.len() < 13 {
            data.extend(video.chunk().await.unwrap().unwrap());
        }
        data
    };
    let told = timeout(EVER, told).await.expect("it is told soon");
    assert_eq!(told[..5], [2, 0, 0, 0, 8]);
    assert_eq!(told[5..13], still[16..24]);
}

#[tokio::test]
async fn no_still_picture_comes_out_while_a_password_is_typed() {
    let vault = Pretend::asking();
    let both = ready(vault.clone()).await;
    let store = both.server.store.clone();
    store.update(|s| s.protected.clear()).unwrap();
    let window = window_of(both.server.phone.clone(), store, both.desk.clone()).await;
    let (answer, ()) = tokio::join!(both.ask(login()), async {
        wait_while!(!both.desk.logins().is_running());
        let pictures = window.watch().await;
        let still = pictures.get("/still").send().await.unwrap();
        assert_eq!(still.status(), 404);
        assert_eq!(still.headers()["cache-control"], "no-store");
        assert!(still.bytes().await.unwrap().is_empty());
        vault.agree();
    });
    assert_eq!(answer.outcome, Ending::Sent);
}

/// Long before the time to agree is over, or the last key would have gone out.
const AT_ONCE: Duration = Duration::from_secs(20);

/// Then a slow computer has time to do something between two keys.
const KEY: Duration = Duration::from_secs(3);

/// The iPhone may take that long.
fn patient() -> Limits {
    Limits {
        event: Duration::from_secs(20),
        ..quick()
    }
}

/// Runs a login, does something meanwhile, and gives the answer. The question to the
/// vault takes a minute.
async fn while_asked(end: impl AsyncFnOnce(&Both)) -> (Both, Told) {
    let vault = Pretend::new(Duration::from_secs(60));
    let both = ready(vault.clone()).await;
    let (answer, ()) = tokio::join!(both.ask(login()), async {
        wait_while!(!vault.was_asked());
        let began = std::time::Instant::now();
        end(&both).await;
        wait_while!(both.desk.logins().is_running());
        assert!(began.elapsed() < AT_ONCE);
    });
    assert!(both.server.phone.actions().is_empty());
    (both, answer)
}

/// The same after the first key, when all keys together take half a minute.
async fn while_typed(end: impl AsyncFnOnce(&Both)) -> (Both, Told) {
    let both = ready_with(Pretend::new(Duration::ZERO), patient()).await;
    slow_keys(&both.server.phone, KEY);
    let (answer, ()) = tokio::join!(both.ask(login()), async {
        in_use(&both.server.phone).await;
        let began = std::time::Instant::now();
        end(&both).await;
        wait_while!(both.desk.logins().is_running());
        assert!(began.elapsed() < AT_ONCE);
    });
    let typed = both.server.phone.actions().len();
    assert!(typed < PASSWORD.len());
    assert!(!both.server.phone.is_held());
    (both, answer)
}

async fn stop_the_login(both: &Both) {
    assert!(keeper::end_login(&both.dir).await);
}

async fn take(both: &Both) {
    both.server.store.update(|s| s.take()).unwrap();
}

#[tokio::test]
async fn ohand_stop_ends_a_login_and_the_server_goes_on() {
    let (both, answer) = while_asked(stop_the_login).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::NotSent, "stopped")
    );
    let why = &answer.reason.unwrap().message;
    assert!(why.contains("ohand stop"));
    goes_on(&both).await;

    let (both, answer) = while_typed(stop_the_login).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::Unknown, "stopped")
    );
    assert!(both.logged() == [line("login", "unknown")]);
    slow_keys(&both.server.phone, Duration::ZERO);
    goes_on(&both).await;
    // Only the owner starts it again, by allowing it once more.
    assert_eq!(code(&both.ask(login()).await), "tried_already");
}

async fn goes_on(both: &Both) {
    // Now there is no login any more, so nothing ends.
    assert!(!keeper::end_login(&both.dir).await);
    let home = Request::Go {
        to: Go::Home,
        show: false,
    };
    assert_eq!(both.ask(home).await.outcome, Ending::Sent);
}

/// Another command.
fn goes_home_and_waits(seconds: f64) -> Request {
    Request::Batch {
        read: false,
        steps: vec![Step::Go { to: Go::Home }, Step::Wait { seconds }],
        capture: None,
        show: false,
    }
}

#[tokio::test]
async fn ohand_stop_ends_nothing_but_a_login() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    let (answer, ()) = tokio::join!(both.ask(goes_home_and_waits(2.0)), async {
        in_use(&both.server.phone).await;
        assert!(!keeper::end_login(&both.dir).await);
    });
    assert_eq!(answer.outcome, Ending::Sent);
}

#[tokio::test]
async fn taking_control_ends_a_login_at_once() {
    let (_, answer) = while_asked(take).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::NotSent, "taken_over")
    );
    let (_, answer) = while_typed(take).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::Unknown, "taken_over")
    );
}

#[tokio::test]
async fn a_command_that_leaves_ends_its_login_at_once() {
    let vault = Pretend::new(Duration::from_secs(60));
    let both = ready(vault.clone()).await;
    tokio::select! {
        _ = both.ask(login()) => panic!("nobody agreed"),
        () = async { wait_while!(!vault.was_asked()) } => {}
    }
    let began = std::time::Instant::now();
    wait_while!(both.desk.logins().is_running());
    assert!(began.elapsed() < AT_ONCE);
}

#[tokio::test]
async fn others_do_not_wait_long_for_an_owner_who_does_not_agree() {
    let (dir, phone) = (folder(), Fake::default());
    phone.shows(sign_in());
    allow(&dir).await;
    let session = Session::start(phone.clone(), quick(), Rules::in_folder(dir.clone()));
    let vault = Pretend::new(Duration::from_secs(60));
    let soon = Duration::from_millis(100);
    let mut session = session.with_vault(vault).agreeing_within(soon);
    let answer = session.handle(&login(), &|_| {}).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::NotSent, "vault_failed")
    );
    assert!(phone.actions().is_empty());
    // The owner is not asked again at once.
    let again = session.handle(&login(), &|_| {}).await;
    assert_eq!(code(&again), "tried_already");
    let _ = std::fs::remove_dir_all(&dir);
}

/// It would tell how many readings there are, and so about how long the password is.
#[tokio::test]
async fn nobody_hears_of_the_readings_in_between() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    let (memory, stop) = (both.desk.screen_memory(), CancellationToken::new());
    let logins = both.desk.logins().clone();
    let (feed, _telling) = crate::hooks::open_feed(&both.dir, memory, logins, stop.clone());
    let _stop = stop.drop_guard();
    both.ask(Request::Screen).await;
    sleep(Duration::from_millis(300)).await;
    let mut heard = feed.listen();
    let answer = both.ask(login()).await;
    assert_eq!(answer.outcome, Ending::Sent);
    sleep(Duration::from_millis(300)).await;
    let mut kinds = Vec::new();
    while let Ok(notice) = heard.try_recv() {
        kinds.push(notice.kind);
    }
    assert!(kinds.len() <= 1, "{kinds:?}");
}

#[tokio::test]
async fn a_pending_login_ends_before_the_vault_answers() {
    for change in ["remove", "replace", "stop"] {
        let vault = Pretend::asking();
        let both = ready(vault.clone()).await;
        let request = Request::Login {
            entry: "Shop".into(),
            submit: true,
        };
        let mut asking = std::pin::pin!(both.ask(request));
        tokio::select! {
            _ = &mut asking => panic!("nobody agreed yet"),
            () = async { wait_while!(!vault.was_asked()) } => {}
        }
        let reason = match change {
            "remove" => {
                logins::remove(&both.dir, "Shop", Language::English).unwrap();
                "not_allowed"
            }
            "replace" => {
                // Same name, item and app, but a new grant.
                allow(&both.dir).await;
                "not_allowed"
            }
            _ => {
                stop_the_login(&both).await;
                "stopped"
            }
        };
        let answer = timeout(Duration::from_secs(5), &mut asking)
            .await
            .expect("still waiting for the vault");
        assert_eq!((answer.outcome, code(&answer)), (Ending::NotSent, reason));
        assert!(!both.desk.logins().is_running());
        // The provider future has already been dropped before late approval.
        assert!(vault.finished.is_cancelled());
        allow(&both.dir).await;
        vault.agree();
        assert_eq!(vault.asked.load(Ordering::SeqCst), 1);
        assert_eq!(vault.supplied.load(Ordering::SeqCst), 0);
        assert!(both.server.phone.actions().is_empty());
    }
}

// Only accepting the reply clears the pending mark on the other name.
fn alias_pending(dir: &Path) -> bool {
    let data = std::fs::read(dir.join("vault.json")).unwrap();
    let saved: Value = serde_json::from_slice(&data).unwrap();
    let entries = saved["allowed"].as_array().unwrap();
    let alias = entries.iter().find(|a| a["entry"] == "shop1").unwrap();
    match alias.get("asked") {
        Some(Value::Number(_)) => true,
        Some(Value::Null) => false,
        _ => panic!("missing pending mark"),
    }
}

#[tokio::test]
async fn a_refusal_before_asking_does_not_use_up_the_try() {
    let vault = Pretend::new(Duration::ZERO);
    let both = with_agent(vault.clone()).await;
    allow_as(&both.dir, "shop1", None, || {}).await.unwrap();
    let id = &both.server.id;
    let agent = logins::Agent {
        id: id.clone(),
        since: both.server.store.read().unwrap().connections[id].created,
    };
    let rules = Rules::in_folder(both.dir.clone());
    let session = Session::start(both.server.phone.clone(), quick(), rules);
    let mut session = session.with_vault(vault.clone());
    session.log_in_for(Some(crate::cli::session::For {
        agent,
        may_go_on: Arc::new(|| Err("permission ended".into())),
        typing: CancellationToken::new(),
    }));
    let answer = session.handle(&login(), &|_| {}).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::NotSent, "not_allowed")
    );
    assert!(!vault.was_asked());
    assert!(both.server.phone.actions().is_empty());
    assert!(!alias_pending(&both.dir));
    let retry = agent_logs_in(&both).await;
    assert!(retry["structuredContent"]["outcome"] == "sent");
    assert_eq!(vault.asked.load(Ordering::SeqCst), 1);
}

fn damage_list(dir: &Path) {
    std::fs::write(dir.join("vault.json"), "private-list-marker").unwrap();
}

#[tokio::test]
async fn a_damaged_list_ends_the_wait_for_the_vault() {
    let (_, answer) = while_asked(async |both: &Both| damage_list(&both.dir)).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::NotSent, "rules_unreadable")
    );
}

#[tokio::test]
async fn a_damaged_list_stops_the_next_key() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    let dir = both.dir.clone();
    both.server.phone.during_input(move || damage_list(&dir));
    let answer = both.ask(login()).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::Unknown, "rules_unreadable")
    );
    assert_eq!(both.server.phone.actions().len(), 1);
    assert!(!both.server.phone.is_held());
}

#[tokio::test]
async fn an_agent_does_not_hear_of_damage_while_waiting() {
    let damage = async |both: &Both| damage_list(&both.dir);
    let answer = while_an_agent_is_asked(damage).await;
    assert!(detail(&answer).contains("did not allow you"));
    assert!(!answer.to_string().contains("private-list-marker"));
}

#[tokio::test]
async fn a_grant_revoked_as_the_vault_replies_stops_before_acceptance() {
    for revoke in [false, true] {
        let vault = Pretend::asking();
        let both = ready(vault.clone()).await;
        allow_as(&both.dir, "shop1", None, || {}).await.unwrap();
        if revoke {
            let dir = both.dir.clone();
            // No yield between producing the secret, revoking and returning it.
            *vault.on_supply.lock().unwrap() = Some(Box::new(move || {
                logins::remove(&dir, "Shop", Language::English).unwrap();
            }));
        }
        let request = Request::Login {
            entry: "Shop".into(),
            submit: true,
        };
        let (answer, ()) = tokio::join!(both.ask(request), async {
            wait_while!(!vault.was_asked());
            assert!(alias_pending(&both.dir));
            vault.agree();
        });
        assert_eq!(vault.asked.load(Ordering::SeqCst), 1);
        assert_eq!(vault.supplied.load(Ordering::SeqCst), 1);
        assert_eq!(alias_pending(&both.dir), revoke);
        let actions = both.server.phone.actions();
        let submit = format!("key {}", crate::control::keys::Stroke::RETURN.key);
        let returns = actions.iter().filter(|a| **a == submit).count();
        assert_eq!(returns, usize::from(!revoke));
        if revoke {
            assert_eq!(
                (answer.outcome, code(&answer)),
                (Ending::NotSent, "not_allowed")
            );
            assert!(actions.is_empty());
        } else {
            assert_eq!(answer.outcome, Ending::Sent);
            assert_eq!(actions.len(), PASSWORD.len() + 1);
            assert!(actions.last() == Some(&submit));
        }
    }
}

/// Whatever ends a login, it stays ended when the owner agrees a moment later.
#[tokio::test]
async fn nothing_is_typed_when_the_vault_answers_after_the_end() {
    let ways: [fn(&Both); 5] = [
        |both| assert!(both.desk.logins().end()),
        |both| {
            let desk = both.desk.clone();
            tokio::spawn(async move { desk.close().await });
        },
        |both| {
            both.server.store.update(|s| s.take()).unwrap();
        },
        |both| {
            both.server.store.update(|s| s.take()).unwrap();
            both.server.store.update(|s| s.give()).unwrap();
        },
        |both| {
            logins::remove(&both.dir, "Shop", Language::English).unwrap();
        },
    ];
    let try_one = async |end: fn(&Both)| {
        let vault = Pretend::asking();
        let both = ready(vault.clone()).await;
        let (answer, ()) = tokio::join!(both.ask(login()), async {
            wait_while!(!vault.was_asked());
            end(&both);
        });
        assert_eq!(answer.outcome, Ending::NotSent);
        vault.agree();
        sleep(Duration::from_millis(1500)).await;
        assert!(both.server.phone.actions().is_empty());
    };
    let [a, b, c, d, e] = ways.map(try_one);
    tokio::join!(a, b, c, d, e);

    // The command leaves.
    let vault = Pretend::asking();
    let both = ready(vault.clone()).await;
    tokio::select! {
        _ = both.ask(login()) => panic!("nobody agreed yet"),
        () = async { wait_while!(!vault.was_asked()) } => {}
    }
    wait_while!(both.desk.logins().is_running());
    vault.agree();
    sleep(Duration::from_millis(1500)).await;
    assert!(both.server.phone.actions().is_empty());
}

#[tokio::test]
async fn taking_the_entry_back_ends_the_typing() {
    let (_, answer) = while_typed(async |both: &Both| {
        logins::remove(&both.dir, "Shop", Language::English).unwrap();
        wait_while!(both.desk.logins().is_running());
    })
    .await;
    assert_eq!(answer.outcome, Ending::Unknown);
}

#[tokio::test]
async fn a_login_that_waits_is_ended_too() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    // It would have its turn after 40 seconds.
    let ended = async {
        in_use(&both.server.phone).await;
        let stop = async {
            wait_while!(both.desk.waiting() == 0);
            stop_the_login(&both).await;
        };
        tokio::join!(both.ask(login()), stop).0
    };
    let answer = tokio::select! {
        other = both.ask(goes_home_and_waits(40.0)) => panic!("it is over: {other:?}"),
        answer = ended => answer,
    };
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::NotSent, "stopped")
    );
    // Only the other command did something, and the entry was not tried.
    assert_actions(&both.server.phone.actions(), &["home".into()]);
    both.server.phone.show(app_in_front(APP));
    // The other one was cut off, so somebody has to look first.
    both.ask(Request::Screen).await;
    let answer = both.ask(login()).await;
    assert_eq!(answer.outcome, Ending::Sent);
}

fn lock() -> Request {
    Request::Key {
        key: crate::cli::answer::Key::Lock,
        capture: None,
        show: false,
    }
}

#[tokio::test]
async fn turning_the_screen_off_does_not_wait_for_a_login() {
    let locks = async |both: &Both| {
        assert_eq!(both.ask(lock()).await.outcome, Ending::Sent);
    };
    let vault = Pretend::new(Duration::from_secs(60));
    let both = ready(vault.clone()).await;
    let began = std::time::Instant::now();
    let (answer, ()) = tokio::join!(both.ask(login()), async {
        wait_while!(!vault.was_asked());
        locks(&both).await;
    });
    assert!(began.elapsed() < AT_ONCE);
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::NotSent, "stopped")
    );
    assert_actions(&both.server.phone.actions(), &["lock".into()]);

    let both = ready(Pretend::new(Duration::ZERO)).await;
    slow_keys(&both.server.phone, Duration::from_millis(500));
    let (answer, ()) = tokio::join!(both.ask(login()), async {
        in_use(&both.server.phone).await;
        locks(&both).await;
    });
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::Unknown, "stopped")
    );
    let actions = both.server.phone.actions();
    assert!(actions.last().is_some_and(|action| action == "lock"));
    assert!(actions.len() <= PASSWORD.len());
}

/// The same without the server, where a process in the background types.
#[tokio::test]
async fn turning_the_screen_off_ends_a_login_without_the_server_too() {
    for (takes, outcome) in [(60, Ending::NotSent), (0, Ending::Unknown)] {
        let (dir, phone) = (folder(), Fake::default());
        phone.shows(sign_in());
        allow(&dir).await;
        slow_keys(&phone, Duration::from_millis(500));
        let vault = Pretend::new(Duration::from_secs(takes));
        let address = address(&dir);
        let idle = Duration::from_secs(60);
        let keeping = keeper::keep_with(&dir, address.clone(), phone.clone(), idle, vault.clone());
        let ask = async |request: Request| {
            let answer = keeper::ask(&dir, &address, &request, &|_| {}, &|| {});
            answer.await.unwrap()
        };
        let asking = async {
            wait_while!(keeper::describe(&dir).await.is_none());
            let began = std::time::Instant::now();
            let (answer, ()) = tokio::join!(ask(login()), async {
                match takes {
                    0 => in_use(&phone).await,
                    _ => wait_while!(!vault.was_asked()),
                }
                assert_eq!(ask(lock()).await.outcome, Ending::Sent);
            });
            assert!(began.elapsed() < AT_ONCE);
            assert_eq!((answer.outcome, code(&answer)), (outcome, "stopped"));
        };
        tokio::select! {
            ended = keeping => panic!("{ended:?}"),
            () = asking => {}
        }
        let actions = phone.actions();
        assert!(actions.last().is_some_and(|action| action == "lock"));
        assert!(actions.len() <= PASSWORD.len());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// --- For an agent ---

/// What the owner says to the question, and what happens meanwhile.
async fn allow_as(
    dir: &Path,
    entry: &str,
    agent: Option<&str>,
    meanwhile: impl Fn() + Send + Sync + 'static,
) -> Result<String> {
    let person = logins::Person::new(Language::English, move |_| {
        meanwhile();
        Box::pin(async { Some("yes".into()) })
    });
    let vault = Pretend::new(Duration::ZERO);
    let person = Some(&person);
    logins::allow(dir, &*vault, person, entry, APP, agent, Language::English).await
}

/// The agent of the server has the entry "Shop".
async fn with_agent(vault: Arc<Pretend>) -> Both {
    let both = ready_with(vault, patient()).await;
    let id = Some(&*both.server.id);
    allow_as(&both.dir, "Shop", id, || {}).await.unwrap();
    both
}

fn shop() -> Value {
    json!({ "entry": "Shop" })
}

async fn agent_logs_in(both: &Both) -> Value {
    result(both.server.call("iphone_login", shop())).await
}

async fn has_tool(both: &Both, token: &str) -> bool {
    let list = both.server.modern(Some(token), "tools/list", json!({}));
    names(&result(list).await).contains(&"iphone_login")
}

fn detail(answer: &Value) -> &str {
    let content = &answer["structuredContent"];
    assert_eq!(content["outcome"], "not_sent");
    content["detail"].as_str().unwrap()
}

#[tokio::test]
async fn an_agent_logs_in_with_the_entry_that_the_owner_allowed_it() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    let answer = agent_logs_in(&both).await;
    // No times, no picture, and nothing about the field.
    assert!(answer["structuredContent"] == json!({ "outcome": "sent" }));
    assert_eq!(answer["content"].as_array().unwrap().len(), 1);
    assert_eq!(both.server.phone.actions().len(), PASSWORD.len());

    let who = ("Test".into(), "iphone_login".into(), "sent".into());
    assert!(both.logged() == [who]);
    let events = both.desk.live().events();
    let event = events.last().unwrap();
    assert_eq!((event.agent.as_deref(), event.length), (Some("Test"), None));
    assert!(!event.is_command);
}

/// The other test of this has no entry, so its agent does not get this tool.
#[tokio::test]
async fn an_agent_with_an_entry_does_not_have_to_read_much_either() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    let mine = Some(&*both.server.tokens.access);
    let list = result(both.server.modern(mine, "tools/list", json!({}))).await;
    assert!(names(&list).contains(&"iphone_login"));
    let tools = list["tools"].as_array().unwrap();
    let size = |tool: &Value| tool.to_string().chars().count();
    let all: usize = tools.iter().map(size).sum();
    println!("Tools with a login entry: {all} characters");
    assert!(all <= TOOLS_AT_MOST, "{all} characters");
}

async fn agent_checks(both: &Both, who: &Tokens) -> Value {
    let order = json!({ "entry": "Shop", "check": true });
    call(both, who, "iphone_login", order).await
}

#[tokio::test]
async fn an_agent_can_check_a_login_first_and_nothing_happens() {
    let vault = Pretend::new(Duration::ZERO);
    let both = with_agent(vault.clone()).await;
    protect_nothing(&both);
    let (mine, phone) = (&both.server.tokens, &both.server.phone);
    let entries = std::fs::read(both.dir.join("vault.json")).unwrap();
    let armed = phone.preparations();
    let good = agent_checks(&both, mine).await;
    assert!(good["isError"] != true);
    let said = &good["structuredContent"];
    let only: Vec<_> = said.as_object().unwrap().keys().collect();
    assert!(only == ["detail", "not_checked", "outcome"]);
    assert!(detail(&good).contains("no promise"));
    let left = said["not_checked"].as_array().unwrap();
    assert!(left.len() == 1 && left[0].as_str().unwrap().contains("vault"));
    assert_eq!(good["content"].as_array().unwrap().len(), 1);
    let logged = |result: &str| ("Test".into(), "iphone_login".into(), result.into());
    assert!(both.logged() == [logged("checked")]);

    // What stops a login is said in the same words.
    let mut full = sign_in();
    full.elements[0].value = Some("•••".into());
    let mut without = sign_in();
    without.elements.remove(0);
    for (app, screen) in [(APP, full), (APP, without), (MAPS_APP, sign_in())] {
        phone.show(app_in_front(app));
        phone.shows(screen);
        let check = agent_checks(&both, mine).await;
        assert!(check["isError"] == true);
        assert!(check == agent_logs_in(&both).await);
        assert!(!check.to_string().contains("Shop"));
    }
    assert!(both.logged().contains(&logged("failed")));
    assert!(!format!("{:?}", both.logged()).contains("Shop"));
    assert!(!vault.was_asked());
    assert!(phone.actions().is_empty());
    assert_eq!(phone.preparations(), armed);
    assert!(std::fs::read(both.dir.join("vault.json")).unwrap() == entries);
    assert!(logins::screens::all(&both.dir).unwrap().is_empty());
    assert_open(&both, &another(&both), "Password").await;

    // The one try is still there, and afterwards a check says that it is gone.
    phone.show(app_in_front(APP));
    phone.shows(sign_in());
    let content = agent_logs_in(&both).await;
    assert!(content["structuredContent"] == json!({ "outcome": "sent" }));
    let used = agent_checks(&both, mine).await;
    assert!(detail(&used).contains("cannot be used now"));
    assert!(used == agent_logs_in(&both).await);
}

#[tokio::test]
async fn a_check_does_not_tell_an_agent_whether_an_entry_is_there() {
    let vault = Pretend::new(Duration::ZERO);
    let both = with_agent(vault.clone()).await;
    protect_nothing(&both);
    let other = another(&both);
    // Somebody else's.
    let first = agent_checks(&both, &other).await;
    assert!(detail(&first).contains("did not allow you"));
    let real = call(&both, &other, "iphone_login", shop()).await;
    assert!(real == first);
    both.server.phone.show(app_in_front(MAPS_APP));
    assert!(agent_checks(&both, &other).await == first);
    logins::remove(&both.dir, "Shop", Language::English).unwrap();
    assert!(agent_checks(&both, &other).await == first);
    std::fs::write(both.dir.join("vault.json"), "{}").unwrap();
    assert!(agent_checks(&both, &other).await == first);
    // The fifth, and from then on it hears nothing at all.
    assert!(agent_checks(&both, &other).await == first);
    let often = agent_checks(&both, &other).await;
    assert!(detail(&often).contains("too often"));
    assert!(!vault.was_asked());
    both.server.assert_untouched();
}

/// Gives this agent an entry of its own for the same login.
fn has_entry(both: &Both, id: &str) {
    let file = both.dir.join("vault.json");
    let mut list: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let mut one = list["allowed"][0].clone();
    let since = both.server.store.read().unwrap().connections[id].created;
    one["entry"] = id.into();
    one["agent"] = json!({ "id": id, "since": since });
    list["allowed"].as_array_mut().unwrap().push(one);
    std::fs::write(&file, list.to_string()).unwrap();
}

#[tokio::test]
async fn agents_can_only_check_a_login_so_often() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    let resource = both.server.site.resource();
    let more = || connect(&both.server.store, Rights::ALL, &resource);
    let is_too_many = |answer: &Value| detail(answer).contains("too often");
    let uses_up = async |who: &Tokens| {
        for _ in 0..5 {
            assert!(!is_too_many(&agent_checks(&both, who).await));
        }
        let often = agent_checks(&both, who).await;
        assert!(is_too_many(&often));
        often
    };
    // Those without an entry take nothing from the others, and hear the same.
    let without = [more().1, more().1, more().1];
    let mut often = Vec::new();
    for who in &without {
        often.push(uses_up(who).await);
    }
    let others = [more(), more(), more()];
    others.iter().for_each(|(id, _)| has_entry(&both, id));
    let mine = &both.server.tokens;
    for who in [mine, &others[0].1, &others[1].1] {
        often.push(uses_up(who).await);
    }
    often.push(agent_checks(&both, &others[2].1).await);
    assert!(is_too_many(&often[0]) && often.iter().all(|said| *said == often[0]));
    assert!(!is_too_many(&agent_checks(&both, &more().1).await));
    // Those of the commands are counted apart, and a login needs no check.
    let entry = "Shop".into();
    let command = both.ask(Request::CheckLogin { entry }).await;
    assert_eq!(code(&command), "not_allowed");
    let answer = agent_logs_in(&both).await;
    assert_eq!(answer["structuredContent"]["outcome"], "sent");
}

#[tokio::test]
async fn a_check_of_a_login_says_that_the_user_took_control_meanwhile() {
    let mut heard = Vec::new();
    for has_field in [true, false] {
        let both = with_agent(Pretend::new(Duration::ZERO)).await;
        let phone = &both.server.phone;
        if !has_field {
            let mut without = sign_in();
            without.elements.remove(0);
            phone.shows(without);
        }
        let store = both.server.store.clone();
        phone.after_reading(move || {
            store.update(|s| s.take()).unwrap();
        });
        let answer = agent_checks(&both, &both.server.tokens).await;
        assert_eq!(answer["isError"], true);
        let (_, _, result) = both.logged().pop().unwrap();
        assert_eq!(result, "failed (taken over)");
        heard.push(answer);
    }
    assert!(heard[0] == heard[1]);
}

/// Also with an entry of its own, a check says no more than a login.
#[tokio::test]
async fn a_check_of_a_login_says_nothing_of_an_app_that_is_closed_to_the_agent() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    protect_nothing(&both);
    logins::screens::close(&both.dir, APP, None).unwrap();
    let mine = &both.server.tokens;
    let first = agent_checks(&both, mine).await;
    assert!(detail(&first).contains("ohand vault share"));
    assert!(first == agent_logs_in(&both).await);
    let mut without = sign_in();
    without.elements.remove(0);
    both.server.phone.shows(without);
    assert!(agent_checks(&both, mine).await == first);
    goes_to(&both, MAPS_APP).await;
    assert!(agent_checks(&both, mine).await == first);
    both.server.assert_untouched();
}

#[tokio::test]
async fn only_who_has_an_entry_sees_the_tool() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    let store = &both.server.store;
    let resource = both.server.site.resource();
    let (_, other) = connect(store, Rights::ALL, &resource);
    let mine = &*both.server.tokens.access;
    assert!(!has_tool(&both, mine).await, "it is for the commands");
    allow_as(&both.dir, "Shop", Some(&both.server.id), || {})
        .await
        .unwrap();
    assert!(has_tool(&both, mine).await);
    assert!(!has_tool(&both, &other.access).await);
    logins::remove(&both.dir, "Shop", Language::English).unwrap();
    assert!(!has_tool(&both, mine).await);
}

#[tokio::test]
async fn an_agent_cannot_tell_whether_an_entry_is_there() {
    let vault = Pretend::new(Duration::ZERO);
    let both = ready(vault.clone()).await;
    let resource = both.server.site.resource();
    let (other, _) = connect(&both.server.store, Rights::ALL, &resource);
    let ask = async || {
        let answer = agent_logs_in(&both).await;
        assert!(detail(&answer).contains("did not allow you"));
        answer
    };
    // It is for the commands.
    let first = ask().await;
    allow_as(&both.dir, "Shop", Some(&other), || {})
        .await
        .unwrap();
    assert!(ask().await == first);
    // Another app is in front, which would say more.
    both.server.phone.show(app_in_front("com.example.other"));
    assert!(ask().await == first);
    both.server.phone.show(app_in_front(APP));
    logins::remove(&both.dir, "Shop", Language::English).unwrap();
    assert!(ask().await == first);
    std::fs::write(both.dir.join("vault.json"), "{}").unwrap();
    assert!(ask().await == first);
    assert!(!vault.was_asked());
    assert!(both.server.phone.actions().is_empty());
    let log = format!("{:?}", both.logged());
    assert!(log.contains("iphone_login") && !log.contains("Shop"));
}

#[tokio::test]
async fn a_command_does_not_use_the_entry_of_an_agent() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    let answer = both.ask(login()).await;
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::NotSent, "not_allowed")
    );
}

fn mark_cut(saved: &mut Value) {
    let entries = saved
        .get_mut("allowed")
        .and_then(Value::as_array_mut)
        .expect("missing entries");
    assert!(entries.len() == 2, "expected two login entries");
    for entry in entries {
        assert!(entry["is_cut"] == false, "expected an uncut login");
        entry["is_cut"] = true.into();
    }
}

#[test]
fn a_grant_mismatch_has_a_fixed_diagnostic() {
    let spaced = r#"{"allowed":[{"is_cut" : false},{"is_cut" : false}],"note":"grant-sentinel"}"#;
    let mut saved: Value = serde_json::from_str(spaced).unwrap();
    mark_cut(&mut saved);
    assert!(saved["allowed"][0]["is_cut"] == true && saved["allowed"][1]["is_cut"] == true);
    assert!(saved["note"] == "grant-sentinel", "unrelated field changed");
    let failure = std::panic::catch_unwind(move || mark_cut(&mut saved))
        .expect_err("accepted an already cut login");
    assert!(failure.downcast_ref::<&str>() == Some(&"expected an uncut login"));
}

#[tokio::test]
async fn an_agent_hears_the_same_however_the_last_try_went() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    // The same item for the commands, under its ID.
    allow_as(&both.dir, "shop1", None, || {}).await.unwrap();
    let mine = Request::Login {
        entry: "shop1".into(),
        submit: false,
    };
    assert_eq!(both.ask(mine).await.outcome, Ending::Sent);
    let typed = agent_logs_in(&both).await;
    let file = both.dir.join("vault.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    mark_cut(&mut saved);
    std::fs::write(&file, saved.to_string()).unwrap();
    assert!(agent_logs_in(&both).await == typed);
    assert!(detail(&typed).contains("cannot be used now"));
}

/// Ends the login of an agent while the vault is asked, which answers right after that.
async fn while_an_agent_is_asked(end: impl AsyncFnOnce(&Both)) -> Value {
    let vault = Pretend::asking();
    let both = with_agent(vault.clone()).await;
    let (answer, ()) = tokio::join!(agent_logs_in(&both), async {
        wait_while!(!vault.was_asked());
        end(&both).await;
        vault.agree();
    });
    wait_while!(both.desk.logins().is_running());
    assert!(both.server.phone.actions().is_empty());
    detail(&answer);
    answer
}

#[tokio::test]
async fn an_agent_types_nothing_once_its_permission_has_ended() {
    let disconnect = async |both: &Both| {
        let id = &both.server.id;
        assert!(both.server.store.update(|s| s.disconnect(id)).unwrap());
    };
    let give_to_another = async |both: &Both| {
        let resource = both.server.site.resource();
        let (other, _) = connect(&both.server.store, Rights::ALL, &resource);
        allow_as(&both.dir, "Shop", Some(&other), || {})
            .await
            .unwrap();
    };
    let take_and_give = async |both: &Both| {
        both.server.store.update(|s| s.take()).unwrap();
        both.server.store.update(|s| s.give()).unwrap();
    };
    let stop = async |both: &Both| stop_the_login(both).await;
    tokio::join!(
        while_an_agent_is_asked(disconnect),
        while_an_agent_is_asked(give_to_another),
        while_an_agent_is_asked(take_and_give),
        while_an_agent_is_asked(stop),
    );
}

#[tokio::test]
async fn disconnecting_an_agent_ends_its_typing() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    slow_keys(&both.server.phone, KEY);
    let (answer, ()) = tokio::join!(agent_logs_in(&both), async {
        in_use(&both.server.phone).await;
        let id = &both.server.id;
        assert!(both.server.store.update(|s| s.disconnect(id)).unwrap());
    });
    assert_eq!(answer["structuredContent"]["outcome"], "unknown");
    assert!(both.server.phone.actions().len() < PASSWORD.len());
    assert!(!both.server.phone.is_held());
}

#[tokio::test]
async fn an_agent_that_leaves_ends_its_login_only_before_the_first_key() {
    let vault = Pretend::asking();
    let both = with_agent(vault.clone()).await;
    tokio::select! {
        _ = agent_logs_in(&both) => panic!("nobody agreed yet"),
        () = async { wait_while!(!vault.was_asked()) } => {}
    }
    wait_while!(both.desk.logins().is_running());
    vault.agree();
    assert!(both.server.phone.actions().is_empty());

    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    slow_keys(&both.server.phone, Duration::from_secs(1));
    tokio::select! {
        _ = agent_logs_in(&both) => panic!("it is too fast"),
        () = in_use(&both.server.phone) => {}
    }
    wait_while!(both.desk.logins().is_running());
    assert_eq!(both.server.phone.actions().len(), PASSWORD.len());
    wait_while!(both.logged().is_empty());
    // It does not know how that ended, so it looks before it goes on.
    let open = both.server.outcome("iphone_open_app", open_app()).await;
    assert_eq!(open.0, "not_sent", "{open:?}");
}

#[tokio::test]
async fn an_agent_needs_both_permissions_to_log_in() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    let id = both.server.id.clone();
    let only_control = |s: &mut state::State| {
        s.connections.get_mut(&id).unwrap().rights.read = false;
    };
    both.server.store.update(only_control).unwrap();
    assert!(!has_tool(&both, &both.server.tokens.access).await);
    let mine = agent_logs_in(&both).await;
    let none = json!({ "entry": "None" });
    let none = result(both.server.call("iphone_login", none)).await;
    assert!(mine == none);
    detail(&mine);
    assert!(both.server.phone.actions().is_empty());
    let why = allow_as(&both.dir, "Shop", Some(&id), || {})
        .await
        .unwrap_err();
    assert!(why.to_string().contains("see and control"));
}

#[tokio::test]
async fn an_entry_is_for_one_connection_and_ends_with_it() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    let id = both.server.id.clone();
    // Its name is not enough.
    let why = allow_as(&both.dir, "Shop", Some("Test"), || {})
        .await
        .unwrap_err();
    assert!(why.to_string().contains("ohand connections"));
    // The connection in the question is gone when the owner agrees.
    let (store, gone) = (both.server.store.clone(), id.clone());
    let again = move || {
        let since = |s: &mut state::State| s.connections.get_mut(&gone).unwrap().created += 1;
        store.update(since).unwrap();
    };
    let why = allow_as(&both.dir, "Shop", Some(&id), again)
        .await
        .unwrap_err();
    assert!(why.to_string().contains("nothing was allowed"));

    allow_as(&both.dir, "Shop", Some(&id), || {}).await.unwrap();
    let list = logins::describe(&both.dir, Language::English).unwrap();
    assert!(list.contains("only for the agent Test"));
    // Another connection that happens to have the same ID.
    let since = |s: &mut state::State| s.connections.get_mut(&id).unwrap().created += 1;
    both.server.store.update(since).unwrap();
    assert!(!has_tool(&both, &both.server.tokens.access).await);
    detail(&agent_logs_in(&both).await);
    let list = logins::describe(&both.dir, Language::English).unwrap();
    assert!(list.contains("not connected any more"));
}

#[tokio::test]
async fn an_entry_that_is_taken_back_types_no_more_within_a_moment() {
    let both = ready_with(Pretend::new(Duration::ZERO), patient()).await;
    slow_keys(&both.server.phone, KEY);
    let (answer, ()) = tokio::join!(both.ask(login()), async {
        in_use(&both.server.phone).await;
        logins::remove(&both.dir, "Shop", Language::English).unwrap();
    });
    assert_eq!(
        (answer.outcome, code(&answer)),
        (Ending::Unknown, "not_allowed")
    );
    // It would be asked again only after a group of five.
    let typed = both.server.phone.actions().len();
    assert!(typed < 5);
}

#[tokio::test]
async fn a_login_that_ends_during_a_key_presses_no_other_and_says_why() {
    for (is_taken, why) in [(true, "taken_over"), (false, "not_allowed")] {
        let both = ready(Pretend::new(Duration::ZERO)).await;
        let (store, dir) = (both.server.store.clone(), both.dir.clone());
        both.server.phone.during_input(move || match is_taken {
            true => drop(store.update(|s| s.take()).unwrap()),
            false => drop(logins::remove(&dir, "Shop", Language::English).unwrap()),
        });
        let answer = both.ask(login()).await;
        assert_eq!((answer.outcome, code(&answer)), (Ending::Unknown, why));
        assert_eq!(both.server.phone.actions().len(), 1);
        assert!(!both.server.phone.is_held());
    }
}

/// Counts the messages while the login runs, and those until a second after its answer.
async fn told_meanwhile(both: &Both, message: ToKeeper) -> (usize, usize) {
    let mut client = wire::connect(&both.dir).await.unwrap();
    wire::send(&mut client, &message, &[]).await.unwrap();
    // What is so before.
    let mut next = async |longest: Duration| {
        let heard = wire::receive::<FromKeeper>(&mut client);
        timeout(longest, heard)
            .await
            .is_ok_and(|heard| heard.is_ok())
    };
    while next(Duration::from_millis(300)).await {}
    let login = both.ask(login());
    tokio::pin!(login);
    let (mut during, mut after) = (0, 0);
    let answer = loop {
        tokio::select! {
            biased;
            answer = &mut login => break answer,
            is_told = next(Duration::from_secs(60)) => {
                assert!(is_told, "it hung up");
                match both.desk.logins().is_running() {
                    true => during += 1,
                    false => after += 1,
                }
            }
        }
    };
    assert_eq!(answer.outcome, Ending::Sent);
    while next(Duration::from_secs(1)).await {
        after += 1;
    }
    (during, after)
}

#[tokio::test]
async fn whoever_follows_the_screen_hears_of_a_login_once_it_is_over() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    slow_keys(&both.server.phone, Duration::from_millis(100));
    both.ask(Request::Screen).await;
    let (version, address) = (wire::VERSION.to_owned(), both.address.clone());
    let (during, after) = told_meanwhile(&both, ToKeeper::Moves { version, address }).await;
    assert!(during == 0 && after <= 2, "{during} {after}");
    allow(&both.dir).await;
    // Then the state says more, and the first key changes that.
    let read = Request::Read {
        json: false,
        ids: false,
        part: super::Part::All,
    };
    assert!(both.ask(read).await.reason.is_none());
    let (version, address) = (wire::VERSION.to_owned(), both.address.clone());
    let (during, after) = told_meanwhile(&both, ToKeeper::Follow { version, address }).await;
    assert!(during == 0 && after <= 2, "{during} {after}");
}

/// What `ohand state` and a new `ohand state --watch` say again and again: before `login`,
/// while keys go out, and for a second after it.
async fn states_around(
    dir: &Path,
    address: &Address,
    phone: &Fake,
    login: impl Future<Output = Told>,
) -> [Vec<Value>; 3] {
    let (version, address) = (wire::VERSION.to_owned(), address.clone());
    let one = async |message: &ToKeeper| {
        let mut client = wire::connect(dir).await.unwrap();
        wire::send(&mut client, message, &[]).await.unwrap();
        let heard = wire::receive::<FromKeeper>(&mut client).await.unwrap().0;
        let FromKeeper::State(state) = heard else {
            panic!("no state");
        };
        serde_json::to_value(state).unwrap()
    };
    let state = ToKeeper::State {
        version: version.clone(),
        address: address.clone(),
    };
    let follow = ToKeeper::Follow { version, address };
    let (before, during, after) = (vec![one(&state).await], Mutex::new(Vec::new()), async {
        let mut after = Vec::new();
        let until = std::time::Instant::now() + Duration::from_secs(1);
        while std::time::Instant::now() < until {
            after.push(one(&state).await);
            after.push(one(&follow).await);
        }
        after
    });
    let polling = async {
        loop {
            for message in [&state, &follow] {
                let said = one(message).await;
                // From the first key until before the last one.
                if (1..PASSWORD.len()).contains(&phone.actions().len()) {
                    during.lock().unwrap().push(said);
                }
            }
        }
    };
    let answer = tokio::select! {
        answer = login => answer,
        () = polling => unreachable!("never ends"),
    };
    assert_eq!(answer.outcome, Ending::Sent);
    let after = after.await;
    [before, during.into_inner().unwrap(), after]
}

fn assert_stands_still([before, during, after]: [Vec<Value>; 3]) {
    // How old it is grew until the login began.
    let but_age = |state: &Value| {
        let mut state = state.clone();
        state["age_ms"].take();
        state
    };
    assert_eq!(before[0]["app"], APP);
    assert!(during.len() > 10, "{}", during.len());
    assert!(during.iter().all(|state| *state == during[0]));
    assert_eq!(but_age(&during[0]), but_age(&before[0]));
    // Then it says one more thing, and that is all.
    let one = but_age(&after[0]);
    assert!(after.iter().all(|state| but_age(state) == one));
    assert_eq!(one["app"], APP);
    assert_ne!(one["at"], before[0]["at"]);
}

#[tokio::test]
async fn the_state_stands_still_while_a_login_runs() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    let phone = &both.server.phone;
    slow_keys(phone, Duration::from_millis(100));
    both.ask(Request::Screen).await;
    let states = states_around(&both.dir, &both.address, phone, both.ask(login())).await;
    assert_stands_still(states);
}

#[tokio::test]
async fn the_state_stands_still_while_a_login_runs_without_the_server() {
    let (dir, phone) = (folder(), Fake::default());
    phone.shows(sign_in());
    allow(&dir).await;
    slow_keys(&phone, Duration::from_millis(100));
    let address = address(&dir);
    let idle = Duration::from_secs(60);
    let vault = Pretend::new(Duration::ZERO);
    let keeping = keeper::keep_with(&dir, address.clone(), phone.clone(), idle, vault);
    let ask = async |request: Request| {
        let answer = keeper::ask(&dir, &address, &request, &|_| {}, &|| {});
        answer.await.unwrap()
    };
    let asking = async {
        wait_while!(keeper::describe(&dir).await.is_none());
        ask(Request::Screen).await;
        states_around(&dir, &address, &phone, ask(login())).await
    };
    let states = tokio::select! {
        ended = keeping => panic!("{ended:?}"),
        states = asking => states,
    };
    assert_stands_still(states);
    let _ = std::fs::remove_dir_all(&dir);
}

/// It says what was known only as long as the owner's rules are the same.
#[tokio::test]
async fn a_state_that_stands_still_keeps_to_the_rules() {
    type Change = fn(&mut state::State);
    let ways: [(Change, Option<&str>); 3] = [
        (
            |s| {
                s.take();
            },
            Some("taken_over"),
        ),
        (
            |s| {
                s.take();
                s.give();
            },
            None,
        ),
        (
            |s| {
                s.protected.insert(APP.into());
            },
            None,
        ),
    ];
    for (change, reason) in ways {
        let both = ready(Pretend::new(Duration::ZERO)).await;
        both.ask(Request::Screen).await;
        let (memory, rules) = (
            both.desk.screen_memory(),
            Rules::in_folder(both.dir.clone()),
        );
        let running = both.desk.logins().begin(&memory);
        assert_eq!(memory.state(&rules).app.as_deref(), Some(APP));
        both.server.store.update(change).unwrap();
        let state = memory.state(&rules);
        assert_eq!(state.app.as_deref(), Some("unknown"), "{state:?}");
        let code = state.reason.as_ref().map(|why| &*why.code);
        assert_eq!(code, reason, "{state:?}");
        drop(running);
    }
}

/// Three keys next to each other.
fn calculator() -> RawTree {
    let key = |(n, name): (u8, &str)| RawElement {
        name: Some(name.into()),
        frame: Some([20.0 + 90.0 * f64::from(n), 600.0, 80.0, 80.0]),
        traits: Some(1),
        ..RawElement::default()
    };
    RawTree {
        orientation: Some(crate::control::tree::Orientation::Portrait),
        app_name: Some("Calculator".into()),
        elements: (0..).zip(["1", "2", "3"]).map(key).collect(),
        ..sign_in()
    }
}

/// Presses them in a row, with a picture afterwards.
fn row() -> Request {
    let names = ["1", "2", "3"].map(|name| vec![name.to_owned()]);
    Request::Keys {
        row: crate::elements::Row {
            orientation: None,
            app: CALCULATOR.into(),
            first: names[0].clone(),
            keys: names.into(),
            presses: vec![0, 1, 2],
        },
        show: true,
    }
}

const CALCULATOR: &str = "com.apple.calculator";

/// A login, and `others` once it types. Nothing of them reaches the iPhone and no news comes
/// before it is over. `then` changes the iPhone at the very end, when nobody else has a turn
/// yet. Gives their answers and when the login ended.
async fn during_a_login<T>(
    both: &Both,
    others: impl Future<Output = T>,
    then: impl FnOnce(&Fake) + Send + 'static,
) -> (T, std::time::Instant) {
    let phone = &both.server.phone;
    slow_keys(phone, Duration::from_millis(50));
    both.ask(Request::Screen).await;
    let mut client = wire::connect(&both.dir).await.unwrap();
    let (version, address) = (wire::VERSION.to_owned(), both.address.clone());
    let follow = ToKeeper::Moves { version, address };
    wire::send(&mut client, &follow, &[]).await.unwrap();
    let news = Mutex::new(Vec::new());
    let following = async {
        while wire::receive::<FromKeeper>(&mut client).await.is_ok() {
            news.lock().unwrap().push(std::time::Instant::now());
        }
    };
    let before = Arc::new(Mutex::new(Vec::new()));
    let (seen, used) = (before.clone(), phone.clone());
    both.desk.logins().at_end(move || {
        *seen.lock().unwrap() = used.actions();
        then(&used);
    });
    let login = async {
        let answer = both.ask(login()).await;
        assert_eq!(answer.outcome, Ending::Sent);
    };
    let others = async {
        in_use(phone).await;
        others.await
    };
    let all = async {
        let ((), answers) = tokio::join!(login, others);
        let ended = both.desk.logins().ended().unwrap();
        // What they did is heard.
        wait_while!(news.lock().unwrap().iter().all(|at| *at < ended));
        (answers, ended)
    };
    let (answers, ended) = tokio::select! {
        done = all => done,
        () = following => panic!("it hung up"),
    };
    assert_eq!(before.lock().unwrap().len(), PASSWORD.len());
    assert!(news.lock().unwrap().iter().all(|at| *at >= ended));
    (answers, ended)
}

#[tokio::test]
async fn a_row_of_keys_gives_no_picture_and_no_news_while_a_login_runs() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    let pressing = async { (both.ask(row()).await, std::time::Instant::now()) };
    // The row finds its app when it has its turn.
    let calculator = |phone: &Fake| {
        phone.show(app_in_front(CALCULATOR));
        phone.shows(calculator());
    };
    let ((answer, answered), ended) = during_a_login(&both, pressing, calculator).await;
    assert_eq!(answer.outcome, Ending::Sent);
    assert!(answered > ended);
    let actions = both.server.phone.actions();
    assert_eq!(actions.len(), PASSWORD.len() + 2 * 3);
}

#[tokio::test]
async fn no_link_goes_out_and_nothing_is_shown_while_a_login_runs() {
    const MAPS: &str = "com.apple.Maps";
    const LINK: &str = "https://maps.apple.com/?q=coffee";
    let both = ready(Pretend::new(Duration::ZERO)).await;
    let store = both.server.store.clone();
    // Then nothing else keeps the picture back.
    store.update(|s| s.protected.clear()).unwrap();
    let window = window_of(both.server.phone.clone(), store, both.desk.clone()).await;
    let pictures = window.watch().await;
    let still = async || pictures.get("/still").send().await.unwrap().status();
    both.ask(Request::Screen).await;
    window.until(|now| now["hidden"].is_null()).await;
    assert_eq!(still().await, 200);
    // However slow this computer is.
    both.desk.logins().hides_for(Duration::from_secs(3600));
    let (app, link) = (MAPS.to_owned(), LINK.to_owned());
    let alone = Request::Follow {
        app: app.clone(),
        link: link.clone(),
        show: true,
    };
    let batch = Request::Batch {
        read: false,
        steps: vec![Step::Open {
            app,
            link: Some(link),
        }],
        capture: None,
        show: true,
    };
    let command = async |request| {
        let answer = both.ask(request).await;
        let answered = std::time::Instant::now();
        assert_eq!(answer.outcome, Ending::Sent);
        // The owner's page still waits, because a picture may be from before.
        assert_eq!(still().await, 404);
        answered
    };
    let agent = async |tool, arguments| {
        let answer = result(both.server.call(tool, arguments)).await;
        let outcome = &answer["structuredContent"]["outcome"];
        assert_eq!(outcome, "sent");
        std::time::Instant::now()
    };
    let step = json!({ "action": "open_app", "app": MAPS, "link": LINK });
    let others = async {
        tokio::join!(
            command(alone),
            command(batch),
            agent("iphone_open_app", json!({ "app": MAPS, "link": LINK })),
            agent("iphone_batch", json!({ "steps": [step] })),
        )
    };
    // Whoever is the first begins there, because no agent can begin in the app of the login.
    let elsewhere = |phone: &Fake| phone.show(app_in_front(MAPS));
    let ((alone, batch, one, several), ended) = during_a_login(&both, others, elsewhere).await;
    assert!([alone, batch, one, several].iter().all(|at| *at > ended));
    let actions = both.server.phone.actions();
    let expected = vec![format!("open {MAPS} {LINK}"); 4];
    assert_actions(&actions[PASSWORD.len()..], &expected);
}

#[tokio::test]
async fn a_login_ends_a_moment_after_the_last_key() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    assert_eq!(both.ask(login()).await.outcome, Ending::Sent);
    let last_key = both.server.phone.acted().unwrap();
    let after = both.desk.logins().ended().unwrap() - last_key;
    assert!(after >= Duration::from_secs(2), "{after:?}");
}

#[tokio::test]
async fn whoever_ends_a_login_does_not_wait_for_its_last_letter() {
    let limits = Limits {
        last_letter: Duration::from_secs(3600),
        ..quick()
    };
    let both = ready_with(Pretend::new(Duration::ZERO), limits).await;
    let (answer, ()) = tokio::join!(both.ask(login()), async {
        wait_while!(both.server.phone.actions().len() < PASSWORD.len());
        // The last key goes up.
        sleep(Duration::from_secs(1)).await;
        stop_the_login(&both).await;
    });
    // It was typed all the same.
    assert_eq!(answer.outcome, Ending::Sent);
}

#[tokio::test]
async fn the_page_says_why_a_picture_without_a_time_is_left_out() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    let (phone, store) = (both.server.phone.clone(), both.server.store.clone());
    store.update(|s| s.protected.clear()).unwrap();
    let window = window_of(phone.clone(), store, both.desk.clone()).await;
    both.ask(Request::Screen).await;
    phone.leaves_out_times(true);
    let pictures = window.watch().await;
    let mut video = pictures.get("/video").send().await.unwrap();
    first_frame(&mut video).await;
    window.until(|now| now["hidden"].is_null()).await;
    let read = async { while video.chunk().await.unwrap().is_some() {} };
    let look = async {
        assert_eq!(both.ask(login()).await.outcome, Ending::Sent);
        window.until(|now| now["hidden"] == "undated").await;
        phone.leaves_out_times(false);
        window.until(|now| now["hidden"].is_null()).await;
    };
    tokio::select! {
        () = read => panic!("the video ended"),
        () = look => {}
    }
}

// --- Who sees the app afterwards ---

const MAPS_APP: &str = "com.apple.Maps";

/// An agent that may see and control the iPhone, and has no entry.
fn another(both: &Both) -> Tokens {
    let resource = both.server.site.resource();
    connect(&both.server.store, Rights::ALL, &resource).1
}

async fn call(both: &Both, who: &Tokens, tool: &str, arguments: Value) -> Value {
    result(both.server.call_as(Some(&who.access), tool, arguments)).await
}

async fn goes_to(both: &Both, app: &str) {
    both.server.phone.show(app_in_front(app));
    // Any request asks what is in front now.
    let _ = both.ask(Request::Screen).await;
}

/// Every way in which an agent could hear of the screen, or use it.
fn ways() -> Vec<(&'static str, Value)> {
    let batch = |steps: Value| json!({ "steps": steps });
    vec![
        ("iphone_screenshot", json!({})),
        ("iphone_read_screen", json!({})),
        ("iphone_read_screen", json!({ "goal": "log in" })),
        (
            "iphone_tap",
            json!({ "name": "Password", "screen": "7f3a9c21-1" }),
        ),
        (
            "iphone_enter_text",
            json!({ "text": "a", "screen": "7f3a9c21-1" }),
        ),
        (
            "iphone_batch",
            batch(json!([{ "action": "tap", "name": "Password" }])),
        ),
        ("iphone_open_app", json!({ "app": APP })),
        ("iphone_open_app", json!({ "app": MAPS_APP })),
        ("iphone_batch", batch(json!([{ "action": "home" }]))),
        (
            "iphone_batch",
            json!({ "steps": [{ "action": "tap", "name": "Password" }], "check": true }),
        ),
        (
            "iphone_batch",
            batch(
                json!([{ "action": "wait_for_name", "name": "Password", "seconds": 0 }, { "action": "home" }]),
            ),
        ),
        (
            "iphone_batch",
            batch(
                json!([{ "action": "wait_for_app", "app": APP }, { "action": "picture" }, { "action": "home" }]),
            ),
        ),
    ]
}

/// Nothing goes out, and the answer says why and what to do, and nothing of the screen.
async fn assert_closed(both: &Both, who: &Tokens) {
    let before = both.server.phone.actions();
    for (tool, arguments) in ways() {
        let answer = call(both, who, tool, arguments).await;
        let said = answer.to_string();
        assert!(said.contains("ohand vault share"), "{tool}");
        assert!(!said.contains("Password"), "{tool}");
        assert_eq!((images(&answer), &answer["isError"]), (0, &json!(true)));
    }
    let status = call(both, who, "iphone_status", json!({})).await;
    let screen = &status["structuredContent"]["screen"];
    assert_eq!(screen["app"], "hidden");
    assert_eq!(screen["keyboard"], "unknown");
    assert_eq!(screen["orientation"], "unknown");
    assert!(status.to_string().contains("ohand vault share"));
    assert!(!status.to_string().contains(APP));
    assert_actions(&both.server.phone.actions(), &before);
}

async fn assert_open(both: &Both, who: &Tokens, text: &str) {
    let picture = call(both, who, "iphone_screenshot", json!({})).await;
    assert_eq!(images(&picture), 1);
    let read = call(both, who, "iphone_read_screen", json!({})).await;
    assert!(read.to_string().contains(text));
}

/// Then nothing but the login itself keeps an app closed.
fn protect_nothing(both: &Both) {
    let store = &both.server.store;
    store.update(|s| s.protected.clear()).unwrap();
}

async fn share(both: &Both, answer: &'static str) -> Result<&'static str> {
    let person = logins::Person::new(Language::English, move |question| {
        assert!(question.contains(APP));
        Box::pin(async move { Some(answer.into()) })
    });
    logins::share(&both.dir, Some(&person), APP, Language::English).await
}

#[tokio::test]
async fn only_the_agent_that_logged_in_sees_the_app_afterwards() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    protect_nothing(&both);
    let other = another(&both);
    assert_open(&both, &other, "Password").await;
    let opened = call(&both, &other, "iphone_open_app", open_app()).await;
    assert_eq!(opened["structuredContent"]["outcome"], "sent", "{opened}");
    let answer = agent_logs_in(&both).await;
    assert!(answer["structuredContent"] == json!({ "outcome": "sent" }));

    assert_closed(&both, &other).await;
    // Its own steps from before are no preset either.
    let draft = json!({ "name": "mine" });
    let draft = call(&both, &other, "iphone_draft_skill", draft).await;
    assert!(
        draft["isError"] == true && !draft.to_string().contains(APP),
        "{draft}"
    );
    assert_open(&both, &both.server.tokens, "Password").await;
    // The owner's commands and page go on as before.
    assert!(both.ask(Request::Screen).await.reason.is_none());
    let (phone, store) = (both.server.phone.clone(), both.server.store.clone());
    let window = window_of(phone, store, both.desk.clone()).await;
    both.ask(Request::Screen).await;
    window.until(|now| now["hidden"].is_null()).await;
    let pictures = window.watch().await;
    let mut video = pictures.get("/video").send().await.unwrap();
    first_frame(&mut video).await;
    assert_closed(&both, &other).await;
    let list = logins::describe(&both.dir, Language::English).unwrap();
    assert!(list.contains("is the only agent") && list.contains(&both.server.id));

    // Another app is for everybody, and this one stays closed.
    goes_to(&both, MAPS_APP).await;
    // A process list naming Maps cannot make the previous app's AX tree
    // visible to this agent. Only the new app's own form may be read.
    let stale = call(&both, &other, "iphone_read_screen", json!({})).await;
    assert_eq!(stale["isError"], true);
    assert!(!stale.to_string().contains("Password"));
    both.server.phone.shows(RawTree {
        app_name: Some("Maps".into()),
        ..sign_in()
    });
    assert_open(&both, &other, "Password").await;
    let opened = call(&both, &other, "iphone_open_app", open_app()).await;
    assert!(detail(&opened).contains("ohand vault share"), "{opened}");
    goes_to(&both, APP).await;
    both.server.phone.shows(sign_in());
    assert_closed(&both, &other).await;

    // Taking control and giving it back does not open it, and a no does not either.
    both.server.store.update(|s| (s.take(), s.give())).unwrap();
    assert_closed(&both, &other).await;
    share(&both, "no").await.unwrap_err();
    assert_closed(&both, &other).await;
    share(&both, "yes").await.unwrap();
    assert_open(&both, &other, "Password").await;
    share(&both, "yes").await.unwrap_err();
}

#[tokio::test]
async fn after_the_login_of_a_command_no_agent_sees_the_app() {
    let both = ready(Pretend::new(Duration::ZERO)).await;
    protect_nothing(&both);
    assert_eq!(both.ask(login()).await.outcome, Ending::Sent);
    assert_closed(&both, &both.server.tokens).await;
    assert!(both.ask(Request::Screen).await.reason.is_none());
}

#[tokio::test]
async fn the_owner_shares_only_the_login_in_the_question() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    protect_nothing(&both);
    let other = another(&both);
    agent_logs_in(&both).await;
    let agent = logins::screens::all(&both.dir).unwrap()[0].1.by.clone();
    // Also when the same one logged in again.
    for by in [None, agent] {
        let dir = both.dir.clone();
        let person = logins::Person::new(Language::English, move |_| {
            logins::screens::close(&dir, APP, by.as_ref()).unwrap();
            Box::pin(async { Some("yes".into()) })
        });
        let done = logins::share(&both.dir, Some(&person), APP, Language::English).await;
        let why = done.unwrap_err().to_string();
        assert!(why.contains("another one now"));
        assert_closed(&both, &other).await;
    }
    share(&both, "yes").await.unwrap();
    assert_open(&both, &other, "Password").await;
}

#[tokio::test]
async fn without_its_list_an_app_that_had_a_login_is_closed_to_every_agent() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    protect_nothing(&both);
    let list = both.dir.join("logged_in.json");
    let entries = both.dir.join("vault.json");
    agent_logs_in(&both).await;
    std::fs::remove_file(&list).unwrap();
    assert_closed(&both, &both.server.tokens).await;

    // A list of entries from before has only the time.
    let before = std::fs::read(&entries).unwrap();
    let mut old: Value = serde_json::from_slice(&before).unwrap();
    let apps = old.as_object_mut().unwrap().remove("typed_into");
    assert!(apps == Some(json!([APP.to_ascii_lowercase()])));
    std::fs::write(&entries, old.to_string()).unwrap();
    assert_closed(&both, &both.server.tokens).await;
    std::fs::write(&entries, before).unwrap();

    // Also after the entry is gone.
    logins::remove(&both.dir, "Shop", Language::English).unwrap();
    assert_closed(&both, &both.server.tokens).await;
    share(&both, "yes").await.unwrap();
    assert_open(&both, &both.server.tokens, "Password").await;
}

#[tokio::test]
async fn it_is_written_down_before_the_first_key_and_undone_without_one() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    protect_nothing(&both);
    let other = another(&both);
    let closed = async || {
        let caller = other_caller(&both, &other);
        both.server.store.closed_to(&caller).unwrap()
    };
    slow_keys(&both.server.phone, KEY);
    let (answer, ()) = tokio::join!(agent_logs_in(&both), async {
        in_use(&both.server.phone).await;
        assert_eq!(closed().await, [APP.to_ascii_lowercase()]);
        stop_the_login(&both).await;
    });
    // Some keys went out, so it stays.
    assert_eq!(answer["structuredContent"]["outcome"], "unknown");
    assert_closed(&both, &other).await;

    // No key can go out here.
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    protect_nothing(&both);
    let other = another(&both);
    let mut without_keyboard = sign_in();
    without_keyboard.elements.truncate(1);
    both.server.phone.shows(without_keyboard);
    detail(&agent_logs_in(&both).await);
    assert!(both.server.phone.actions().is_empty());
    assert_open(&both, &other, "Password").await;
}

fn other_caller(both: &Both, who: &Tokens) -> Caller {
    let state = both.server.store.read().unwrap();
    let is_mine = |id: &&String| **id != both.server.id;
    let id = state.connections.keys().find(is_mine).unwrap().clone();
    assert!(!who.access.is_empty());
    Caller {
        connection: id,
        app: "Test".into(),
    }
}

/// It could not look at the app, so it does not type into it either.
#[tokio::test]
async fn an_agent_does_not_log_in_to_an_app_that_is_closed_to_it() {
    let vault = Pretend::new(Duration::ZERO);
    let both = with_agent(vault.clone()).await;
    allow_as(&both.dir, "shop1", None, || {}).await.unwrap();
    let mine = Request::Login {
        entry: "shop1".into(),
        submit: false,
    };
    assert_eq!(both.ask(mine).await.outcome, Ending::Sent);
    // The owner allows it another try, which does not open the app.
    let id = Some(&*both.server.id);
    allow_as(&both.dir, "Shop", id, || {}).await.unwrap();
    vault.asked.store(0, Ordering::SeqCst);
    let typed = both.server.phone.actions().len();
    let answer = agent_logs_in(&both).await;
    assert!(detail(&answer).contains("ohand vault share"));
    assert!(!vault.was_asked());
    share(&both, "yes").await.unwrap();
    let answer = agent_logs_in(&both).await;
    assert_eq!(answer["structuredContent"]["outcome"], "sent");
    assert_eq!(both.server.phone.actions().len(), typed + PASSWORD.len());
}

/// The app comes to the front while a batch of another agent waits.
#[tokio::test]
async fn a_batch_that_the_app_interrupts_shows_nothing_of_it() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    protect_nothing(&both);
    let other = another(&both);
    agent_logs_in(&both).await;
    goes_to(&both, MAPS_APP).await;
    both.server.phone.shows(RawTree {
        app_name: Some("Maps".into()),
        elements: Vec::new(),
        ..sign_in()
    });
    assert_eq!(
        images(&call(&both, &other, "iphone_screenshot", json!({})).await),
        1
    );
    let steps = json!([
        { "action": "wait_for_name", "name": "Password", "seconds": 10 },
        { "action": "picture" },
        { "action": "home" }
    ]);
    let batch = json!({ "steps": steps, "answer": "text" });
    let phone = both.server.phone.clone();
    both.server.phone.after_reading(move || {
        phone.show(app_in_front(APP));
        phone.shows(sign_in());
    });
    let answer = call(&both, &other, "iphone_batch", batch).await;
    assert_eq!(both.server.phone.front_now(), app_in_front(APP));
    assert_eq!(images(&answer), 0);
    assert_eq!(answer["isError"], true);
    let said = answer.to_string();
    assert!(!said.contains("Password") && !said.contains(APP));
}

/// A check says as little as a run, also when the app comes to the front meanwhile.
#[tokio::test]
async fn a_check_tells_another_agent_nothing_of_the_app() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    protect_nothing(&both);
    let other = another(&both);
    agent_logs_in(&both).await;
    let phone = &both.server.phone;
    let typed = phone.actions();
    let ask = async |who: &Tokens, steps: &Value, check: bool| {
        let order = json!({ "steps": steps, "check": check });
        call(&both, who, "iphone_batch", order).await["structuredContent"].clone()
    };
    let named = |name: &str| json!([{ "action": "tap", "name": name }]);
    let steps = |name: &str| {
        let tap = named(name)[0].clone();
        let wait = json!({ "action": "wait_for_name", "name": name, "seconds": 0 });
        let write = json!({ "action": "type", "name": name, "text": "a" });
        [
            json!([tap]),
            json!([wait, { "action": "home" }]),
            json!([tap, write]),
        ]
    };
    for (there, not) in steps("Password").iter().zip(&steps("Nowhere")) {
        let checked = ask(&other, there, true).await;
        let problems = &checked["problems"];
        let why = &problems[0]["reason"];
        assert!(
            why.as_str().unwrap().contains("ohand vault share"),
            "{checked}"
        );
        assert_eq!(&ask(&other, there, false).await["stopped"]["reason"], why);
        let same = ask(&other, not, true).await;
        assert_eq!(&same["problems"], problems);
        assert_eq!(same["not_checked"], checked["not_checked"]);
        assert!(!checked.to_string().contains(APP));
    }
    let open = json!({ "app": APP, "link": "notes-example://private-word", "check": true });
    let checked = call(&both, &other, "iphone_open_app", open).await;
    let said = checked.to_string();
    assert!(said.contains("ohand vault share"));
    for hidden in [APP, "private-word", "notes-example", "links allow"] {
        assert!(!said.contains(hidden));
    }
    // The agent that logged in hears what is there.
    let mine = &both.server.tokens;
    let checked = ask(mine, &named("Password"), true).await;
    assert_eq!(checked["problems"], json!([]));

    // It was not there when the check began.
    let mut heard = Vec::new();
    for name in ["Password", "Nowhere"] {
        goes_to(&both, MAPS_APP).await;
        phone.shows(RawTree {
            app_name: Some("Maps".into()),
            elements: Vec::new(),
            ..sign_in()
        });
        let app = phone.clone();
        phone.after_reading(move || {
            app.show(app_in_front(APP));
            app.shows(sign_in());
        });
        let checked = ask(&other, &named(name), true).await;
        assert_eq!(phone.front_now(), app_in_front(APP));
        assert!(!checked.to_string().contains(APP));
        heard.push((checked["problems"].clone(), checked["not_checked"].clone()));
    }
    assert!(heard[0].0 != json!([]));
    assert!(heard[0] == heard[1]);
    assert_actions(&phone.actions(), &typed);
}

/// Commands use the app as before, so a check has to say what a run says. The entry is still
/// only for the agent, and then a check does not even tell whether its field is there.
#[tokio::test]
async fn a_check_tells_a_command_no_more_than_a_run_after_the_login_of_an_agent() {
    let vault = Pretend::new(Duration::ZERO);
    let both = with_agent(vault.clone()).await;
    protect_nothing(&both);
    agent_logs_in(&both).await;
    vault.asked.store(0, Ordering::SeqCst);
    let phone = &both.server.phone;
    let typed = phone.actions();
    let steps = |name: &str| {
        vec![Step::TapNamed {
            name: name.into(),
            kind: None,
            press: Press::Once,
        }]
    };
    let check = async |name: &str| {
        let (steps, capture) = (steps(name), None);
        let answer = both.ask(Request::CheckRun { steps, capture }).await;
        answer.check.expect("a check").problems
    };
    assert!(check("Password").await.is_empty());
    let problems = check("Nowhere").await;
    let run = Request::Batch {
        read: false,
        steps: steps("Nowhere"),
        capture: None,
        show: false,
    };
    let run = both.ask(run).await;
    assert!(Some(&problems[0].why) == run.reason.as_ref());

    let login = async |entry: &str| {
        let entry = entry.into();
        both.ask(Request::CheckLogin { entry }).await.reason
    };
    let first = login("Nowhere").await.expect("it is not allowed");
    assert_eq!(first.code, "not_allowed");
    assert!(login("Shop").await.as_ref() == Some(&first));
    let mut without_field = sign_in();
    without_field.elements.remove(0);
    phone.shows(without_field);
    assert!(login("Shop").await.as_ref() == Some(&first));
    goes_to(&both, MAPS_APP).await;
    assert!(login("Shop").await.as_ref() == Some(&first));
    assert!(!vault.was_asked());
    assert_actions(&phone.actions(), &typed);
}

/// Waiting for news tells an agent no more of the app than of a protected one.
#[tokio::test]
async fn no_news_come_from_an_app_that_somebody_else_logged_in_to() {
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    protect_nothing(&both);
    let other = another(&both);
    agent_logs_in(&both).await;
    both.ask(Request::Screen).await;
    let tell = async |who: &Tokens, app: Option<&str>, seconds: u32| {
        let before = both.server.feed.listeners();
        let asked = json!({ "event": "screen.state", "seconds": seconds });
        let (heard, ()) = tokio::join!(call(&both, who, "iphone_wait_event", asked), async {
            wait_while!(both.server.feed.listeners() == before);
            if let Some(app) = app {
                goes_to(&both, app).await;
            }
            both.server.feed.tell(crate::notices::Kind::ScreenState);
        });
        heard["structuredContent"].to_string().contains("\"came\"")
    };
    let mine = &both.server.tokens;
    assert!(tell(mine, None, 30).await);
    assert!(!tell(&other, None, 2).await);
    // That another app is there now is news for everybody.
    assert!(tell(&other, Some(MAPS_APP), 30).await);
}

/// Over the whole way from a reading to the agents.
#[tokio::test]
async fn agents_hear_that_the_screen_turned_but_not_in_an_app_that_one_logged_in_to() {
    use crate::control::tree::Orientation::{self, LandscapeLeft, LandscapeRight, Portrait};
    let both = with_agent(Pretend::new(Duration::ZERO)).await;
    protect_nothing(&both);
    let other = another(&both);
    let mine = &both.server.tokens;
    let rules = Rules::in_folder(both.dir.clone());
    let following = crate::cli::arrivals::follow(
        both.desk.screen_memory(),
        rules,
        both.desk.logins().clone(),
        both.server.feed.clone(),
    );
    let _following = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(following));
    let reads = async |orientation: Orientation| {
        both.server.phone.shows(RawTree {
            orientation: Some(orientation),
            ..sign_in()
        });
        let read = call(&both, mine, "iphone_read_screen", json!({})).await;
        assert_ne!(read["isError"], true);
        sleep(Duration::from_millis(500)).await;
    };
    // What both agents hear of the next reading.
    let hear = async |orientation: Orientation, seconds: u32| {
        let before = both.server.feed.listeners();
        let asked = json!({ "event": "orientation.changed", "seconds": seconds });
        let (one, two, ()) = tokio::join!(
            call(&both, mine, "iphone_wait_event", asked.clone()),
            call(&both, &other, "iphone_wait_event", asked.clone()),
            async {
                wait_while!(both.server.feed.listeners() < before + 2);
                reads(orientation).await;
            }
        );
        [one, two].map(|heard| {
            let event = &heard["structuredContent"]["event"];
            let way = |name: &str| event[name].as_str().unwrap_or("-").to_owned();
            format!("{} {}", way("from"), way("to"))
        })
    };
    let state = async |who: &Tokens| {
        let status = call(&both, who, "iphone_status", json!({})).await;
        let screen = &status["structuredContent"]["screen"];
        screen["orientation"].as_str().unwrap().to_owned()
    };
    reads(Portrait).await;
    let told = "portrait landscape_left";
    assert_eq!(hear(LandscapeLeft, 30).await, [told, told]);
    assert_eq!(state(&other).await, "landscape_left");

    // In landscape no password is typed.
    reads(Portrait).await;
    let login = agent_logs_in(&both).await;
    assert_eq!(login["structuredContent"]["outcome"], "sent", "{login}");
    assert_eq!(hear(LandscapeRight, 3).await, ["- -", "- -"]);
    assert_eq!(state(mine).await, "landscape_right");
    assert_eq!(state(&other).await, "unknown");

    // Nothing in the next app says how it was in that one.
    let mut heard = both.server.feed.listen();
    both.server.phone.shows(RawTree {
        orientation: Some(LandscapeLeft),
        ..sign_in()
    });
    goes_to(&both, MAPS_APP).await;
    let read = call(&both, &other, "iphone_read_screen", json!({})).await;
    assert_ne!(read["isError"], true);
    sleep(Duration::from_millis(500)).await;
    let mut turns = Vec::new();
    while let Ok(notice) = heard.try_recv() {
        if notice.kind == crate::notices::Kind::OrientationChanged {
            let told = json!(notice);
            turns.push((told["from"].clone(), told["to"].clone()));
        }
    }
    assert_eq!(turns, [(json!("portrait"), json!("landscape_left"))]);
}
