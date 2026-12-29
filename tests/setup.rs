//! `ohand setup` with a pretend iPhone, Tailscale and pairing. No test pairs for
//! real, because that would show up on the iPhones nearby.

mod common;

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fs,
    future::pending,
    net::IpAddr,
    time::Duration,
};

use common::{Folder, pair};
use orchardhand::{
    cli::{
        answer::{Answer, Ending, Why},
        listening,
        saved::Address,
        setup::{
            self, News, World,
            words::{Language, Line, Words},
        },
        versions,
        way::{Iphone, Tailnet},
        zones::{Area, Zone, Zones},
    },
    pair::{Event, NOBODY, TOO_MANY},
    phone::{Error, Result},
    serve::state::{SETTINGS, State, Store},
};
use tokio::{
    sync::Notify,
    time::{Instant, sleep, timeout},
};

const FIRST: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(100, 64, 0, 1));
const SECOND: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(100, 64, 0, 2));
const REFUSED: &str = "this pairing was refused";
const OTHER: &str = "whatever answered is not the iPhone that was paired";

fn offline(address: IpAddr) -> Iphone {
    Iphone {
        online: false,
        ..iphone(address)
    }
}

fn iphone(address: IpAddr) -> Iphone {
    Iphone {
        name: format!("iphone-{}", if address == FIRST { "one" } else { "two" }),
        address,
        online: true,
        is_own: true,
    }
}

const fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

struct Pretend {
    /// The next one each time that setup asks, and the last one stays.
    tailnets: RefCell<VecDeque<Tailnet>>,
    /// Where the paired iPhone is.
    at: IpAddr,
    /// What the others say.
    others: &'static str,
    /// With `--iphone`.
    named: Option<&'static str>,
    /// What the paired iPhone says instead of proving itself.
    unproven: RefCell<VecDeque<&'static str>>,
    /// Why there is no picture, one after the other.
    refuses: RefCell<VecDeque<(&'static str, &'static str)>>,
    /// The open connection says so this often.
    locked: Cell<usize>,
    lock_checks: RefCell<Vec<Instant>>,
    pairs: Cell<usize>,
    pairing_fails: Cell<bool>,
    /// How many pairings end because of too many wrong digits.
    guessed: Cell<usize>,
    /// How often the owner let go of an iPhone without digits.
    let_go: Cell<usize>,
    /// The iPhone of every pairing that setup made is not in Tailscale.
    newest_is_away: Cell<bool>,
    /// What happens while it pairs, and how long after the event before.
    events: RefCell<Vec<(Duration, Event)>>,
    /// An iPhone is on the cable, and what it answers.
    cable: RefCell<VecDeque<bool>>,
    proofs: RefCell<Vec<IpAddr>>,
    block_save: Option<std::path::PathBuf>,
    looks: Cell<usize>,
    /// Every look takes long, and there is a relay.
    is_relayed: Cell<bool>,
    is_there: Cell<bool>,
    input: Option<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<String>>>,
    /// When somebody presses Return.
    presses: RefCell<VecDeque<Duration>>,
    /// What they type before that.
    types: RefCell<VecDeque<&'static str>>,
    said: RefCell<Vec<Words>>,
    /// The answer to whether they listen to the screen. `None` when they left.
    listens: Cell<Option<&'static str>>,
}

impl Pretend {
    fn new(tailnet: Tailnet) -> Self {
        Self {
            tailnets: RefCell::new([tailnet].into()),
            at: FIRST,
            others: OTHER,
            named: None,
            unproven: RefCell::default(),
            refuses: RefCell::default(),
            locked: Cell::new(0),
            lock_checks: RefCell::default(),
            pairs: Cell::new(0),
            pairing_fails: Cell::new(false),
            guessed: Cell::new(0),
            let_go: Cell::new(0),
            newest_is_away: Cell::new(false),
            events: RefCell::default(),
            cable: RefCell::default(),
            proofs: RefCell::default(),
            block_save: None,
            looks: Cell::new(0),
            is_relayed: Cell::new(false),
            is_there: Cell::new(false),
            input: None,
            presses: RefCell::default(),
            types: RefCell::default(),
            said: RefCell::default(),
            listens: Cell::new(Some("")),
        }
    }

    fn ready() -> Self {
        Self::new(Tailnet::On(vec![iphone(FIRST)]))
    }

    /// Someone sits at the terminal.
    fn there(self) -> Self {
        self.is_there.set(true);
        self
    }

    fn with_input(mut self) -> (tokio::sync::mpsc::UnboundedSender<String>, Self) {
        let (send, receive) = tokio::sync::mpsc::unbounded_channel();
        self.input = Some(tokio::sync::Mutex::new(receive));
        (send, self)
    }

    fn sees(self, tailnets: impl IntoIterator<Item = Tailnet>) -> Self {
        self.tailnets.replace(tailnets.into_iter().collect());
        self
    }

    fn during_the_pairing(self, events: impl IntoIterator<Item = (u64, Event)>) -> Self {
        let events = events.into_iter().map(|(after, e)| (seconds(after), e));
        self.events.replace(events.collect());
        self
    }

    async fn run(&self, folder: &Folder) -> bool {
        self.run_with(folder, false).await
    }

    /// `false` also when it still waits after an hour.
    async fn run_with(&self, folder: &Folder, again: bool) -> bool {
        self.said.borrow_mut().clear();
        let before = self.pairs.get();
        let done = timeout(
            seconds(3600),
            setup::run(&folder.0, again, self.named, self),
        )
        .await;
        let done = done.map_or(None, |done| done.unwrap());
        for words in self.said.borrow().iter() {
            for language in [Language::English, Language::Korean] {
                let line = words.told_in(language, "ohand");
                assert!(
                    !line.contains("100.") && line.ends_with(['.', '?']),
                    "{line}"
                );
                // Nobody can press it.
                assert!(self.is_there() || !line.contains("Return"), "{line}");
                assert_no_key(folder, &line);
            }
        }
        if let Some(ready) = &done {
            assert_eq!(ready.is_new, self.pairs.get() > before);
            assert!(ready.address.is_saved_in(&folder.0));
        }
        done.is_some()
    }

    fn heard(&self, words: &str) -> bool {
        self.said
            .borrow()
            .iter()
            .any(|line| line.told_in(Language::English, "ohand").contains(words))
    }

    fn lines(&self) -> Vec<Line> {
        self.said.borrow().iter().map(|words| words.line).collect()
    }

    fn count(&self, line: Line) -> usize {
        self.lines()
            .into_iter()
            .filter(|said| *said == line)
            .count()
    }

    fn refuse(self, code: &'static str, message: &'static str) -> Self {
        self.refuses.borrow_mut().push_back((code, message));
        self
    }
}

impl World for Pretend {
    fn say(&self, words: &Words) {
        self.said.borrow_mut().push(words.clone());
    }

    fn is_there(&self) -> bool {
        self.is_there.get()
    }

    async fn typed(&self) -> Option<String> {
        if !self.is_there() {
            return None;
        }
        if let Some(input) = &self.input {
            return input.lock().await.recv().await;
        }
        let next = self.presses.borrow().front().copied();
        let Some(after) = next else {
            return pending().await;
        };
        sleep(after).await;
        self.presses.borrow_mut().pop_front();
        let typed = self.types.borrow_mut().pop_front();
        Some(typed.unwrap_or_default().into())
    }

    async fn answer(&self, question: &Words) -> Option<String> {
        self.say(question);
        self.listens.get().map(str::to_owned)
    }

    async fn tailnet(&self) -> Tailnet {
        let mut tailnets = self.tailnets.borrow_mut();
        match tailnets.len() {
            1 => tailnets[0].clone(),
            _ => tailnets.pop_front().unwrap(),
        }
    }

    async fn pair(
        &self,
        total: Option<Duration>,
        leave: &Notify,
        tell: &dyn Fn(Event),
    ) -> Result<Vec<u8>> {
        self.pairs.set(self.pairs.get() + 1);
        tell(Event::Listening);
        if self.pairing_fails.get() {
            match total {
                Some(total) => sleep(total).await,
                None => pending().await,
            }
            return Err(Error::Connect(NOBODY.into()));
        }
        for (after, event) in self.events.take() {
            tokio::select! {
                () = sleep(after) => {}
                // It waits for the next one.
                () = leave.notified() => {
                    self.let_go.set(self.let_go.get() + 1);
                    sleep(seconds(1)).await;
                }
            }
            tell(event);
        }
        if let Some(left) = self.guessed.get().checked_sub(1) {
            self.guessed.set(left);
            return Err(Error::Invalid(TOO_MANY.into()));
        }
        sleep(seconds(1)).await;
        let file = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        pair(&file);
        let bytes = fs::read(&file).unwrap();
        fs::remove_file(file).unwrap();
        Ok(bytes)
    }

    async fn show_developer_mode(&self, trust: &dyn Fn()) -> Option<Result<()>> {
        let works = self.cable.borrow_mut().pop_front()?;
        trust();
        Some(match works {
            true => Ok(()),
            false => Err(Error::Invalid("not trusted".into())),
        })
    }

    async fn prove(&self, address: &Address) -> Result<()> {
        self.proofs.borrow_mut().push(address.host);
        let is_new = !address.pairing_file.ends_with("mine.plist");
        if address.host != self.at || is_new && self.newest_is_away.get() {
            return Err(Error::Connect(self.others.into()));
        }
        if let Some(path) = &self.block_save {
            fs::create_dir(path).unwrap();
        }
        match self.unproven.borrow_mut().pop_front() {
            Some(why) => Err(Error::Invalid(why.into())),
            None => Ok(()),
        }
    }

    async fn look(&self, _: &Address, tell: &dyn Fn(News)) -> Result<Answer> {
        self.looks.set(self.looks.get() + 1);
        if self.is_relayed.get() {
            tell(News::ThroughRelay);
        }
        Ok(match self.refuses.borrow_mut().pop_front() {
            Some((code, message)) => {
                let why = Why {
                    code: code.into(),
                    message: message.into(),
                };
                Answer::new(Ending::Failed, Some(why))
            }
            None => Answer::new(Ending::Ok, None),
        })
    }

    async fn is_locked(&self, _: &Address) -> bool {
        self.lock_checks.borrow_mut().push(Instant::now());
        let left = self.locked.get();
        self.locked.set(left.saturating_sub(1));
        left > 0
    }
}

/// Nothing of any pairing file, except the words that all of them share.
fn assert_no_key(folder: &Folder, said: &str) {
    for (_, content) in files(folder)
        .iter()
        .filter(|(name, _)| name != "iphone.json")
    {
        let content = String::from_utf8_lossy(content);
        let values = content
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with('<'));
        let mut count = 0;
        for value in values {
            assert!(!said.contains(value), "a key was shown");
            count += 1;
        }
        assert!(
            count >= 3,
            "both keys of this computer and the one of the iPhone"
        );
    }
}

/// Every file that setup writes, with its content.
fn files(folder: &Folder) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<_> = fs::read_dir(&folder.0)
        .unwrap()
        .map(|entry| entry.unwrap())
        .map(|entry| (entry.file_name().into_string().unwrap(), entry.path()))
        .filter(|(name, _)| name.starts_with("pairing") || name == "iphone.json")
        .map(|(name, path)| (name, fs::read(path).unwrap()))
        .collect();
    all.sort();
    all
}

/// Without any rules of an owner yet.
fn untouched() -> Folder {
    let folder = Folder::new();
    fs::remove_file(folder.0.join("state.json")).unwrap();
    folder
}

fn save(folder: &Folder, host: IpAddr) {
    let file = folder.0.join("mine.plist");
    if !file.exists() {
        pair(&file);
    }
    let address = Address::new(host, 1, &file).unwrap();
    address.save(&folder.0).unwrap();
}

fn saved(folder: &Folder) -> Address {
    Address::load(&folder.0).unwrap().unwrap()
}

#[tokio::test(start_paused = true)]
async fn pairs_once_and_then_changes_nothing() {
    let (folder, world) = (Folder::new(), Pretend::ready());
    assert!(world.run(&folder).await);
    assert_eq!((world.pairs.get(), world.looks.get()), (1, 1));
    assert_eq!(saved(&folder).host, FIRST);
    let before = files(&folder);
    assert_eq!(before.len(), 2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let about = fs::metadata(saved(&folder).pairing_file).unwrap();
        assert_eq!(about.permissions().mode() & 0o777, 0o600);
    }
    for _ in 0..3 {
        assert!(world.run(&folder).await);
    }
    assert_eq!((world.pairs.get(), world.looks.get()), (1, 4));
    assert_eq!(files(&folder), before);
}

/// Not even the rules of the owner are there yet.
#[tokio::test(start_paused = true)]
async fn works_in_a_folder_that_does_not_exist_yet() {
    let folder = Folder::new();
    let inside = Folder(folder.0.join("new"));
    let world = Pretend::ready();
    assert!(world.run(&inside).await);
    assert_eq!((world.pairs.get(), world.looks.get()), (1, 1));
}

#[tokio::test(start_paused = true)]
async fn a_running_server_is_left_alone() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let lock = fs::File::create(folder.0.join("serve.lock")).unwrap();
    lock.lock().unwrap();
    let world = Pretend::ready();
    assert!(world.run(&folder).await);
    assert_eq!(world.looks.get(), 0);
    assert!(world.heard("nothing was checked") && !world.heard("Connected"));
}

#[tokio::test(start_paused = true)]
async fn says_one_thing_to_do_when_tailscale_is_not_ready() {
    let of_others = Iphone {
        is_own: false,
        ..iphone(FIRST)
    };
    for (tailnet, words) in [
        (Tailnet::Unknown, "Get it from tailscale.com"),
        (Tailnet::Off, "Tailscale is off on this computer"),
        (Tailnet::On(vec![]), "Get Tailscale from the App Store"),
        (Tailnet::On(vec![of_others]), "from the App Store"),
        (Tailnet::On(vec![offline(FIRST)]), "open the Tailscale app"),
    ] {
        let (folder, world) = (Folder::new(), Pretend::new(tailnet.clone()));
        assert!(!world.run(&folder).await, "{tailnet:?}");
        assert!(world.heard(words), "{:?}", world.said);
        assert!(world.heard("Then run `ohand setup` again."));
        assert!(!world.heard("notice"), "nobody looks anymore");
        assert_eq!((world.pairs.get(), world.looks.get()), (0, 0));
        assert_eq!(files(&folder), []);
    }
}

/// The way of a new owner. Nobody presses anything on the computer.
#[tokio::test(start_paused = true)]
async fn goes_on_by_itself_from_nothing_to_the_end() {
    let folder = untouched();
    let code = Event::Code("012345".into());
    let world = Pretend::ready()
        .there()
        .refuse("locked", "the iPhone is locked")
        .during_the_pairing([(20, code)])
        .sees([
            Tailnet::Unknown,
            Tailnet::Off,
            Tailnet::On(vec![]),
            Tailnet::On(vec![offline(FIRST)]),
            Tailnet::On(vec![iphone(FIRST)]),
        ]);
    assert!(world.run(&folder).await);
    assert_eq!((world.pairs.get(), world.looks.get()), (1, 2));
    assert_eq!(
        world.lines(),
        [
            Line::Hello,
            Line::AsksWhoListens,
            Line::LooksForNew,
            Line::TailscaleMissing,
            Line::Noticing,
            Line::TailscaleOff,
            Line::NoIphone,
            Line::Offline,
            Line::SameWifi,
            Line::OpenMenu,
            Line::Choose,
            Line::PasscodeOnIphone,
            Line::NotThere,
            Line::Digits,
            Line::Paired,
            Line::NotTyped,
            Line::Connecting,
            Line::SettingsFromTheStart,
            Line::Locked,
            Line::Connected,
        ]
    );
    assert!(world.heard("on the iPhone: 0, 1, 2, 3, 4, 5. To hear"));

    assert!(world.run(&folder).await);
    let lines = [Line::AlreadyPaired, Line::Connecting, Line::Connected];
    assert_eq!(world.lines(), lines);

    // Listening adds no question about the optional tap, even on the first run.
    let folder = untouched();
    let world = Pretend::ready().there();
    world.listens.set(Some("y"));
    assert!(world.run(&folder).await);
    assert_eq!(world.count(Line::Listens), 1);
    assert_eq!(world.count(Line::TrySeven), 0);
    assert!(world.run(&folder).await);
    assert_eq!(world.lines(), lines);
}

#[tokio::test(start_paused = true)]
async fn asks_once_who_listens_and_only_a_yes_is_one() {
    for (typed, saved) in [
        (Some("y"), Some(true)),
        (Some("ㅛ"), Some(true)),
        (Some(""), Some(false)),
        (Some("n"), Some(false)),
        (Some("what"), Some(false)),
        (None, None),
    ] {
        let folder = Folder::new();
        let world = Pretend::new(Tailnet::Off).there();
        world.listens.set(typed);
        assert!(!world.run(&folder).await);
        let lines = world.lines();
        assert_eq!(lines[..2], [Line::Hello, Line::AsksWhoListens]);
        assert_eq!(lines.contains(&Line::Listens), saved == Some(true));
        assert_eq!(listening::said(&folder.0), saved, "{typed:?}");
        // Setup is not done yet, and they said it already.
        assert!(!world.run(&folder).await);
        let asks_again = world.lines().contains(&Line::AsksWhoListens);
        assert_eq!(asks_again, saved.is_none());
    }
    // Without a terminal nobody is asked.
    let folder = Folder::new();
    let world = Pretend::new(Tailnet::Off);
    assert!(!world.run(&folder).await);
    assert!(!world.lines().contains(&Line::AsksWhoListens));
    assert_eq!(listening::said(&folder.0), None);
}

#[tokio::test(start_paused = true)]
async fn only_someone_new_starts_with_settings_that_agents_may_open() {
    let settings = |folder: &Folder| {
        let state = Store::open(&folder.0).unwrap().read().unwrap();
        (state.is_protected(SETTINGS), state.may_open(SETTINGS))
    };
    let said = Line::SettingsFromTheStart;

    // Also when a first try ended before the pairing.
    let folder = untouched();
    let world = Pretend::ready().there();
    world.pairing_fails.set(true);
    assert!(!world.run(&folder).await);
    assert_eq!((world.count(said), settings(&folder)), (0, (true, false)));
    let world = Pretend::ready().there();
    assert!(world.run(&folder).await);
    assert_eq!((world.count(said), settings(&folder)), (1, (true, true)));

    // Whoever closes it again is not overruled by the next pairing, not even after
    // everything else was deleted.
    let store = Store::open(&folder.0).unwrap();
    store.update(|s| s.protect(SETTINGS.into())).unwrap();
    assert!(world.run_with(&folder, true).await);
    assert_eq!((world.count(said), settings(&folder)), (0, (true, false)));
    for file in fs::read_dir(&folder.0).unwrap() {
        let file = file.unwrap().path();
        if !file.ends_with("settings-decided") {
            fs::remove_file(file).unwrap();
        }
    }
    let world = Pretend::ready().there();
    assert!(world.run(&folder).await);
    assert_eq!(world.pairs.get(), 1);
    assert_eq!((world.count(said), settings(&folder)), (0, (true, false)));

    // An iPhone was there before, without any rules of the owner.
    let folder = untouched();
    save(&folder, FIRST);
    let world = Pretend::ready().there();
    assert!(world.run_with(&folder, true).await);
    assert_eq!(world.pairs.get(), 1);
    assert_eq!((world.count(said), settings(&folder)), (0, (true, false)));

    // The owner changed the rules before the first iPhone.
    for (change, expected) in [
        (State::protect as fn(&mut State, String), (true, false)),
        (|s, _| assert!(s.unprotect(SETTINGS)), (false, true)),
    ] {
        let folder = untouched();
        let store = Store::open(&folder.0).unwrap();
        store
            .update(|s| change(s, "com.example.bank".into()))
            .unwrap();
        let world = Pretend::ready().there();
        assert!(world.run(&folder).await);
        assert_eq!((world.count(said), settings(&folder)), (0, expected));
    }

    // The owner closed it before, which leaves the rules as they are. Or nobody can tell.
    for is_readable in [true, false] {
        let folder = untouched();
        match is_readable {
            true => assert!(Store::open(&folder.0).unwrap().settings_decided().unwrap()),
            false => fs::create_dir(folder.0.join("settings-decided")).unwrap(),
        }
        let world = Pretend::ready().there();
        assert!(world.run(&folder).await);
        assert_eq!((world.count(said), settings(&folder)), (0, (true, false)));
    }

    // Nobody would read that.
    let folder = untouched();
    let world = Pretend::ready();
    assert!(world.run(&folder).await);
    assert_eq!((world.count(said), settings(&folder)), (0, (true, false)));

    // It was paired, but has not proved to be the iPhone.
    let folder = untouched();
    let world = Pretend::ready().there();
    world.newest_is_away.set(true);
    assert!(!world.run(&folder).await);
    assert_eq!(world.pairs.get(), 1);
    assert_eq!((world.count(said), settings(&folder)), (0, (true, false)));
}

#[tokio::test(start_paused = true)]
async fn return_says_the_present_thing_again() {
    let folder = Folder::new();
    let first = Event::Code("111111".into());
    let second = Event::Code("222222".into());
    let world = Pretend::ready().there().during_the_pairing([
        (10, first),
        (20, Event::WrongCode),
        (10, second),
        (20, Event::TooOld),
    ]);
    // In the menus, twice at the first digits, after the wrong ones, and at the new ones.
    world
        .presses
        .replace([5, 10, 5, 15, 10].map(seconds).into());
    assert!(world.run(&folder).await);
    let said = world.said.borrow();
    let said: Vec<_> = said[3..]
        .iter()
        .map(|w| w.told_in(Language::English, "ohand"))
        .collect();
    let begins = [
        "Now pair",
        "On the iPhone, open",
        "In the list of other devices",
        "If the iPhone asks for its passcode",
        "If a menu or the button is not there",
        "If there is no list of devices",
        "Now pair",
        "On the iPhone, open",
        "In the list of other devices",
        "If the iPhone asks for its passcode",
        "Type these six digits on the iPhone: 1, 1, 1, 1, 1, 1.",
        "The digits are 1, 1, 1, 1, 1, 1.",
        "The digits are 1, 1, 1, 1, 1, 1.",
        "Those digits did not match.",
        "Those digits did not match.",
        "The digits from before no longer work. The new ones are 2, 2, 2, 2, 2, 2.",
        "The digits are 2, 2, 2, 2, 2, 2.",
        "Those digits are too old now.",
        "Paired.",
    ];
    for (line, begin) in said.iter().zip(begins) {
        assert!(line.starts_with(begin), "{line} is not {begin}");
    }
}

#[tokio::test(start_paused = true)]
async fn everything_that_goes_wrong_while_pairing_has_words() {
    let (folder, code) = (Folder::new(), Event::Code("123456".into()));
    let world = Pretend::ready().there().during_the_pairing([
        // It only had a look.
        (1, Event::CannotStart("odd".into())),
        (1, Event::Came),
        (1, Event::NotStarted),
        (1, Event::Came),
        (1, Event::CannotStart("odd".into())),
        (1, code.clone()),
        (1, Event::Ended),
        (1, code.clone()),
        (1, Event::WrongCodes(seconds(60))),
        (60, Event::GoesOn),
        (1, code),
    ]);
    assert!(world.run(&folder).await);
    assert!(world.heard("I wait 60 seconds."));
    assert_eq!(world.count(Line::NotStarted), 1, "not twice in a row");
    assert_eq!(world.count(Line::Came), 1);
    for line in [Line::Cancelled, Line::ThreeWrong, Line::ChooseAgain] {
        assert_eq!(world.count(line), 1);
    }
    assert_eq!(world.count(Line::DigitsChanged), 2);
}

/// Some device nearby comes and goes all the time.
#[tokio::test(start_paused = true)]
async fn stays_quiet_when_nobody_types_the_digits() {
    let code = |n: u32| Event::Code(format!("{n:06}"));
    let mut events: Vec<_> = (0..200)
        .flat_map(|n| [(1, code(n)), (1, Event::Ended)])
        .collect();
    events.extend([
        (1, code(777_777)),
        (9, Event::WrongCode),
        (1, code(888_888)),
    ]);
    let folder = Folder::new();
    let world = Pretend::ready().there().during_the_pairing(events);
    // While the iPhone shows its box.
    world.presses.replace([seconds(405)].into());
    assert!(world.run(&folder).await);
    let lines = world.lines();
    let first = lines.iter().position(|line| *line == Line::Digits).unwrap();
    assert_eq!(
        lines[first..first + 9],
        [
            Line::Digits,
            Line::Cancelled,
            Line::DigitsChanged,
            Line::DigitsChanged,
            Line::DigitsOnReturn,
            Line::DigitsAgain,
            // Somebody typed.
            Line::WrongDigits,
            Line::DigitsChanged,
            Line::Paired,
        ]
    );
    assert!(world.heard("The digits are 7, 7, 7, 7, 7, 7."));
    assert!(world.heard("The new ones are 8, 8, 8, 8, 8, 8."));

    // Without a terminal, nobody could ask for them.
    let folder = Folder::new();
    let events = (0..9).flat_map(|n| [(1, code(n)), (1, Event::Ended)]);
    let world = Pretend::ready().during_the_pairing(events);
    assert!(world.run(&folder).await);
    let digits = world.count(Line::DigitsAlone) + world.count(Line::DigitsChanged);
    assert_eq!((digits, world.count(Line::Cancelled)), (9, 1));
}

#[tokio::test(start_paused = true)]
async fn goes_on_after_many_wrong_digits_only_when_somebody_is_there() {
    let folder = Folder::new();
    let world = Pretend::ready().there();
    world.guessed.set(1);
    assert!(!world.run(&folder).await, "it waits for Return");
    assert_eq!((world.pairs.get(), world.count(Line::ManyWrong)), (1, 1));
    assert!(files(&folder).is_empty());

    world.guessed.set(1);
    world.presses.replace([seconds(1800)].into());
    assert!(world.run(&folder).await);
    assert_eq!(world.pairs.get(), 3);

    let (folder, world) = (Folder::new(), Pretend::ready());
    world.guessed.set(1);
    assert!(!world.run(&folder).await);
    assert_eq!(world.lines().last(), Some(&Line::ManyWrongAlone));
}

/// Somebody else on the Wi-Fi was faster, or it is an iPhone for later.
#[tokio::test(start_paused = true)]
async fn goes_back_to_the_iphone_from_before() {
    let folder = Folder::new();
    save(&folder, FIRST);
    sleep(seconds(1)).await;
    std::thread::sleep(Duration::from_millis(20));
    pair(&folder.0.join("pairing-1.plist"));
    let before = files(&folder);
    let world = Pretend::ready();
    world.newest_is_away.set(true);
    for _ in 0..2 {
        assert!(world.run(&folder).await);
        assert_eq!(
            world.lines()[1..],
            [Line::Connecting, Line::PairingFromBefore, Line::Connected,]
        );
        // It looks for the newest one first, every time.
        assert_eq!(files(&folder), before);
    }

    // Not if that one does not prove itself either.
    let world = Pretend {
        at: SECOND,
        ..Pretend::new(Tailnet::On(vec![iphone(SECOND)]))
    };
    world.newest_is_away.set(true);
    assert!(!world.run(&folder).await);
    assert!(world.heard("If you never typed digits"));

    // And not right after somebody asked for a new one.
    let world = Pretend::ready();
    world.newest_is_away.set(true);
    assert!(!world.run_with(&folder, true).await);
    assert_eq!(world.count(Line::PairingFromBefore), 0);
    assert_eq!(world.count(Line::OtherIphone), 1);
}

/// One at a time, each only once, and not to someone who found the way.
#[tokio::test(start_paused = true)]
async fn gives_hints_while_no_iphone_comes() {
    let hints = [
        Line::OtherWifi,
        Line::DeveloperModeFirst,
        Line::DeveloperModeMissing,
    ];
    let code = || Event::Code("123456".into());
    for (after, expected) in [(50, 0), (70, 1), (100, 2), (1000, 3)] {
        let folder = Folder::new();
        let events = [(after, code()), (1000, Event::TooOld), (1, code())];
        let world = Pretend::ready().there().during_the_pairing(events);
        assert!(world.run(&folder).await);
        let said = hints.map(|line| world.count(line));
        assert_eq!(
            said,
            [0, 1, 2].map(|i| usize::from(i < expected)),
            "{after}"
        );
        assert!(!world.heard("I asked the iPhone"));
    }

    // Its owner types the passcode for a long time.
    let folder = Folder::new();
    let events = [(10, Event::Came), (280, code())];
    let world = Pretend::ready().there().during_the_pairing(events);
    world.cable.replace([true].into());
    assert!(world.run(&folder).await);
    assert_eq!(hints.map(|line| world.count(line)), [0, 0, 0]);
    assert_eq!(world.cable.borrow().len(), 1, "it was not asked");

    // Then the cable, which only works the second time.
    let folder = Folder::new();
    let world = Pretend::ready().there().during_the_pairing([(600, code())]);
    world.cable.replace([false, true, true].into());
    assert!(world.run(&folder).await);
    let after = [Line::Trust, Line::CableAgain, Line::Shown];
    assert_eq!(world.lines()[11..14], after, "{:?}", world.lines());
    assert_eq!(world.cable.borrow().len(), 1, "it is asked no more");
}

/// Nobody who finds no button should have to wait for the hints.
#[tokio::test(start_paused = true)]
async fn return_says_at_once_what_helps_before_there_are_digits() {
    let folder = Folder::new();
    let code = Event::Code("123456".into());
    let world = Pretend::ready().there().during_the_pairing([(30, code)]);
    world.presses.replace([5, 5, 5, 5].map(seconds).into());
    // Long before its time.
    world.cable.replace([true].into());
    assert!(world.run(&folder).await);
    let steps = [
        Line::SameWifi,
        Line::OpenMenu,
        Line::Choose,
        Line::PasscodeOnIphone,
    ];
    let mut expected = steps.to_vec();
    expected.push(Line::NotThere);
    expected.push(Line::DeveloperModeFirst);
    expected.extend(steps);
    expected.push(Line::DeveloperModeMissing);
    expected.extend(steps);
    let lines = world.lines();
    assert_eq!(lines[3..3 + expected.len()], expected);
    for line in [
        Line::DeveloperModeFirst,
        Line::DeveloperModeMissing,
        Line::Shown,
        Line::OtherWifi,
    ] {
        assert_eq!(world.count(line), 1, "{line:?}");
    }
}

/// Someone may need longer than any limit.
#[tokio::test(start_paused = true)]
async fn waits_for_a_pairing_until_it_is_stopped() {
    let (folder, world) = (Folder::new(), Pretend::ready().there());
    world.pairing_fails.set(true);
    assert!(!world.run(&folder).await);
    assert_eq!(world.pairs.get(), 1);
    assert_eq!(world.lines().len(), 11, "{:?}", world.lines());
}

#[tokio::test(start_paused = true)]
async fn says_that_it_looks_for_new_versions_only_while_it_does() {
    for on in [true, false] {
        let folder = Folder::new();
        versions::switch(&folder.0, on).unwrap();
        let world = Pretend::ready().there();
        world.pairing_fails.set(true);
        assert!(!world.run(&folder).await);
        assert_eq!(world.count(Line::LooksForNew), usize::from(on));
    }
}

/// A sleeping iPhone is asked less and less often, but never given up.
#[tokio::test(start_paused = true)]
async fn asks_a_locked_iphone_less_and_less_often() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let world = Pretend::ready().there().refuse("locked", "it is locked");
    world.locked.set(8);
    assert!(world.run(&folder).await);
    assert_eq!(world.count(Line::Locked), 1);
    assert_eq!(world.looks.get(), 2, "only once it is unlocked");
    let checks = world.lock_checks.take();
    let pauses: Vec<u64> = checks.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect();
    assert!(pauses.is_sorted(), "{pauses:?}");
    assert!(pauses[0] >= 10 && pauses[7] <= 42, "{pauses:?}");

    // Whoever says that it is done does not wait for that.
    let world = Pretend::ready().there().refuse("locked", "it is locked");
    world.presses.replace([seconds(1)].into());
    let began = Instant::now();
    assert!(world.run(&folder).await);
    assert!(began.elapsed() < seconds(2));
}

#[tokio::test(start_paused = true)]
async fn says_once_that_a_relay_is_on_the_way() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let world = Pretend::ready().there().refuse("locked", "it is locked");
    world.is_relayed.set(true);
    assert!(world.run(&folder).await);
    assert_eq!(world.looks.get(), 2);
    assert_eq!(world.count(Line::ThroughRelay), 1);
    assert!(world.heard("same Wi-Fi"));
}

#[tokio::test(start_paused = true)]
async fn follows_the_restart_for_developer_mode() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let on = || Tailnet::On(vec![iphone(FIRST)]);
    let off = || Tailnet::On(vec![offline(FIRST)]);
    let world = Pretend::ready()
        .there()
        .refuse("not_connected", "Developer Mode is off")
        .refuse("not_connected", "timed out")
        .sees([on(), on(), off(), off(), on()]);
    assert!(world.run(&folder).await);
    assert_eq!(
        world.lines()[2..],
        [
            Line::DeveloperModeOff,
            Line::Noticing,
            Line::Restarting,
            Line::Back,
            Line::NoAnswer,
            Line::Connected,
        ]
    );

    // It stays away.
    let world = Pretend::ready()
        .there()
        .refuse("not_connected", "Developer Mode is off")
        .sees([on(), off()]);
    assert!(!world.run(&folder).await);
    assert_eq!(world.lines()[4..], [Line::Restarting, Line::Offline]);
}

#[tokio::test(start_paused = true)]
async fn reminds_once_and_then_stays_quiet() {
    let folder = Folder::new();
    let world = Pretend::new(Tailnet::On(vec![offline(FIRST)])).there();
    assert!(!world.run(&folder).await);
    let lines = [
        Line::Hello,
        Line::AsksWhoListens,
        Line::LooksForNew,
        Line::Offline,
        Line::Noticing,
        Line::StillWaiting,
    ];
    assert_eq!(world.lines(), lines);
}

/// It is not in Tailscale yet, but another one of the owner's is.
#[tokio::test(start_paused = true)]
async fn waits_for_the_iphone_that_was_paired() {
    let folder = Folder::new();
    let one = || Tailnet::On(vec![iphone(FIRST), offline(SECOND)]);
    let both = Tailnet::On(vec![iphone(FIRST), iphone(SECOND)]);
    let world = Pretend {
        at: SECOND,
        ..Pretend::ready()
    };
    let world = world.there().sees([one(), one(), one(), both]);
    assert!(world.run(&folder).await);
    assert_eq!(saved(&folder).host, SECOND);
    assert_eq!(world.pairs.get(), 1);
    // The other one is not asked again and again.
    assert_eq!(*world.proofs.borrow(), [FIRST, SECOND]);
    let lines = world.lines();
    let first = lines.iter().position(|line| *line == Line::InTailscale);
    let other = lines.iter().position(|line| *line == Line::OtherIphone);
    assert!(other < first, "said only when it is sure: {lines:?}");
    assert_eq!(world.count(Line::InTailscale), 1);
}

/// Another iPhone that is on says nothing about the owner's.
#[tokio::test(start_paused = true)]
async fn never_calls_an_iphone_the_owners_before_it_is_paired() {
    let (folder, world) = (Folder::new(), Pretend::ready().there());
    world.pairing_fails.set(true);
    assert!(!world.run(&folder).await);
    assert!(!world.heard("Your iPhone is"), "{:?}", world.lines());
}

/// The iPhone proved itself and does not know this computer anymore.
#[tokio::test(start_paused = true)]
async fn pairs_anew_by_itself_only_once_and_says_so_first() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let old = fs::read(folder.0.join("mine.plist")).unwrap();
    let world = Pretend::ready().there().refuse("not_connected", REFUSED);
    assert!(world.run(&folder).await);
    assert_eq!(world.pairs.get(), 1);
    let lines = world.lines();
    assert_eq!(lines[2..4], [Line::PairNew, Line::SameWifi], "{lines:?}");
    assert!(saved(&folder).pairing_file.ends_with("pairing-1.plist"));
    assert_eq!(fs::read(folder.0.join("mine.plist")).unwrap(), old);

    let refused = || Pretend::ready().there().refuse("not_connected", REFUSED);
    let world = refused().refuse("not_connected", REFUSED);
    assert!(!world.run(&folder).await);
    assert_eq!((world.pairs.get(), world.looks.get()), (1, 2));
    assert_eq!(world.lines().last(), Some(&Line::PairingRefused));

    // Also a pairing that was not saved yet.
    let folder = Folder::new();
    let world = Pretend::ready().there();
    world.unproven.replace([REFUSED].into());
    assert!(world.run(&folder).await);
    assert_eq!(world.pairs.get(), 2);

    // A new one would lose the proxy that the owner chose.
    let proxied = saved(&folder).through(Some("127.0.0.1:1055".parse().unwrap()));
    proxied.save(&folder.0).unwrap();
    let world = refused();
    assert!(!world.run(&folder).await);
    assert_eq!(world.pairs.get(), 0);
    assert!(saved(&folder) == proxied);
}

#[tokio::test(start_paused = true)]
async fn waits_for_control_and_does_not_look_before() {
    let folder = Folder::new();
    save(&folder, FIRST);
    folder.rules(true);
    let world = Pretend::ready().there();
    let give = async {
        sleep(seconds(60)).await;
        assert_eq!(world.looks.get(), 0);
        folder.rules(false);
    };
    let (done, ()) = tokio::join!(world.run(&folder), give);
    assert!(done);
    let lines = world.lines();
    assert_eq!(
        (world.looks.get(), world.count(Line::Taken)),
        (1, 1),
        "{lines:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_pairing_is_kept_when_it_ends_too_early() {
    let folder = Folder::new();
    let world = Pretend {
        others: "timed out",
        at: SECOND,
        ..Pretend::ready()
    };
    assert!(!world.run(&folder).await);
    assert_eq!(world.pairs.get(), 1);
    assert!(Address::load(&folder.0).unwrap().is_none());
    let before = files(&folder);

    let world = Pretend::ready();
    assert!(world.run(&folder).await);
    assert_eq!(world.pairs.get(), 0, "the code is typed only once");
    assert_eq!(files(&folder)[1..], before);
}

#[tokio::test(start_paused = true)]
async fn a_failed_pairing_leaves_nothing() {
    let (folder, world) = (Folder::new(), Pretend::ready());
    world.pairing_fails.set(true);
    assert!(!world.run(&folder).await);
    assert!(world.heard("No iPhone was paired in five minutes"));
    assert_eq!(files(&folder), []);
}

/// Something else on the Wi-Fi may have come first.
#[tokio::test(start_paused = true)]
async fn return_lets_go_of_an_iphone_without_digits() {
    let code = || Event::Code("123456".into());
    let folder = Folder::new();
    let events = [(10, Event::Came), (100, Event::Came), (100, code())];
    let world = Pretend::ready().there().during_the_pairing(events);
    world.presses.replace([seconds(20)].into());
    assert!(world.run(&folder).await);
    assert_eq!(world.let_go.get(), 1);
    assert_eq!(world.count(Line::LetGo), 1);
    assert_eq!(world.count(Line::Came), 2);

    // With digits, it says them again.
    let folder = Folder::new();
    let events = [
        (10, Event::Came),
        (1, code()),
        (100, Event::Ended),
        (1, code()),
    ];
    let world = Pretend::ready().there().during_the_pairing(events);
    world.presses.replace([seconds(20)].into());
    assert!(world.run(&folder).await);
    assert_eq!((world.let_go.get(), world.count(Line::DigitsAgain)), (0, 1));

    // Without a terminal, the general check sees that no line asks for Return.
    let folder = Folder::new();
    let world = Pretend::ready().during_the_pairing([(10, Event::Came), (9, code())]);
    assert!(world.run(&folder).await);
    assert_eq!(world.count(Line::CameAlone), 1);
}

#[tokio::test(start_paused = true)]
async fn saves_only_the_iphone_that_proves_itself() {
    let folder = Folder::new();
    let world = Pretend {
        at: SECOND,
        ..Pretend::ready()
    };
    assert!(!world.run(&folder).await);
    assert!(world.heard("The iPhone that you paired is not in Tailscale yet"));
    assert_eq!(*world.proofs.borrow(), [FIRST]);
    assert!(Address::load(&folder.0).unwrap().is_none());
}

/// No other iPhone of the owner hears of this.
#[tokio::test(start_paused = true)]
async fn asks_which_iphone_it_is_when_there_are_several() {
    let third: IpAddr = "100.64.0.3".parse().unwrap();
    let several = |count| {
        let all = [FIRST, SECOND, third].map(iphone);
        Tailnet::On(all[..count].to_vec())
    };
    let folder = Folder::new();
    let at = |world| Pretend {
        at: SECOND,
        ..world
    };
    let world = at(Pretend::new(several(2)).there());
    // Nonsense first.
    world.presses.replace([1, 1, 1].map(seconds).into());
    world.types.replace(["", "7", " 2"].into());
    assert!(world.run(&folder).await);
    assert!(world.heard("Number 1, iphone-one.") && world.heard("Number 2, iphone-two."));
    assert_eq!(world.count(Line::ManyIphones), 3);
    assert_eq!(*world.proofs.borrow(), [SECOND]);
    assert_eq!(saved(&folder).host, SECOND);

    // The wrong one, and then only one is left. It keeps its number, and is not used
    // before the owner says so.
    let folder = Folder::new();
    let world = at(Pretend::new(several(2)).there());
    world.presses.replace([seconds(1)].into());
    world.types.replace(["1"].into());
    assert!(!world.run(&folder).await);
    assert_eq!(*world.proofs.borrow(), [FIRST]);
    let folder = Folder::new();
    let world = at(Pretend::new(several(2)).there());
    world.presses.replace([seconds(1); 2].into());
    world.types.replace(["1", "2"].into());
    assert!(world.run(&folder).await);
    assert_eq!(world.count(Line::NotThatOne), 1);
    assert_eq!(world.count(Line::ManyIphones), 1);
    assert_eq!(world.count(Line::OneLeft), 1);
    assert_eq!(*world.proofs.borrow(), [FIRST, SECOND]);

    // The wrong one does not answer at all, so nobody knows that it is another one.
    let folder = Folder::new();
    let world = Pretend {
        others: "timed out",
        ..at(Pretend::new(several(2)).there())
    };
    world.presses.replace([seconds(1); 3].into());
    world.types.replace(["1", "0", "2"].into());
    assert!(world.run(&folder).await);
    assert_eq!(world.count(Line::ChooseAnother), 1);
    assert_eq!(world.count(Line::ManyIphones), 2);
    assert_eq!(*world.proofs.borrow(), [FIRST, SECOND]);

    // It comes while the question waits.
    let folder = Folder::new();
    let mut all = vec![several(2); 4];
    all.push(several(3));
    let world = Pretend {
        at: third,
        ..Pretend::ready()
    };
    let world = world.there().sees(all);
    // There is no third one at first.
    world.presses.replace([seconds(1); 20].into());
    world.types.replace(["3"; 20].into());
    assert!(world.run(&folder).await);
    assert!(world.heard("Number 3, "));
    assert_eq!(*world.proofs.borrow(), [third]);

    // One goes away while the question waits, and then the first one comes back.
    let folder = Folder::new();
    let only = Tailnet::On(vec![iphone(SECOND)]);
    let mut all = vec![several(2); 4];
    all.extend(vec![only; 4]);
    all.push(several(2));
    let world = at(Pretend::ready().there().sees(all));
    assert!(!world.run(&folder).await);
    assert_eq!(world.count(Line::OneLeft), 1);
    assert_eq!(world.count(Line::ManyIphones), 2);
    assert!(world.proofs.borrow().is_empty());
    assert!(!world.heard("Number 1, iphone-two.") && !world.heard("Number 3, "));

    // What other people's devices do is no reason to ask again.
    let folder = Folder::new();
    let someone = Iphone {
        is_own: false,
        ..iphone(third)
    };
    let with_theirs = Tailnet::On(
        [FIRST, SECOND]
            .map(iphone)
            .into_iter()
            .chain([someone])
            .collect(),
    );
    let all = (0..20).map(|n| {
        if n % 2 == 0 {
            several(2)
        } else {
            with_theirs.clone()
        }
    });
    let world = at(Pretend::ready().there().sees(all));
    assert!(!world.run(&folder).await);
    assert_eq!(world.count(Line::ManyIphones), 1);

    // Nobody can say it.
    let folder = Folder::new();
    let world = at(Pretend::new(several(2)));
    assert!(!world.run(&folder).await);
    assert_eq!(world.lines().last(), Some(&Line::ManyAlone));
    assert!(world.proofs.borrow().is_empty());
}

fn same_name() -> Tailnet {
    Tailnet::On(vec![
        Iphone {
            name: "same".into(),
            ..iphone(FIRST)
        },
        Iphone {
            name: "SAME".into(),
            ..iphone(SECOND)
        },
    ])
}

#[tokio::test(start_paused = true)]
async fn a_shared_name_needs_a_choice_even_with_the_flag() {
    for named in [Some("Same"), None] {
        let folder = Folder::new();
        let world = Pretend {
            named,
            ..Pretend::new(same_name())
        };
        assert!(!world.run(&folder).await);
        assert!(world.proofs.borrow().is_empty());
        assert_eq!((world.pairs.get(), world.looks.get()), (0, 0));
        assert!(Address::load(&folder.0).unwrap().is_none());
        for language in [Language::English, Language::Korean] {
            let line = world
                .said
                .borrow()
                .last()
                .unwrap()
                .told_in(language, "ohand");
            assert!(line.contains("ohand setup") && !line.contains("--iphone"));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_shared_name_asks_only_about_the_matches() {
    let folder = Folder::new();
    let Tailnet::On(mut all) = same_name() else {
        unreachable!()
    };
    let extra = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    all.push(Iphone {
        name: "other".into(),
        ..iphone(extra)
    });
    let world = Pretend {
        named: Some("same"),
        at: SECOND,
        ..Pretend::new(Tailnet::On(all)).there()
    };
    world.presses.replace([seconds(1); 2].into());
    world.types.replace(["3", "2"].into());
    assert!(world.run(&folder).await);
    assert_eq!(*world.proofs.borrow(), [SECOND]);
    assert_eq!(saved(&folder).host, SECOND);
    assert_eq!(world.count(Line::ManyIphones), 2);
    assert!(!world.heard("other,") && !world.heard("Number 3,"));
    for language in [Language::English, Language::Korean] {
        let labels: Vec<_> = world
            .said
            .borrow()
            .iter()
            .filter(|s| s.line == Line::OneIphone)
            .map(|s| s.told_in(language, "ohand"))
            .collect();
        assert_eq!(labels.len(), 4);
        for (line, host) in labels.iter().zip([FIRST, SECOND]) {
            let address = host.to_string();
            assert!(line.contains(if language == Language::English {
                "ending in"
            } else {
                "끝부분"
            }));
            assert!(line.contains(address.rsplit('.').next().unwrap()));
            assert!(!line.contains(&address));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_missing_name_does_not_read_out_an_address() {
    let missing = |host: IpAddr| Iphone {
        name: host.to_string(),
        ..iphone(host)
    };
    let IpAddr::V4(one) = FIRST else {
        unreachable!()
    };
    let other = IpAddr::V4((u32::from(one) + 256).into());
    let list = || Tailnet::On(vec![missing(FIRST), missing(other)]);
    let world = Pretend::new(list()).there();
    world.presses.replace([seconds(1)].into());
    world.types.replace(["1"].into());
    assert!(world.run(&Folder::new()).await);
    assert_eq!(*world.proofs.borrow(), [FIRST]);
    for language in [Language::English, Language::Korean] {
        let labels: Vec<_> = world
            .said
            .borrow()
            .iter()
            .filter(|s| s.line == Line::OneIphone)
            .map(|s| s.told_in(language, "ohand"))
            .collect();
        assert_eq!(labels.len(), 2);
        for (line, host) in labels.iter().zip([FIRST, other]) {
            let address = host.to_string();
            let tail = address.split('.').skip(2).collect::<Vec<_>>().join(".");
            assert!(line.contains(&tail) && !line.contains(&address));
            assert!(line.contains(if language == Language::English {
                "unnamed"
            } else {
                "이름 없음"
            }));
        }
    }
    for named in [None, Some("absent")] {
        let world = Pretend {
            named,
            ..Pretend::new(list())
        };
        assert!(!world.run(&Folder::new()).await);
        assert!(world.proofs.borrow().is_empty());
        assert!(world.heard("terminal"));
        for language in [Language::English, Language::Korean] {
            for words in world.said.borrow().iter() {
                let text = words.told_in(language, "ohand");
                for host in [FIRST, other] {
                    assert!(!text.contains(&host.to_string()));
                }
            }
        }
        assert_eq!(world.pairs.get(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn a_changed_choice_is_not_contacted() {
    let both = || Tailnet::On(vec![iphone(FIRST), iphone(SECOND)]);
    for now in [
        Tailnet::Off,
        Tailnet::Unknown,
        Tailnet::Unclear,
        Tailnet::On(vec![iphone(SECOND)]),
        Tailnet::On(vec![offline(FIRST)]),
        Tailnet::On(vec![Iphone {
            is_own: false,
            ..iphone(FIRST)
        }]),
        Tailnet::On(vec![Iphone {
            name: "changed".into(),
            ..iphone(FIRST)
        }]),
    ] {
        let folder = Folder::new();
        let world = Pretend::ready().there().sees([both(), now]);
        world.presses.replace([seconds(1)].into());
        world.types.replace(["1"].into());
        assert!(!world.run(&folder).await);
        assert!(world.proofs.borrow().is_empty());
        assert_eq!(world.looks.get(), 0);
        assert!(Address::load(&folder.0).unwrap().is_none());
        assert!(world.heard("confirm that choice"));
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_match_stops_an_automatic_choice() {
    for named in [None, Some("same")] {
        let Tailnet::On(mut only) = same_name() else {
            unreachable!()
        };
        only.pop();
        let world = Pretend {
            named,
            ..Pretend::ready().sees([Tailnet::On(only), same_name()])
        };
        assert!(!world.run(&Folder::new()).await);
        assert!(world.proofs.borrow().is_empty());
        assert_eq!(world.looks.get(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn a_chosen_number_survives_reordering_but_still_needs_proof() {
    for at in [FIRST, SECOND] {
        let folder = Folder::new();
        let world = Pretend {
            at,
            ..Pretend::ready().there().sees([
                Tailnet::On(vec![iphone(FIRST), iphone(SECOND)]),
                Tailnet::On(vec![iphone(SECOND), iphone(FIRST)]),
            ])
        };
        world.presses.replace([seconds(1)].into());
        world.types.replace(["2"].into());
        assert_eq!(world.run(&folder).await, at == SECOND);
        assert_eq!(*world.proofs.borrow(), [SECOND]);
        assert_eq!(Address::load(&folder.0).unwrap().is_some(), at == SECOND);
    }
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_shared_name_question_contacts_neither() {
    let world = Pretend {
        named: Some("same"),
        ..Pretend::new(same_name()).there()
    };
    let folder = Folder::new();
    assert!(
        timeout(
            seconds(6),
            setup::run(&folder.0, false, world.named, &world)
        )
        .await
        .is_err()
    );
    assert_eq!(world.count(Line::ManyIphones), 1);
    assert!(world.proofs.borrow().is_empty());
    assert!(Address::load(&folder.0).unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn a_saved_choice_is_not_changed_by_a_shared_name() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let world = Pretend {
        named: Some("same"),
        ..Pretend::new(same_name())
    };
    assert!(!world.run(&folder).await);
    assert_eq!(world.looks.get(), 0);
    assert_eq!(saved(&folder).host, FIRST);
    let world = Pretend::new(same_name());
    assert!(world.run(&folder).await);
    assert_eq!(world.looks.get(), 1);
}

fn shared(host: IpAddr) -> Iphone {
    Iphone {
        name: "same".into(),
        ..iphone(host)
    }
}

fn offset(host: IpAddr, by: u32) -> IpAddr {
    let IpAddr::V4(v) = host else { unreachable!() };
    IpAddr::V4((u32::from(v) + by).into())
}

fn returning() -> [Tailnet; 2] {
    let third = offset(SECOND, 1);
    [
        Tailnet::On(vec![offline(FIRST), iphone(SECOND), shared(third)]),
        Tailnet::On(vec![iphone(FIRST), iphone(SECOND), shared(third)]),
    ]
}

#[tokio::test(start_paused = true)]
async fn a_saved_iphone_returning_does_not_answer_the_question() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let before = files(&folder);
    let world = Pretend::ready().there().sees(returning());
    let waiting = timeout(seconds(12), world.run(&folder)).await;
    assert_eq!(world.looks.get(), 0);
    assert!(world.proofs.borrow().is_empty());
    assert_eq!(files(&folder), before);
    assert!(waiting.is_err());
    assert_eq!(world.count(Line::ManyIphones), 2);
    assert!(world.heard("Number 3, "));
}

#[tokio::test(start_paused = true)]
async fn a_returning_saved_iphone_can_be_chosen_or_declined() {
    for (answer, at) in [("1", SECOND), ("3", FIRST)] {
        let folder = Folder::new();
        save(&folder, FIRST);
        let (send, mut world) = Pretend::ready().there().sees(returning()).with_input();
        world.at = at;
        let mut run = std::pin::pin!(world.run(&folder));
        assert!(timeout(seconds(5), &mut run).await.is_err());
        assert!(world.proofs.borrow().is_empty() && world.looks.get() == 0);
        send.send(answer.into()).unwrap();
        assert!(run.await);
        assert_eq!(*world.proofs.borrow(), [at]);
        assert_eq!(world.looks.get(), 1);
        assert_eq!(saved(&folder).host, at);
    }
}

#[tokio::test(start_paused = true)]
async fn stopping_input_after_the_saved_iphone_returns_chooses_nothing() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let before = files(&folder);
    let (send, world) = Pretend::ready().there().sees(returning()).with_input();
    let mut run = std::pin::pin!(world.run(&folder));
    assert!(timeout(seconds(7), &mut run).await.is_err());
    drop(send);
    assert!(!run.await);
    assert_eq!(world.looks.get(), 0);
    assert!(world.proofs.borrow().is_empty());
    assert_eq!(files(&folder), before);
}

fn retry_with_the_same_name(stays: bool) -> Pretend {
    let one = Tailnet::On(vec![shared(FIRST)]);
    let next = if stays {
        same_name()
    } else {
        Tailnet::On(vec![shared(SECOND)])
    };
    Pretend {
        named: Some("same"),
        at: SECOND,
        ..Pretend::ready().there().sees([one.clone(), one, next])
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_proof_does_not_choose_a_new_match() {
    for stays in [true, false] {
        let folder = Folder::new();
        let (send, world) = retry_with_the_same_name(stays).with_input();
        let mut run = std::pin::pin!(world.run(&folder));
        let waiting = timeout(seconds(12), &mut run).await;
        assert_eq!(*world.proofs.borrow(), [FIRST]);
        assert_eq!(world.looks.get(), 0);
        assert!(Address::load(&folder.0).unwrap().is_none());
        assert!(waiting.is_err());
        assert_eq!(world.count(Line::OneLeft), 1);
        assert!(world.heard("address ending in"));
        send.send("1".into()).unwrap();
        assert!(run.await);
        assert_eq!(*world.proofs.borrow(), [FIRST, SECOND]);
        assert_eq!(saved(&folder).host, SECOND);
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_answer_after_cancellation_cannot_choose_a_new_match() {
    let folder = Folder::new();
    let (send, world) = retry_with_the_same_name(true).with_input();
    assert!(timeout(seconds(30), world.run(&folder)).await.is_err());
    let before = files(&folder);
    send.send("1".into()).unwrap();
    sleep(seconds(10)).await;
    assert_eq!(*world.proofs.borrow(), [FIRST]);
    assert_eq!(world.looks.get(), 0);
    assert!(Address::load(&folder.0).unwrap().is_none());
    assert_eq!(files(&folder), before);
}

#[tokio::test(start_paused = true)]
async fn a_timeout_does_not_transfer_a_name_to_another_iphone() {
    let folder = Folder::new();
    let mut world = retry_with_the_same_name(false);
    world.others = "timed out";
    assert!(timeout(seconds(15), world.run(&folder)).await.is_err());
    assert_eq!(*world.proofs.borrow(), [FIRST]);
    assert_eq!(world.looks.get(), 0);
    assert!(Address::load(&folder.0).unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn no_terminal_means_no_retry_on_another_match() {
    let folder = Folder::new();
    let world = retry_with_the_same_name(true);
    world.is_there.set(false);
    assert!(!world.run(&folder).await);
    assert_eq!(*world.proofs.borrow(), [FIRST]);
    assert_eq!(world.looks.get(), 0);
    assert!(Address::load(&folder.0).unwrap().is_none());
    let world = Pretend {
        named: Some("same"),
        ..Pretend::new(same_name())
    };
    assert!(!world.run(&folder).await);
    assert!(world.proofs.borrow().is_empty() && world.looks.get() == 0);
}

#[tokio::test(start_paused = true)]
async fn a_late_number_is_not_reused_for_a_renamed_candidate() {
    let folder = Folder::new();
    let renamed = Iphone {
        name: "changed".into(),
        ..iphone(FIRST)
    };
    let (send, world) = Pretend::ready()
        .there()
        .sees([
            Tailnet::On(vec![iphone(FIRST), iphone(SECOND)]),
            Tailnet::On(vec![iphone(SECOND), renamed]),
        ])
        .with_input();
    let mut run = std::pin::pin!(world.run(&folder));
    assert!(timeout(seconds(4), &mut run).await.is_err());
    send.send("1".into()).unwrap();
    assert!(timeout(seconds(4), &mut run).await.is_err());
    assert!(world.proofs.borrow().is_empty() && world.looks.get() == 0);
    assert!(world.heard("Number 3, changed."));
    send.send("3".into()).unwrap();
    assert!(run.await);
    assert_eq!(*world.proofs.borrow(), [FIRST]);
}

#[tokio::test(start_paused = true)]
async fn matching_names_and_address_endings_need_a_distinct_hint() {
    for (by, parts) in [(256, 2), (65536, 3)] {
        let other = offset(FIRST, by);
        let world = Pretend {
            named: Some("same"),
            at: other,
            ..Pretend::new(Tailnet::On(vec![shared(FIRST), shared(other)])).there()
        };
        world.presses.replace([seconds(1)].into());
        world.types.replace(["2"].into());
        assert!(world.run(&Folder::new()).await);
        assert_eq!(*world.proofs.borrow(), [other]);
        for language in [Language::English, Language::Korean] {
            let labels: Vec<_> = world
                .said
                .borrow()
                .iter()
                .filter(|s| s.line == Line::OneIphone)
                .map(|s| s.told_in(language, "ohand"))
                .collect();
            assert_eq!(labels.len(), 2);
            for (label, host) in labels.iter().zip([FIRST, other]) {
                let address = host.to_string();
                let hint = address
                    .split('.')
                    .skip(4 - parts)
                    .collect::<Vec<_>>()
                    .join(".");
                assert!(label.contains(&hint) && !label.contains(&address));
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn indistinguishable_choices_stop_without_proof() {
    let folder = Folder::new();
    let world = Pretend::new(Tailnet::On(vec![shared(FIRST), shared(FIRST)])).there();
    world.presses.replace([seconds(1)].into());
    world.types.replace(["1"].into());
    assert!(!world.run(&folder).await);
    assert!(world.proofs.borrow().is_empty() && world.looks.get() == 0);
    assert!(Address::load(&folder.0).unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn one_eligible_name_still_needs_no_number() {
    for terminal in [false, true] {
        let folder = Folder::new();
        let world = Pretend {
            named: Some("SAME"),
            ..Pretend::new(Tailnet::On(vec![
                shared(FIRST),
                Iphone {
                    is_own: false,
                    ..shared(SECOND)
                },
                Iphone {
                    online: false,
                    ..shared(offset(SECOND, 1))
                },
            ]))
        };
        world.is_there.set(terminal);
        assert!(world.run(&folder).await);
        assert_eq!(world.count(Line::OneIphone), 0);
        assert_eq!(*world.proofs.borrow(), [FIRST]);
        assert_eq!(world.looks.get(), 1);
        assert_eq!(saved(&folder).host, FIRST);
    }
}

#[tokio::test(start_paused = true)]
async fn a_remaining_namesake_keeps_its_hint_and_number() {
    let folder = Folder::new();
    let (send, mut world) = Pretend::ready()
        .there()
        .sees([same_name(), Tailnet::On(vec![shared(SECOND)])])
        .with_input();
    world.at = SECOND;
    let mut run = std::pin::pin!(world.run(&folder));
    assert!(timeout(seconds(6), &mut run).await.is_err());
    for lang in [Language::English, Language::Korean] {
        let labels: Vec<_> = world
            .said
            .borrow()
            .iter()
            .filter(|s| s.line == Line::OneIphone)
            .map(|s| s.told_in(lang, "ohand"))
            .collect();
        assert_eq!(labels.len(), 3);
        assert_eq!(labels[1].to_lowercase(), labels[2].to_lowercase());
        assert!(labels[2].contains(if lang == Language::English {
            "ending in"
        } else {
            "끝부분"
        }));
    }
    send.send("1".into()).unwrap();
    assert!(timeout(seconds(3), &mut run).await.is_err());
    assert!(world.proofs.borrow().is_empty() && world.looks.get() == 0);
    send.send("2".into()).unwrap();
    assert!(run.await);
    assert_eq!(*world.proofs.borrow(), [SECOND]);
}

#[tokio::test(start_paused = true)]
async fn an_unrelated_name_does_not_lengthen_the_hint() {
    let mut other = iphone(offset(FIRST, 256));
    other.name = "other".into();
    let world = Pretend::new(Tailnet::On(vec![shared(FIRST), shared(SECOND), other])).there();
    world.presses.replace([seconds(1)].into());
    world.types.replace(["1"].into());
    assert!(world.run(&Folder::new()).await);
    let address = FIRST.to_string();
    let last = address.rsplit('.').next().unwrap();
    assert!(world.heard(&format!("address ending in {last}.")));
}

#[tokio::test(start_paused = true)]
async fn a_name_that_cannot_be_distinguished_stops_setup() {
    let folder = Folder::new();
    let other = offset(FIRST, 1 << 24);
    let world = Pretend::new(Tailnet::On(vec![shared(FIRST), shared(other)])).there();
    world.presses.replace([seconds(1)].into());
    world.types.replace(["1"].into());
    assert!(!world.run(&folder).await);
    assert!(world.proofs.borrow().is_empty() && world.looks.get() == 0);
    assert!(world.heard("confirm that choice"));
    assert!(Address::load(&folder.0).unwrap().is_none());
}

fn restarting(back: Tailnet) -> Pretend {
    let both = Tailnet::On(vec![iphone(FIRST), iphone(SECOND)]);
    let away = Tailnet::On(vec![offline(FIRST), iphone(SECOND)]);
    let world = Pretend::ready()
        .there()
        .refuse("not_connected", "Developer Mode is off")
        .sees([both.clone(), both, away, back]);
    world.presses.replace([seconds(1)].into());
    world.types.replace(["1"].into());
    world
}

#[tokio::test(start_paused = true)]
async fn only_the_proven_and_saved_choice_resumes_after_restart() {
    for back in [
        vec![iphone(FIRST), iphone(SECOND)],
        vec![iphone(SECOND), iphone(FIRST)],
        vec![iphone(FIRST)],
    ] {
        let folder = Folder::new();
        let world = restarting(Tailnet::On(back));
        assert!(
            timeout(seconds(20), world.run(&folder))
                .await
                .unwrap_or(false)
        );
        assert_eq!(world.count(Line::ManyIphones), 1);
        assert_eq!(world.count(Line::OneLeft), 0);
        assert_eq!(world.count(Line::Restarting), 1);
        assert_eq!(world.count(Line::Back), 1);
        assert_eq!(*world.proofs.borrow(), [FIRST]);
        assert_eq!((world.pairs.get(), world.looks.get()), (1, 2));
        assert_eq!(saved(&folder).host, FIRST);
    }
}

#[tokio::test(start_paused = true)]
async fn a_restart_does_not_offer_another_iphone() {
    for back in [
        vec![offline(FIRST), iphone(SECOND)],
        vec![iphone(SECOND)],
        vec![Iphone {
            name: "changed".into(),
            ..iphone(FIRST)
        }],
        vec![Iphone {
            is_own: false,
            ..iphone(FIRST)
        }],
    ] {
        let folder = Folder::new();
        let world = restarting(Tailnet::On(back));
        assert!(timeout(seconds(20), world.run(&folder)).await.is_err());
        assert_eq!(world.count(Line::OneLeft), 0);
        assert_eq!(world.count(Line::Back), 0);
        assert_eq!(*world.proofs.borrow(), [FIRST]);
        assert_eq!(world.looks.get(), 1);
        assert_eq!(saved(&folder).host, FIRST);
    }
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_restart_keeps_the_saved_choice() {
    let folder = Folder::new();
    let (send, world) = restarting(Tailnet::On(vec![iphone(SECOND)])).with_input();
    let mut run = std::pin::pin!(world.run(&folder));
    assert!(timeout(seconds(2), &mut run).await.is_err());
    send.send("1".into()).unwrap();
    assert!(timeout(seconds(8), &mut run).await.is_err());
    let before = files(&folder);
    drop(send);
    assert!(!run.await);
    assert_eq!(world.looks.get(), 1);
    assert_eq!(*world.proofs.borrow(), [FIRST]);
    assert_eq!(saved(&folder).host, FIRST);
    assert_eq!(files(&folder), before);
}

#[tokio::test(start_paused = true)]
async fn a_different_saved_record_cannot_resume_the_choice() {
    let folder = Folder::new();
    let world = restarting(Tailnet::On(vec![iphone(FIRST), iphone(SECOND)]));
    let mut run = std::pin::pin!(world.run(&folder));
    assert!(timeout(seconds(3), &mut run).await.is_err());
    assert_eq!(world.looks.get(), 1);
    save(&folder, SECOND);
    let before = files(&folder);
    assert!(!timeout(seconds(15), run).await.unwrap());
    assert_eq!(world.looks.get(), 1);
    assert_eq!(*world.proofs.borrow(), [FIRST]);
    assert_eq!(files(&folder), before);
}

#[tokio::test(start_paused = true)]
async fn a_wrong_choice_after_return_can_be_corrected() {
    for correct in [false, true] {
        let folder = Folder::new();
        save(&folder, FIRST);
        let before = files(&folder);
        let (send, world) = Pretend::ready().there().sees(returning()).with_input();
        let mut run = std::pin::pin!(world.run(&folder));
        assert!(timeout(seconds(5), &mut run).await.is_err());
        assert!(world.proofs.borrow().is_empty() && world.looks.get() == 0);
        send.send("1".into()).unwrap();
        assert!(timeout(seconds(5), &mut run).await.is_err());
        assert_eq!(*world.proofs.borrow(), [SECOND]);
        assert_eq!(world.looks.get(), 0);
        assert_eq!(files(&folder), before);
        assert_eq!(world.count(Line::NotThatOne), 1);
        assert_eq!(world.count(Line::ManyIphones), 3);
        if correct {
            send.send("3".into()).unwrap();
            assert!(timeout(seconds(5), run).await.unwrap_or(false));
            assert_eq!(*world.proofs.borrow(), [SECOND, FIRST]);
            assert_eq!(world.looks.get(), 1);
        } else {
            drop(send);
            assert!(!run.await);
            assert_eq!(*world.proofs.borrow(), [SECOND]);
            assert_eq!(world.looks.get(), 0);
            assert_eq!(files(&folder), before);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_unsaved_choice_never_reaches_the_picture() {
    let folder = Folder::new();
    let mut world = restarting(Tailnet::On(vec![iphone(FIRST)]));
    world.block_save = Some(folder.0.join("iphone.json"));
    let result = timeout(seconds(15), setup::run(&folder.0, false, None, &world))
        .await
        .unwrap();
    assert!(matches!(result, Ok(None)));
    assert_eq!(*world.proofs.borrow(), [FIRST]);
    assert_eq!(world.looks.get(), 0);
    assert!(folder.0.join("iphone.json").is_dir());
}

#[tokio::test(start_paused = true)]
async fn unattended_alternatives_do_not_replace_a_saved_iphone() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let before = files(&folder);
    let world = Pretend::ready().sees(returning());
    assert!(!world.run(&folder).await);
    assert!(world.proofs.borrow().is_empty() && world.looks.get() == 0);
    assert_eq!(files(&folder), before);
}

/// Also without a terminal, and no other one is asked for its proof.
#[tokio::test(start_paused = true)]
async fn looks_only_at_the_iphone_that_was_named() {
    let both = || Tailnet::On(vec![iphone(FIRST), iphone(SECOND)]);
    for (named, proofs, last) in [
        ("iPhone-two", vec![SECOND], None),
        ("iphone-nine", vec![], Some(Line::NoSuchIphone)),
    ] {
        let folder = Folder::new();
        let world = Pretend {
            at: SECOND,
            named: Some(named),
            ..Pretend::new(both())
        };
        assert_eq!(world.run(&folder).await, last.is_none(), "{named}");
        assert_eq!(*world.proofs.borrow(), proofs);
        if let Some(last) = last {
            assert_eq!(world.lines().last(), Some(&last));
            assert!(world.heard("iphone-one, iphone-two."));
        }
    }
}

/// The saved one is not used in its place, also when nobody can tell its name.
#[tokio::test(start_paused = true)]
async fn another_name_than_that_of_the_saved_iphone_ends_it() {
    let both = || Tailnet::On(vec![iphone(FIRST), iphone(SECOND)]);
    for (tailnet, named, last) in [
        (both(), "iphone-two", Some(Line::OtherSaved)),
        (both(), "iphone-nine", Some(Line::OtherSaved)),
        (Tailnet::Unknown, "iphone-one", Some(Line::SavedUnnamed)),
        (both(), "IPHONE-one", None),
    ] {
        let folder = Folder::new();
        save(&folder, FIRST);
        let world = Pretend {
            named: Some(named),
            ..Pretend::new(tailnet).there()
        };
        assert_eq!(world.run(&folder).await, last.is_none(), "{named}");
        if last.is_some() {
            assert_eq!(world.lines().last().copied(), last);
            assert_eq!((world.looks.get(), world.proofs.borrow().len()), (0, 0));
        }
        assert_eq!(saved(&folder).host, FIRST);
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_address_needs_no_new_pairing() {
    let folder = Folder::new();
    save(&folder, SECOND);
    let world = Pretend::ready();
    assert!(world.run(&folder).await);
    let now = saved(&folder);
    assert_eq!((now.host, now.port, world.pairs.get()), (FIRST, 1, 0));
    assert!(now.pairing_file.ends_with("mine.plist"));
}

#[tokio::test(start_paused = true)]
async fn a_new_address_names_the_parts_that_are_off_limits_only_at_the_old_one() {
    let folder = Folder::new();
    save(&folder, SECOND);
    let area = Area {
        left: 0.1,
        top: 0.1,
        right: 0.2,
        bottom: 0.2,
        is_off_limits: true,
    };
    let app = "com.example.shop".into();
    let old = saved(&folder);
    Zones::change(&folder.0, |zones| {
        zones.add(&old, "buy", Zone { app, area })
    })
    .unwrap();
    let world = Pretend::ready();
    assert!(world.run(&folder).await);
    assert_eq!(saved(&folder).host, FIRST);
    assert_eq!(world.count(Line::ZonesLeftBehind), 1);
    assert!(world.heard("buy in com.example.shop"), "{:?}", world.said);
}

#[tokio::test]
async fn what_was_measured_goes_when_another_address_is_saved() {
    let folder = Folder::new();
    let times = folder.0.join("times.json");
    save(&folder, FIRST);
    fs::write(&times, "{}").unwrap();
    assert!(Pretend::ready().run(&folder).await);
    assert!(times.exists(), "it is the same iPhone");

    // It cannot be deleted, so the iPhone from before stays.
    save(&folder, SECOND);
    fs::remove_file(&times).unwrap();
    fs::create_dir(&times).unwrap();
    let world = Pretend::ready();
    assert!(!world.run(&folder).await);
    assert!(
        world.heard("times.json: it is a folder"),
        "{:?}",
        world.said
    );
    assert_eq!(saved(&folder).host, SECOND);

    fs::remove_dir(&times).unwrap();
    fs::write(&times, "{}").unwrap();
    assert!(world.run(&folder).await);
    assert_eq!(saved(&folder).host, FIRST);
    assert!(!times.exists());
}

/// The same iPhone can be in Tailscale twice, and the old one stays there as offline.
#[tokio::test(start_paused = true)]
async fn finds_the_saved_iphone_behind_an_offline_address() {
    let both = || Tailnet::On(vec![offline(SECOND), iphone(FIRST)]);
    let folder = Folder::new();
    save(&folder, SECOND);
    let world = Pretend::new(both());
    assert!(world.run(&folder).await);
    let now = saved(&folder);
    assert_eq!((now.host, now.port, world.pairs.get()), (FIRST, 1, 0));
    assert!(now.pairing_file.ends_with("mine.plist"));
    assert_eq!(*world.proofs.borrow(), [FIRST]);

    // Only another device of the owner is there, whatever it says.
    for others in [OTHER, "timed out", "connection refused"] {
        let folder = Folder::new();
        save(&folder, SECOND);
        let before = files(&folder);
        let world = Pretend {
            at: SECOND,
            others,
            ..Pretend::new(both())
        };
        assert!(!world.run(&folder).await);
        assert_eq!(world.count(Line::Offline), 1, "{:?}", world.said);
        assert_eq!((world.pairs.get(), files(&folder)), (0, before));
    }
}

#[tokio::test(start_paused = true)]
async fn a_damaged_file_does_not_keep_anyone_from_pairing_again() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let damaged = folder.0.join("iphone.json");
    fs::write(&damaged, b"{\"host\":").unwrap();
    // The next pairing must be newer, even if both writes fit in one clock tick.
    let file = fs::File::options().write(true).open(damaged);
    file.unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
    let world = Pretend::ready();
    assert!(!world.run(&folder).await);
    assert!(world.heard("damaged") && world.heard("--pair-again"));
    assert_eq!(world.pairs.get(), 0);

    // It ends before the iPhone was found, and goes on with the same pairing.
    let lost = Pretend {
        at: SECOND,
        others: "timed out",
        ..Pretend::ready()
    };
    assert!(!lost.run_with(&folder, true).await);
    assert!(lost.heard("without a proxy"), "{:?}", lost.said);
    // Only when somebody says that no proxy is needed.
    let before = files(&folder);
    assert!(!world.run(&folder).await);
    assert!(world.heard("I did not connect"), "{:?}", world.said);
    assert!(world.proofs.borrow().is_empty() && world.looks.get() == 0);
    assert_eq!(files(&folder), before);
    let world = world.there();
    world.presses.replace([seconds(1)].into());
    assert!(world.run(&folder).await);
    assert!(world.heard("If you need one"), "{:?}", world.said);
    assert_eq!((lost.pairs.get(), world.pairs.get()), (1, 0));
    assert_eq!(saved(&folder).host, FIRST);
    assert!(world.run(&folder).await);
    assert!(!world.heard("proxy"));
    assert_eq!(world.pairs.get(), 0);

    // Nobody can even read this one, so nothing is paired.
    let folder = Folder::new();
    fs::create_dir(folder.0.join("iphone.json")).unwrap();
    let world = Pretend::ready();
    assert!(setup::run(&folder.0, true, None, &world).await.is_err());
    assert_eq!(world.pairs.get(), 0);
}

#[tokio::test(start_paused = true)]
async fn says_that_a_server_is_in_the_way_before_the_code() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let before = files(&folder);
    let lock = fs::File::create(folder.0.join("serve.lock")).unwrap();
    lock.lock().unwrap();
    let world = Pretend::ready();
    assert!(!world.run_with(&folder, true).await);
    assert!(world.heard("Stop it first"), "{:?}", world.said);
    assert_eq!((world.pairs.get(), files(&folder)), (0, before));
    // Someone stops it meanwhile.
    let world = world.there();
    let stop = async {
        sleep(seconds(30)).await;
        assert_eq!(world.pairs.get(), 0);
        // Only closing it is not enough. A program that another test starts has our open
        // files for a moment, and with them the lock.
        lock.unlock().unwrap();
    };
    let (done, ()) = tokio::join!(world.run_with(&folder, true), stop);
    assert!(done && world.pairs.get() == 1);
}

#[tokio::test(start_paused = true)]
async fn an_unclear_reply_cannot_reconnect_a_saved_iphone() {
    for interactive in [false, true] {
        let folder = Folder::new();
        save(&folder, FIRST);
        let before = saved(&folder);
        let world = Pretend::new(Tailnet::Unclear);
        let world = if interactive { world.there() } else { world };
        assert!(!world.run(&folder).await);
        assert_eq!(world.pairs.get(), 0);
        assert_eq!(world.looks.get(), 0);
        assert!(world.proofs.borrow().is_empty());
        assert!(saved(&folder) == before);
    }
}

/// It was saved by hand, so it counts although it is someone else's.
#[tokio::test(start_paused = true)]
async fn a_saved_iphone_stays_the_one() {
    let folder = Folder::new();
    save(&folder, SECOND);
    let shared = Iphone {
        is_own: false,
        ..iphone(SECOND)
    };
    let world = Pretend::new(Tailnet::On(vec![iphone(FIRST), shared]));
    assert!(world.run(&folder).await);
    assert_eq!(saved(&folder).host, SECOND);
    assert!(world.proofs.borrow().is_empty());

    // Tailscale here cannot tell anything about these.
    let world = Pretend::new(Tailnet::Unknown);
    assert!(world.run(&folder).await);
    let proxied = saved(&folder).through(Some("127.0.0.1:1055".parse().unwrap()));
    proxied.save(&folder.0).unwrap();
    let world = Pretend::new(Tailnet::Off);
    assert!(world.run(&folder).await);
    assert!(saved(&folder) == proxied);
}

/// Without a Tailscale command, only the iPhone shows that Tailscale is on again.
#[tokio::test(start_paused = true)]
async fn goes_on_when_tailscale_is_on_again_but_has_no_command() {
    let folder = Folder::new();
    save(&folder, FIRST);
    let world = Pretend::new(Tailnet::Unknown)
        .there()
        .refuse("not_connected", "Tailscale is not running here");
    assert!(world.run(&folder).await);
    assert!(world.heard("Tailscale is off on this computer"));
    assert_eq!(world.looks.get(), 2);
}

#[tokio::test(start_paused = true)]
async fn nothing_that_goes_wrong_replaces_a_pairing() {
    for (code, message, words) in [
        ("locked", "the iPhone is locked", "Unlock it"),
        ("app_hidden", "hidden", "Developer Mode is off"),
        (
            "not_connected",
            "Developer Mode is off",
            "then Developer Mode, and turn it on",
        ),
        ("not_connected", "it refused the pairing", "--pair-again"),
        ("not_connected", OTHER, "--pair-again"),
        ("not_connected", "this pairing file is old", "--pair-again"),
        ("not_connected", "timed out", "Wake it"),
        ("not_connected", "connection refused", "Turn on Wi-Fi"),
        ("not_connected", "something new", "Something new."),
        ("taken_over", "the owner has control", "ohand give"),
    ] {
        let folder = Folder::new();
        save(&folder, FIRST);
        let before = files(&folder);
        let world = Pretend::ready().refuse(code, message);
        assert!(!world.run(&folder).await, "{message}");
        assert!(world.heard(words), "{message}: {:?}", world.said);
        assert!(!world.heard("try again"), "{message}: {:?}", world.said);
        assert_eq!(world.pairs.get(), 0, "{message}");
        assert_eq!(files(&folder), before, "{message}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_protected_app_in_front_is_no_failure() {
    for code in ["protected", "app_unclear", "app_switcher"] {
        let folder = Folder::new();
        save(&folder, FIRST);
        let world = Pretend::ready().refuse(code, "no");
        assert!(world.run(&folder).await, "{code}");
        assert!(world.heard("did not look at the screen"), "{code}");
    }
}

#[tokio::test(start_paused = true)]
async fn pairs_again_only_when_asked_and_into_a_new_file() {
    let (folder, world) = (Folder::new(), Pretend::ready());
    assert!(world.run(&folder).await);
    let first = saved(&folder).pairing_file;
    let content = fs::read(&first).unwrap();

    // It ends before the new one is saved, and then goes on with that one.
    let lost = Pretend {
        at: SECOND,
        others: "timed out",
        ..Pretend::ready()
    };
    assert!(!lost.run_with(&folder, true).await);
    assert_eq!(saved(&folder).pairing_file, first);
    let world = Pretend::ready();
    assert!(world.run(&folder).await);
    assert_eq!((lost.pairs.get(), world.pairs.get()), (1, 0));
    let second = saved(&folder).pairing_file;
    assert_ne!(second, first);
    assert_eq!(fs::read(&first).unwrap(), content);

    // Whoever goes back to the first one by hand keeps it.
    Address::new(FIRST, 1, &first)
        .unwrap()
        .save(&folder.0)
        .unwrap();
    assert!(world.run(&folder).await);
    assert_eq!(saved(&folder).pairing_file, first);
}

#[tokio::test(start_paused = true)]
async fn a_lost_pairing_file_is_said_and_not_replaced_in_silence() {
    let folder = Folder::new();
    save(&folder, FIRST);
    fs::remove_file(folder.0.join("mine.plist")).unwrap();
    let world = Pretend::ready();
    assert!(!world.run(&folder).await);
    assert!(world.heard("--pair-again"), "{:?}", world.said);
    assert_eq!(world.pairs.get(), 0);
    assert!(world.run_with(&folder, true).await);
    assert_eq!(world.pairs.get(), 1);
}

#[cfg(unix)]
mod program {
    use std::process::Output;

    use super::*;
    use common::{Fake, keep, ohand, program::write_program, text};
    use orchardhand::control::Front;

    /// Always prints something. Otherwise the program would ask the Tailscale of this
    /// computer.
    fn tailscale(folder: &Folder, says: &str) {
        let file = folder.0.join("bin").join("tailscale");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        write_program(&file, format!("#!/bin/sh\necho '{says}'\n"));
    }

    async fn setup(folder: &Folder, args: &[&str]) -> Output {
        assert!(folder.0.join("bin/tailscale").exists());
        let mut command = ohand(folder);
        let path = [folder.0.join("bin"), "/bin".into()];
        command
            .env("PATH", std::env::join_paths(path).unwrap())
            // Otherwise it speaks the language of this computer.
            .env("LC_ALL", "en_US.UTF-8")
            .stdin(std::process::Stdio::null())
            .arg("setup")
            .args(args);
        tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap()
    }

    const ON: &str = r#"{"BackendState":"Running","Self":{"UserID":1},"Peer":{"nodekey:SECRET":
        {"HostName":"SECRET","OS":"iOS","UserID":1,"Online":true,"TailscaleIPs":["100.64.0.0"]}}}"#;

    #[tokio::test(flavor = "multi_thread")]
    async fn looks_once_through_the_open_connection() {
        let (phone, folder) = (Fake::new(), Folder::new());
        let _keeping = keep(&folder, &phone, Duration::from_secs(600)).await;
        let before = files(&folder);
        tailscale(&folder, ON);
        for looks in 1..3 {
            let out = setup(&folder, &[]).await;
            let said = text(&out.stdout);
            assert!(out.status.success(), "{said}{}", text(&out.stderr));
            assert!(said.contains("Connected to your iPhone."), "{said}");
            assert!(!said.contains("SECRET") && !said.contains("100."), "{said}");
            assert_eq!(phone.at().captures, looks);
        }
        assert_eq!(files(&folder), before);
        assert!(phone.at().touches.is_empty() && phone.at().buttons.is_empty());

        phone.at().front = Front::Locked;
        let out = setup(&folder, &[]).await;
        assert_eq!(out.status.code(), Some(1));
        assert!(text(&out.stdout).contains("Unlock it"));
        folder.rules(true);
        let out = setup(&folder, &[]).await;
        assert_eq!(out.status.code(), Some(1));
        assert!(text(&out.stdout).contains("ohand give"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn speaks_the_language_of_the_computer() {
        let folder = Folder::new();
        tailscale(&folder, r#"{"BackendState":"Stopped"}"#);
        let path = std::env::join_paths([folder.0.join("bin"), "/bin".into()]).unwrap();
        let mut command = ohand(&folder);
        command.env("PATH", path).env("LC_ALL", "ko_KR.UTF-8");
        let out = command.arg("setup").output().unwrap();
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(1));
        assert!(said.contains("Tailscale이 꺼져 있습니다."), "{said}");
        assert!(!said.contains("Then run"), "{said}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ends_with_what_is_missing() {
        let folder = Folder::new();
        tailscale(&folder, r#"{"BackendState":"Stopped"}"#);
        let out = setup(&folder, &[]).await;
        assert_eq!(out.status.code(), Some(1));
        // By its path, because the program of the tests is not in PATH.
        let program = env!("CARGO_BIN_EXE_ohand").replace(&std::env::var("HOME").unwrap(), "~");
        let last = format!("Then run `{program} setup` again. It goes on from here.\n");
        assert!(text(&out.stdout).ends_with(&last), "{}", text(&out.stdout));
        for name in ["OHAND_PROXY", "OHAND_HOST", "OHAND_PAIRING_FILE"] {
            let mut elsewhere = ohand(&folder);
            let out = elsewhere.env(name, "127.0.0.1:1").arg("setup").output();
            let out = out.unwrap();
            assert_eq!(out.status.code(), Some(1));
            assert!(text(&out.stderr).contains(name));
        }
        for args in [["--host", "100.64.0.0"], ["--proxy", "127.0.0.1:1"]] {
            let out = setup(&folder, &args).await;
            assert_eq!(out.status.code(), Some(1));
            assert!(text(&out.stderr).contains("Leave out"), "{args:?}");
        }
    }
}
