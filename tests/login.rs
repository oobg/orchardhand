//! `ohand login`, against a pretend vault and a pretend iPhone.

#[macro_use]
mod common;

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use common::{APP, BANK, Fake, Folder};
use orchardhand::{
    cli::{
        answer::{Answer, Ending, Request},
        logins,
        rules::Rules,
        session::Session,
        setup::words::Language::{English, Korean},
    },
    control::{
        Front, FrontLog, Limits,
        tree::{Orientation, RawElement, RawTree},
    },
    elements::Part,
    phone::Error,
    vault::{Asked, Entry, Failure, Place, Secret, Vault},
};
use serde_json::Value;
use tokio::time::sleep;
use zeroize::Zeroizing;

const PASSWORD: &str = "Xq7 ~Zebra";
const CURSOR: u64 = 1 << 21;
const FIELD: u64 = 1 << 18;
const SECRET: u64 = FIELD | 1 << 24;
const WEB: u64 = 1 << 17;

/// Stands in for 1Password.
#[derive(Default)]
struct Pretend {
    fails: Option<Failure>,
    /// How long the owner takes to agree.
    takes: Duration,
    asked: AtomicUsize,
}

impl Vault for Pretend {
    fn program(&self) -> Result<PathBuf, Failure> {
        Ok("/opt/pretend/op".into())
    }

    fn password<'a>(&'a self, program: &'a Path, place: &'a Place) -> Asked<'a, Secret> {
        Box::pin(async move {
            self.asked.fetch_add(1, Ordering::SeqCst);
            assert!(program == Path::new("/opt/pretend/op"), "wrong provider");
            assert!(place.vault == "v1" && place.item == "shop1", "wrong item");
            sleep(self.takes).await;
            match self.fails {
                Some(failure) => Err(failure),
                None => Secret::new(Zeroizing::new(PASSWORD.into())),
            }
        })
    }

    fn entries<'a>(&'a self, _: &'a Path) -> Asked<'a, Vec<Entry>> {
        let entry = |item: &str, title: &str, site: &str| Entry {
            place: Place {
                vault: "v1".into(),
                item: item.into(),
            },
            title: title.into(),
            vault: "Private".into(),
            sites: vec![site.into()],
        };
        let entries = vec![
            entry("shop1", "Shop", "https://me:word@shop.example/in?token=1"),
            entry("two1", "Twice", ""),
            entry("two2", "Twice", ""),
            entry("apple1", "Mine", "https://appleid.apple.com"),
        ];
        Box::pin(async move { Ok(entries) })
    }
}

fn element(name: &str, traits: u64, y: f64) -> RawElement {
    RawElement {
        name: Some(name.into()),
        frame: Some([20.0, y, 350.0, 40.0]),
        traits: Some(traits),
        ..RawElement::default()
    }
}

const QWERTY: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];

fn keyboard(rows: [&str; 3]) -> Vec<RawElement> {
    let row = |(y, row): (usize, &str)| {
        let keys = row.chars().enumerate().map(move |(x, key)| RawElement {
            frame: Some([
                (x * 36 + y * 10) as f64,
                600.0 + (y * 50) as f64,
                30.0,
                40.0,
            ]),
            ..element(&key.to_string(), 1 << 33 | 1 << 5, 0.0)
        });
        keys.collect::<Vec<_>>()
    };
    rows.into_iter().enumerate().flat_map(row).collect()
}

/// A page with these, and an English keyboard.
fn page(elements: Vec<RawElement>) -> RawTree {
    let keys = keyboard(QWERTY);
    RawTree {
        size: Some((390.0, 844.0)),
        orientation: Some(Orientation::Portrait),
        app_name: Some("Notes".into()),
        elements: elements.into_iter().chain(keys).collect(),
        has_ids: true,
        has_ended: true,
        ..RawTree::default()
    }
}

fn sign_in() -> RawTree {
    page(vec![
        element("Name", FIELD, 100.0),
        element("Password", SECRET | CURSOR, 200.0),
    ])
}

async fn allow_as(answer: Option<&str>, dir: &Path, entry: &str, app: &str) -> Result<(), String> {
    let answer = answer.map(str::to_owned);
    let person = logins::Person::new(English, move |_| {
        let answer = answer.clone();
        Box::pin(async move { answer })
    });
    let done = logins::allow(
        dir,
        &Pretend::default(),
        Some(&person),
        entry,
        app,
        None,
        English,
    )
    .await;
    done.map(drop).map_err(|e| e.to_string())
}

/// The owner agrees. Gives what they were asked.
async fn question(dir: &Path, entry: &str, app: &str) -> String {
    let asked = Arc::new(std::sync::Mutex::new(String::new()));
    let said = asked.clone();
    let person = logins::Person::new(English, move |question| {
        *said.lock().unwrap() = question;
        Box::pin(async { Some("yes".into()) })
    });
    let done = logins::allow(
        dir,
        &Pretend::default(),
        Some(&person),
        entry,
        app,
        None,
        English,
    )
    .await;
    done.unwrap();
    asked.lock().unwrap().clone()
}

async fn allow(dir: &Path) {
    allow_as(Some("yes"), dir, "Shop", APP).await.unwrap();
}

struct Setting {
    phone: Fake,
    folder: Folder,
    vault: Arc<Pretend>,
    session: Session,
}

impl Setting {
    /// The owner allowed it, and the app shows its page.
    async fn with(vault: Pretend) -> Self {
        let (phone, folder, vault) = (Fake::new(), Folder::new(), Arc::new(vault));
        phone.at().tree = Some(sign_in());
        allow(&folder.0).await;
        let rules = Rules::in_folder(folder.0.clone());
        let session = Session::start(phone.clone(), Limits::default(), rules);
        Self {
            session: session.with_vault(vault.clone()),
            phone,
            folder,
            vault,
        }
    }

    async fn new() -> Self {
        Self::with(Pretend::default()).await
    }

    async fn ask(&mut self, request: Request) -> Answer {
        self.session.handle(&request, &|_| {}).await
    }

    async fn log_in(&mut self) -> Answer {
        self.ask(login(false)).await
    }

    /// What is in the password field.
    fn typed(&self) -> String {
        let phone = self.phone.at();
        let elements = &phone.tree.as_ref().unwrap().elements;
        let field = elements.iter().find(|e| e.traits == Some(SECRET | CURSOR));
        field.and_then(|e| e.value.clone()).unwrap_or_default()
    }

    #[track_caller]
    fn assert_refused(&self, answer: &Answer, code: &str) {
        let got = answer.reason.as_ref().map(|why| why.code.as_str());
        assert_eq!((answer.outcome, got), (Ending::NotSent, Some(code)));
        assert_eq!(self.phone.at().keys, 0);
    }
}

fn login(submit: bool) -> Request {
    Request::Login {
        entry: "Shop".into(),
        submit,
    }
}

// Equality diagnostics would print both values.
fn assert_password(typed: &str) {
    assert!(typed == PASSWORD, "unexpected password input");
}

#[test]
fn a_password_mismatch_has_a_fixed_diagnostic() {
    let failure = std::panic::catch_unwind(|| assert_password(&format!("{PASSWORD}!")))
        .expect_err("accepted different input");
    assert!(failure.downcast_ref::<&str>() == Some(&"unexpected password input"));
}

#[tokio::test(start_paused = true)]
async fn the_password_goes_into_the_field_and_nowhere_else() {
    let mut all = Setting::new().await;
    let answer = all.log_in().await;
    assert_eq!(answer.outcome, Ending::Sent);
    assert!(answer.reason.is_none());
    assert_password(&all.typed());
    assert_eq!(answer.app.as_deref(), Some(APP));
    assert!(answer.timing.is_empty() && answer.calls.is_empty());

    let mut said = serde_json::to_string(&answer).unwrap();
    said += &serde_json::to_string(&login(false)).unwrap();
    for file in std::fs::read_dir(&all.folder.0).unwrap() {
        said += &String::from_utf8_lossy(&std::fs::read(file.unwrap().path()).unwrap());
    }
    assert!(
        said.contains("shop1"),
        "the list of what is allowed is in it"
    );
    for part in [PASSWORD, "Xq7", "Zebra"] {
        assert!(!said.contains(part));
    }
}

#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn a_process_with_a_password_leaves_no_core_dump() {
    let limit = || {
        let mut limit = libc::rlimit {
            rlim_cur: 1,
            rlim_max: 1,
        };
        // SAFETY: it only writes to this one.
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut limit) }, 0);
        limit
    };
    // So that the login has something to lower, where the system allows one.
    let mut before = limit();
    before.rlim_cur = before.rlim_max;
    // SAFETY: it only reads this one.
    unsafe { libc::setrlimit(libc::RLIMIT_CORE, &before) };
    let mut all = Setting::new().await;
    assert_eq!(all.log_in().await.outcome, Ending::Sent);
    assert_eq!(limit().rlim_cur, 0);
    assert_eq!(limit().rlim_max, before.rlim_max);
    #[cfg(target_os = "linux")]
    // SAFETY: it only reads a mark of this process.
    assert_eq!(unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) }, 0);
}

/// It names the app of the entry, whatever is in front by then.
#[tokio::test(start_paused = true)]
async fn the_command_says_at_its_end_that_agents_cannot_use_the_app() {
    let mut all = Setting::new().await;
    let dir = all.folder.0.clone();
    let says = |answer, language| logins::after(&dir, "Shop", &answer, language);
    let lost = || Err(Error::Invalid("lost".into()));
    assert_eq!(says(lost(), English), None);

    let mut answer = all.log_in().await;
    assert_eq!(answer.outcome, Ending::Sent);
    answer.app = Some(BANK.into());
    for language in [English, Korean] {
        let said = says(Ok(answer.clone()), language).unwrap();
        let share = format!("`ohand vault share {APP}`");
        assert!(said.contains(&share) && !said.contains('\n'), "{said}");
    }
    // Also when the answer did not arrive.
    assert!(says(lost(), English).is_some());
    // This one changed nothing.
    answer.outcome = Ending::NotSent;
    assert_eq!(says(Ok(answer), English), None);
}

#[tokio::test(start_paused = true)]
async fn return_is_only_pressed_when_asked_for() {
    let mut keys = Vec::new();
    for submit in [false, true] {
        let mut all = Setting::new().await;
        assert_eq!(all.ask(login(submit)).await.outcome, Ending::Sent);
        keys.push(all.phone.at().keys);
    }
    assert_eq!(keys[1], keys[0] + 1);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_held_back_afterwards() {
    let mut all = Setting::new().await;
    all.log_in().await;
    let read = Request::Read {
        json: false,
        ids: false,
        part: Part::All,
    };
    for look in [Request::Screen, read] {
        assert_eq!(all.ask(look).await.outcome, Ending::Ok);
    }
}

#[tokio::test(start_paused = true)]
async fn without_exactly_one_password_field_nothing_is_typed() {
    let name = || element("Name", FIELD, 100.0);
    let secret = |traits| element("Password", SECRET | traits, 200.0);
    let held = |text: &str| RawElement {
        value: Some(text.into()),
        ..secret(CURSOR)
    };
    for (what, elements) in [
        ("none", vec![name()]),
        // It has the name, but the iPhone does not say what it is for.
        ("no mark", vec![element("Password", FIELD | CURSOR, 200.0)]),
        ("two", vec![secret(CURSOR), secret(0)]),
        (
            "the cursor is in another one",
            vec![element("Name", FIELD | CURSOR, 100.0), secret(0)],
        ),
        ("no cursor", vec![name(), secret(0)]),
        ("it holds something", vec![held("••••")]),
    ] {
        let mut all = Setting::new().await;
        all.phone.at().tree = Some(page(elements));
        let answer = all.log_in().await;
        all.assert_refused(&answer, "no_password_field");
        assert_eq!(all.vault.asked.load(Ordering::SeqCst), 0, "{what}");
    }
    // Some empty fields give their name.
    let mut all = Setting::new().await;
    all.phone.at().tree = Some(page(vec![held("Password")]));
    assert_eq!(all.log_in().await.outcome, Ending::Sent);
}

#[tokio::test(start_paused = true)]
async fn some_screens_never_get_a_password() {
    let secret = |traits| element("Password", SECRET | CURSOR | traits, 200.0);
    let named = |name: &str| RawTree {
        app_name: Some(name.into()),
        ..page(vec![secret(0)])
    };
    let apple = element("Sign in to your Apple Account", 1 << 6, 50.0);
    for (tree, code) in [
        (page(vec![secret(WEB)]), "never_here"),
        (page(vec![apple, secret(0)]), "never_here"),
        (named("Shop Pay"), "never_here"),
        (named("우리은행"), "never_here"),
        // Something of the system covers it.
        (named(""), "covered"),
        (
            RawTree {
                has_gaps: true,
                ..page(vec![secret(0)])
            },
            "incomplete",
        ),
    ] {
        let mut all = Setting::new().await;
        all.phone.at().tree = Some(tree);
        let answer = all.log_in().await;
        all.assert_refused(&answer, code);
        assert_eq!(all.vault.asked.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn only_the_allowed_app_gets_it() {
    for (front, code) in [
        (Front::App("com.example.other".into()), "wrong_app"),
        (Front::Home, "wrong_app"),
        (Front::Locked, "locked"),
    ] {
        let mut all = Setting::new().await;
        all.phone.at().front = front;
        let answer = all.log_in().await;
        all.assert_refused(&answer, code);
    }
    let mut all = Setting::new().await;
    let answer = all.ask(Request::Login {
        entry: "Other".into(),
        submit: false,
    });
    let answer = answer.await;
    all.assert_refused(&answer, "not_allowed");
    logins::remove(&all.folder.0, "Shop", English).unwrap();
    let answer = all.log_in().await;
    all.assert_refused(&answer, "not_allowed");
}

fn check() -> Request {
    Request::CheckLogin {
        entry: "Shop".into(),
    }
}

impl Setting {
    /// Neither the vault nor the iPhone noticed anything.
    #[track_caller]
    fn assert_untouched(&self) {
        assert_eq!(self.vault.asked.load(Ordering::SeqCst), 0);
        let phone = self.phone.at();
        assert_eq!((phone.keys, phone.captures), (0, 0));
        assert!(phone.touches.is_empty() && phone.buttons.is_empty());
        assert!(phone.launched.is_empty());
    }

    fn saved(&self) -> Vec<u8> {
        std::fs::read(self.folder.0.join("vault.json")).unwrap()
    }
}

#[tokio::test(start_paused = true)]
async fn a_check_never_asks_the_vault() {
    let mut all = Setting::new().await;
    let before = all.saved();
    let answer = all.ask(check()).await;
    assert_eq!(answer.outcome, Ending::Ok);
    assert!(answer.reason.is_none());
    let checked = answer.check.as_ref().unwrap();
    assert!(checked.problems.is_empty());
    // It says so, and promises nothing.
    assert_eq!(checked.not_checked.len(), 1);
    assert!(checked.not_checked[0].message.contains("was not asked"));
    assert!(answer.timing.is_empty() && answer.calls.is_empty());
    all.assert_untouched();
    // It used up no try and noted none.
    assert!(all.saved() == before, "login settings changed");
    let answer = all.log_in().await;
    assert_eq!(answer.outcome, Ending::Sent);
    assert_eq!(all.vault.asked.load(Ordering::SeqCst), 1);

    let keys = all.phone.at().keys;
    let again = all.ask(check()).await;
    assert_eq!(again.outcome, Ending::Failed);
    assert_eq!(again.reason.unwrap().code, "tried_already");
    assert_eq!(all.vault.asked.load(Ordering::SeqCst), 1);
    assert_eq!(all.phone.at().keys, keys);
}

#[tokio::test(start_paused = true)]
async fn a_check_of_a_login_has_the_reasons_of_the_login() {
    let no_field = || page(vec![element("Name", FIELD, 100.0)]);
    let changes: [fn(&mut common::Phone); 4] = [
        |p| p.front = Front::App("com.example.other".into()),
        |p| p.front = Front::Home,
        |p| p.front = Front::Locked,
        |_| {},
    ];
    for (i, change) in changes.into_iter().enumerate() {
        let mut all = Setting::new().await;
        change(&mut all.phone.at());
        if i == 3 {
            all.phone.at().tree = Some(no_field());
        }
        let checked = all.ask(check()).await;
        let real = all.log_in().await;
        assert_eq!((checked.outcome, &checked.check), (Ending::Failed, &None));
        assert!(checked.reason.is_some());
        assert_eq!(checked.reason, real.reason, "{i}");
        all.assert_untouched();
    }
}

#[tokio::test(start_paused = true)]
async fn a_check_does_not_tell_which_entries_there_are() {
    let mut all = Setting::new().await;
    let mut said = Vec::new();
    // The vault has the first one, but the owner allowed neither.
    for entry in ["shop1", "Nothing"] {
        let answer = all.ask(Request::CheckLogin {
            entry: entry.into(),
        });
        let answer = answer.await;
        assert_eq!(answer.outcome, Ending::Failed);
        let why = answer.reason.unwrap();
        assert_eq!(why.code, "not_allowed");
        said.push(why.message.replace(entry, "-"));
    }
    assert!(said[0] == said[1]);
    all.assert_untouched();
}

#[tokio::test(start_paused = true)]
async fn a_good_check_does_not_let_a_later_login_through() {
    let mut all = Setting::new().await;
    assert_eq!(all.ask(check()).await.outcome, Ending::Ok);
    logins::remove(&all.folder.0, "Shop", English).unwrap();
    let answer = all.log_in().await;
    all.assert_refused(&answer, "not_allowed");
    all.assert_untouched();
}

#[tokio::test(start_paused = true)]
async fn a_login_can_only_be_checked_so_often() {
    let mut all = Setting::new().await;
    for _ in 0..5 {
        assert_eq!(all.ask(check()).await.outcome, Ending::Ok);
    }
    let trees = all.phone.at().trees;
    // Whatever it is about.
    for entry in ["Shop", "Nothing"] {
        let answer = all.ask(Request::CheckLogin {
            entry: entry.into(),
        });
        assert_eq!(answer.await.reason.unwrap().code, "too_many_checks");
    }
    assert_eq!(all.phone.at().trees, trees);
    all.assert_untouched();
    assert_eq!(all.log_in().await.outcome, Ending::Sent);
}

#[tokio::test(start_paused = true)]
async fn what_changes_while_the_owner_agrees_counts() {
    let slow = || Pretend {
        takes: Duration::from_secs(5),
        ..Pretend::default()
    };
    // Another app comes, the field goes, the owner takes it back or takes control.
    for (what, code) in [
        ("app", "wrong_app"),
        ("field", "no_password_field"),
        ("entry", "not_allowed"),
        ("control", "taken_over"),
    ] {
        let mut all = Setting::with(slow()).await;
        let (phone, dir) = (all.phone.clone(), all.folder.0.clone());
        let change = async move {
            sleep(Duration::from_secs(3)).await;
            match what {
                "app" => phone.at().front = Front::App("com.example.other".into()),
                "field" => phone.at().tree = Some(page(vec![element("Name", FIELD, 100.0)])),
                "entry" => drop(logins::remove(&dir, "Shop", English).unwrap()),
                _ => {
                    let store = orchardhand::serve::state::Store::open(&dir).unwrap();
                    store.update(|state| state.take()).unwrap();
                }
            }
        };
        let (answer, ()) = tokio::join!(all.log_in(), change);
        all.assert_refused(&answer, code);
        assert_eq!(all.vault.asked.load(Ordering::SeqCst), 1, "{what}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_entry_that_is_allowed_anew_is_for_a_new_login() {
    let mut all = Setting::with(Pretend {
        takes: Duration::from_secs(5),
        ..Pretend::default()
    })
    .await;
    let dir = all.folder.0.clone();
    let vault = all.vault.clone();
    let anew = async {
        wait_while!(vault.asked.load(Ordering::SeqCst) == 0);
        logins::remove(&dir, "Shop", English).unwrap();
        allow(&dir).await;
        tokio::time::Instant::now()
    };
    let (answer, replaced) = tokio::join!(all.ask(login(true)), anew);
    assert!(replaced.elapsed() < Duration::from_secs(1));
    all.assert_refused(&answer, "not_allowed");
    sleep(Duration::from_secs(6)).await;
    assert_eq!(vault.asked.load(Ordering::SeqCst), 1);
    assert_eq!(all.phone.at().keys, 0);
    let answer = all.log_in().await;
    assert_eq!(answer.outcome, Ending::Sent);
    assert_eq!(vault.asked.load(Ordering::SeqCst), 2);
    assert_password(&all.typed());
}

#[tokio::test(start_paused = true)]
async fn a_list_from_an_earlier_version_still_allows_its_entries() {
    let mut all = Setting::new().await;
    let file = all.folder.0.join("vault.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(saved.as_object_mut().unwrap().remove("grants").is_some());
    std::fs::write(&file, saved.to_string()).unwrap();
    assert_eq!(all.log_in().await.outcome, Ending::Sent);
}

#[tokio::test(start_paused = true)]
async fn an_entry_is_not_tried_again_at_once() {
    let mut all = Setting::new().await;
    assert_eq!(all.log_in().await.outcome, Ending::Sent);
    let before = all.phone.at().keys;
    let again = all.log_in().await;
    assert_eq!(again.reason.unwrap().code, "tried_already");
    assert_eq!(all.phone.at().keys, before);

    // Ten minutes later it works, unless the last try was cut off.
    let file = all.folder.0.join("vault.json");
    for (is_cut, outcome) in [(false, Ending::Sent), (true, Ending::NotSent)] {
        let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let it = &mut saved["allowed"][0];
        assert!(it["is_cut"] == false, "expected an uncut login");
        it["tried"] = 1.into();
        it["is_cut"] = is_cut.into();
        std::fs::write(&file, saved.to_string()).unwrap();
        all.phone.at().tree = Some(sign_in());
        assert_eq!(all.log_in().await.outcome, outcome, "cut: {is_cut}");
    }
    // The owner allows it anew.
    allow(&all.folder.0).await;
    assert_eq!(all.log_in().await.outcome, Ending::Sent);
}

#[tokio::test(start_paused = true)]
async fn a_try_that_is_cut_off_is_not_repeated() {
    let mut all = Setting::new().await;
    let (phone, dir) = (all.phone.clone(), all.folder.0.clone());
    let take = async move {
        wait_while!(phone.at().keys == 0);
        let store = orchardhand::serve::state::Store::open(&dir).unwrap();
        store.update(|state| state.take()).unwrap();
    };
    all.phone.at().touch_time = Duration::from_millis(300);
    let (answer, ()) = tokio::join!(all.log_in(), take);
    let code = answer.reason.as_ref().map(|why| why.code.as_str());
    assert_eq!(
        (answer.outcome, code),
        (Ending::Unknown, Some("taken_over"))
    );
    assert!(all.typed().len() < PASSWORD.len(), "it stopped halfway");
    // However long ago that was.
    let file = all.folder.0.join("vault.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    saved["allowed"][0]["tried"] = 1.into();
    std::fs::write(&file, saved.to_string()).unwrap();
    let entry = logins::find(&all.folder.0, "Shop", None);
    assert!(matches!(entry, Err(why) if why.code == "tried_already"));
}

/// What the app does once so many keys went out.
async fn after_keys(phone: Fake, keys: usize, change: impl FnOnce(&mut RawTree)) {
    wait_while!(phone.at().keys < keys);
    change(phone.at().tree.as_mut().unwrap());
}

#[tokio::test(start_paused = true)]
async fn it_stops_when_the_field_changes_between_keys() {
    type Changes = fn(&mut RawTree);
    let to_name: Changes = |tree| {
        tree.elements[0].traits = Some(FIELD | CURSOR);
        tree.elements[1].traits = Some(SECRET);
    };
    let cases: [(&str, Changes); 5] = [
        ("the cursor goes to another field", to_name),
        ("no cursor", |tree| tree.elements[1].traits = Some(SECRET)),
        ("no mark", |tree| {
            tree.elements[1].traits = Some(FIELD | CURSOR);
        }),
        ("another name", |tree| {
            tree.elements[1].name = Some("New password".into());
        }),
        ("another place", |tree| {
            tree.elements[1].frame = Some([60.0, 200.0, 310.0, 40.0]);
        }),
    ];
    for (what, change) in cases {
        // In the second group, so that the field held something before.
        for submit in [false, true] {
            let mut all = Setting::new().await;
            let change = after_keys(all.phone.clone(), 7, change);
            let (answer, ()) = tokio::join!(all.ask(login(submit)), change);
            // The last key of the group is the last one of all: no other, and no Return.
            assert_eq!(answer.outcome, Ending::Unknown, "{what}");
            assert_eq!(answer.reason.unwrap().code, "field_changed", "{what}");
            assert_eq!(all.phone.at().keys, 10, "{what}");
            let entry = logins::find(&all.folder.0, "Shop", None);
            assert!(matches!(entry, Err(why) if why.code == "tried_already"));
        }
    }
    // A new page with the same field, which is empty.
    let mut all = Setting::new().await;
    let change = after_keys(all.phone.clone(), 10, |tree| tree.elements[1].value = None);
    let (answer, ()) = tokio::join!(all.ask(login(true)), change);
    assert_eq!(answer.outcome, Ending::Unknown);
    assert_eq!(all.phone.at().keys, 10);
    // In the first group, half of it is held back.
    let mut all = Setting::new().await;
    let change = after_keys(all.phone.clone(), 3, to_name);
    let (answer, ()) = tokio::join!(all.ask(login(true)), change);
    assert_eq!(answer.outcome, Ending::Unknown);
    assert_eq!(all.phone.at().keys, 5);
}

#[tokio::test(start_paused = true)]
async fn a_login_needs_the_same_app_throughout() {
    let app = Front::App(APP.into());
    for front in [app.clone(), Front::Home, Front::Unclear("waiting".into())] {
        let mut all = Setting::new().await;
        let phone = all.phone.clone();
        let log = FrontLog::default();
        log.record(&app);
        phone.at().front_log = Some(log.clone());
        let update = async {
            wait_while!(phone.at().keys == 0);
            log.record(&front);
            phone.at().keys
        };
        let (answer, keys) = tokio::join!(all.ask(login(true)), update);
        if front == app {
            assert_eq!(answer.outcome, Ending::Sent);
            assert_eq!(phone.at().keys, PASSWORD.len() + 1);
        } else {
            assert_eq!(answer.outcome, Ending::Unknown);
            assert_eq!(answer.reason.unwrap().code, "stopped");
            assert_eq!(phone.at().keys, keys);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_field_that_only_fills_is_the_same() {
    let mut all = Setting::new().await;
    let before = all.phone.at().trees;
    // It hides what it holds, and a button to show it takes some of the width.
    let fills = after_keys(all.phone.clone(), 3, |tree| {
        tree.elements[1].value = Some("•••".into());
        tree.elements[1].frame = Some([20.0, 150.0, 300.0, 40.0]);
    });
    let (answer, ()) = tokio::join!(all.ask(login(true)), fills);
    assert_eq!(answer.outcome, Ending::Sent);
    assert_eq!(all.phone.at().keys, PASSWORD.len() + 1);
    // Before the vault is asked, before typing, with the keyboard, and after both groups.
    assert_eq!(all.phone.at().trees - before, 5);
}

#[tokio::test(start_paused = true)]
async fn a_reading_that_says_nothing_is_repeated_before_more_keys() {
    let mut all = Setting::new().await;
    let phone = all.phone.clone();
    let gaps = async move {
        wait_while!(phone.at().keys < 3);
        phone.at().tree.as_mut().unwrap().has_gaps = true;
        sleep(Duration::from_secs(2)).await;
        assert_eq!(phone.at().keys, 5);
        phone.at().tree.as_mut().unwrap().has_gaps = false;
    };
    let (answer, ()) = tokio::join!(all.log_in(), gaps);
    assert_eq!(answer.outcome, Ending::Sent);
    assert_password(&all.typed());
}

#[tokio::test(start_paused = true)]
async fn another_name_of_an_item_gives_no_other_try() {
    let other = || Request::Login {
        entry: "shop1".into(),
        submit: false,
    };
    let mut all = Setting::new().await;
    allow_as(Some("yes"), &all.folder.0, "shop1", APP)
        .await
        .unwrap();
    assert_eq!(all.log_in().await.outcome, Ending::Sent);
    let keys = all.phone.at().keys;
    // Not even when the name that was used is gone.
    for _ in 0..2 {
        let again = all.ask(other()).await;
        assert_eq!(again.reason.unwrap().code, "tried_already");
        let _ = logins::remove(&all.folder.0, "Shop", English);
    }
    assert_eq!(all.phone.at().keys, keys);
}

#[tokio::test(start_paused = true)]
async fn the_vault_can_refuse() {
    let mut all = Setting::with(Pretend {
        fails: Some(Failure::Refused),
        ..Pretend::default()
    })
    .await;
    allow_as(Some("yes"), &all.folder.0, "shop1", APP)
        .await
        .unwrap();
    let answer = all.log_in().await;
    all.assert_refused(&answer, "vault_failed");
    // The owner is not asked again at once, under any name.
    for name in ["Shop", "shop1"] {
        let entry = logins::find(&all.folder.0, name, None);
        assert!(matches!(entry, Err(why) if why.code == "tried_already"));
    }
    let answer = all.log_in().await;
    all.assert_refused(&answer, "tried_already");
    assert_eq!(all.vault.asked.load(Ordering::SeqCst), 1);
    // The owner can allow it at once, for all names, and hears which.
    let names = "the same login as shop1, which can then be typed again at once too.";
    let asked = question(&all.folder.0, "Shop", APP).await;
    assert!(asked.contains(names));
    let asked = question(&all.folder.0, "Shop", APP).await;
    assert!(!asked.contains("again at once"), "nothing waits any more");
    // They still share the one try.
    assert!(asked.contains("also allowed as shop1"));
    assert!(logins::find(&all.folder.0, "shop1", None).is_ok());
    let answer = all.log_in().await;
    all.assert_refused(&answer, "vault_failed");
    assert_eq!(all.vault.asked.load(Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn the_owner_is_not_asked_again_after_no_answer() {
    for (fails, code) in [
        (Failure::Late, "tried_already"),
        // Then nobody was asked.
        (Failure::NotInstalled, "vault_failed"),
    ] {
        let vault = Pretend {
            fails: Some(fails),
            ..Pretend::default()
        };
        let mut all = Setting::with(vault).await;
        let answer = all.log_in().await;
        all.assert_refused(&answer, "vault_failed");
        let answer = all.log_in().await;
        all.assert_refused(&answer, code);
    }
}

#[tokio::test(start_paused = true)]
async fn letters_need_the_english_keyboard() {
    for rows in [
        [
            "ㅂㅈㄷㄱㅅㅛㅕㅑㅐㅔ",
            "ㅁㄴㅇㄹㅎㅗㅓㅏㅣ",
            "ㅋㅌㅊㅍㅠㅜㅡ",
        ],
        ["azertyuiop", "qsdfghjklm", "wxcvbn"],
        ["qwertzuiop", "asdfghjkl", "yxcvbnm"],
        ["pyfgcrl", "aoeuidhtns", "qjkxbmwvz"],
        ["qwertyuiop", "asdfghjklñ", "zxcvbnm"],
        ["", "asd", ""],
        ["", "", ""],
    ] {
        let mut all = Setting::new().await;
        let mut tree = sign_in();
        tree.elements.truncate(2);
        tree.elements.extend(keyboard(rows));
        all.phone.at().tree = Some(tree);
        let answer = all.log_in().await;
        let code = match rows[1].is_empty() {
            true => "no_password_field",
            false => "screen_unreadable",
        };
        all.assert_refused(&answer, code);
        assert!(logins::find(&all.folder.0, "Shop", None).is_ok());
    }
    // Shift changes how the keys look, not where they are.
    let mut all = Setting::new().await;
    let mut tree = sign_in();
    tree.elements.truncate(2);
    let capitals = QWERTY.map(str::to_uppercase);
    tree.elements
        .extend(keyboard(capitals.each_ref().map(|row| &**row)));
    all.phone.at().tree = Some(tree);
    assert_eq!(all.log_in().await.outcome, Ending::Sent);
}

#[tokio::test]
async fn the_question_says_what_it_is_about() {
    let folder = Folder::new();
    let mut questions = Vec::new();
    for (entry, app) in [("Shop", APP), ("Shop", "com.example.other"), ("two1", APP)] {
        questions.push(question(&folder.0, entry, app).await);
    }
    let replaces = format!(
        "This replaces what you allowed as Shop before, for {APP} and the commands on this computer."
    );
    let has = |at: usize, part: &str| questions[at].contains(part);
    assert!(has(0, "It is for shop.example.\n") && has(0, "/opt/pretend/op"));
    assert!(!has(0, "me:") && !has(0, "token"), "no secret of the site");
    assert!(has(0, "Agents of `ohand serve` cannot use this app after"));
    assert!(has(0, "`ohand vault share`"));
    assert!(!has(0, "This replaces") && has(1, &replaces));
    assert!(has(2, "It has no site.") && !has(2, "This replaces"));
}

#[tokio::test]
async fn only_the_owner_allows_an_entry() {
    let folder = Folder::new();
    let dir = &folder.0;
    let nobody = logins::allow(dir, &Pretend::default(), None, "Shop", APP, None, English).await;
    assert!(nobody.unwrap_err().to_string().contains("only the owner"));
    for (answer, entry, app) in [
        (Some("no"), "Shop", APP),
        (Some("y"), "Shop", APP),
        (None, "Shop", APP),
        (Some("yes"), "shop", APP),
        (Some("yes"), "Twice", APP),
        (Some("yes"), "Mine", APP),
        (Some("yes"), "Shop", "Notes"),
        (Some("yes"), "Shop", BANK),
        (Some("yes"), "Shop", "com.apple.Preferences"),
        (Some("yes"), "Shop", "com.google.chrome.ios"),
    ] {
        let done = allow_as(answer, dir, entry, app).await;
        assert!(done.is_err(), "unexpected grant");
    }
    assert!(logins::describe(dir, English).unwrap() == "No entry is allowed.");
    // By its ID when the title is not enough.
    allow_as(Some("yes"), dir, "two2", APP).await.unwrap();
    allow(dir).await;
    let list = logins::describe(dir, English).unwrap();
    assert!(list.contains(&format!("Shop  {APP}")) && list.contains("two2"));

    // Without a terminal, the command itself refuses too.
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_ohand"));
    let command = command
        .env("OHAND_STATE_DIR", dir)
        .stdin(std::process::Stdio::null());
    let out = command
        .args(["vault", "allow", "Shop", "--app", APP])
        .output();
    let out = out.unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("only the owner"));
}

#[tokio::test]
async fn the_owner_can_hear_it_in_korean_and_still_types_yes() {
    let folder = Folder::new();
    let dir = &folder.0;
    for (answer, is_allowed) in [("예", false), ("네", false), ("yes", true)] {
        let person = logins::Person::new(Korean, move |question| {
            assert!(question.contains("항목 이름은 Shop입니다.\n"));
            assert!(question.contains("yes"));
            Box::pin(async move { Some(answer.into()) })
        });
        let vault = Pretend::default();
        let done = logins::allow(dir, &vault, Some(&person), "Shop", APP, None, Korean).await;
        assert_eq!(done.is_ok(), is_allowed);
        let said = done.unwrap_or_else(|e| e.to_string());
        assert_eq!(said.contains("허락했습니다."), is_allowed);
    }
    let list = logins::describe(dir, Korean).unwrap();
    assert!(list.starts_with("Shop 항목") && list.contains(APP));
    logins::remove(dir, "Shop", Korean).unwrap();
    assert!(logins::describe(dir, Korean).unwrap() == "허락한 항목이 없습니다.");
}

#[tokio::test]
async fn a_damaged_list_allows_nothing() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("vault.json"), "{}").unwrap();
    let entry = logins::find(&folder.0, "Shop", None);
    assert!(matches!(entry, Err(why) if why.code == "rules_unreadable"));
}
