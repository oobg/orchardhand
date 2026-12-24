//! `ohand setup`: looks at how things are and does only what is missing. It keeps
//! no list of finished steps, so it can end anywhere and be run again.
//!
//! It asks for nothing that it can notice by itself. While the owner does something, it
//! looks again and again and goes on when that is done. Without a terminal it says what
//! is missing and ends.

pub mod words;

use std::{
    cell::{Cell, RefCell},
    fs,
    future::pending,
    io::IsTerminal,
    net::IpAddr,
    path::{Path, PathBuf},
    pin::pin,
    time::Duration,
};

use tokio::{
    sync::{Mutex, mpsc},
    time::{Instant, sleep},
};

use super::{
    answer::{Answer, Request},
    cause::Cause,
    choose, keeper,
    rules::Rules,
    saved::{self, Address, write_new},
    way::{self, Tailnet},
};
use crate::{
    developer_mode,
    native::{self, Native, REMOTE_PAIRING_PORT},
    pair::{self, Event},
    phone::{Error, Result},
    serve::{handover, state::Store},
};
use words::{Language, Line, Words};

/// Between two looks at what this computer knows by itself. The iPhone hears nothing
/// of them.
const TICK: Duration = Duration::from_secs(2);
/// Before the iPhone itself is asked again. It doubles each time, so that an iPhone
/// that nobody picks up is left in peace.
const FIRST_PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(40);
/// Until the one reminder.
const REMIND: Duration = Duration::from_secs(2 * 60);
/// How long a pairing waits when nobody is there who could stop it.
const ALONE: Duration = Duration::from_secs(5 * 60);
/// What to say while no iPhone comes to pair, and how long after the line before.
const HINTS: [(Duration, Line); 3] = [
    (Duration::from_secs(60), Line::OtherWifi),
    (Duration::from_secs(30), Line::DeveloperModeFirst),
    (Duration::from_secs(90), Line::DeveloperModeMissing),
];

/// What setup needs from outside. The tests put a pretend iPhone in its place.
pub trait World {
    fn say(&self, words: &Words);
    /// Whether someone sits at a terminal. Otherwise setup never waits for them.
    fn is_there(&self) -> bool;
    /// Waits for Return. `false` when nobody can press it anymore.
    fn returned(&self) -> impl Future<Output = bool>;
    fn tailnet(&self) -> impl Future<Output = Tailnet>;
    /// The content of a new pairing file. Without `total` it only ends with one.
    fn pair(
        &self,
        total: Option<Duration>,
        tell: &dyn Fn(Event),
    ) -> impl Future<Output = Result<Vec<u8>>>;
    /// Asks the iPhone on the cable to show Developer Mode in its settings. `None` when
    /// there is none. `trust` is called when its owner has to allow that first.
    fn show_developer_mode(&self, trust: &dyn Fn()) -> impl Future<Output = Option<Result<()>>>;
    /// Whether the iPhone at this address is the one that was paired.
    fn prove(&self, address: &Address) -> impl Future<Output = Result<()>>;
    /// Looks at the screen once. `tell` hears what it waits for.
    fn look(&self, address: &Address, tell: &dyn Fn(Cause))
    -> impl Future<Output = Result<Answer>>;
    /// Whether the open connection says that the iPhone is locked. Without a connection
    /// it is `false`.
    fn is_locked(&self, address: &Address) -> impl Future<Output = bool>;
}

enum Stop {
    /// The owner can do this, and then it goes on.
    Todo(Words, Watch),
    /// The iPhone proved itself and then refused the pairing.
    Refused,
    /// Trying again would not help.
    End(Words),
}

/// What shows that the owner did it.
enum Watch {
    /// Something changed in Tailscale.
    Tailnet,
    /// Only the iPhone itself knows. With the address, the open connection is asked first.
    Iphone(Option<Address>),
    Control,
    Server,
}

type Step<T> = std::result::Result<T, Stop>;

impl From<Error> for Stop {
    fn from(e: Error) -> Self {
        Self::End(Words::with(Line::Failed, sentence(&e.to_string())))
    }
}

fn todo<T>(line: Line, watch: Watch) -> Step<T> {
    Err(Stop::Todo(line.into(), watch))
}

/// The iPhone that is ready now, or `None` when something is left to do. That was
/// said then. `again` makes a new pairing and leaves the old file alone.
pub async fn run(dir: &Path, again: bool, world: &impl World) -> Result<Option<Address>> {
    let _only_one = saved::lock(dir, "setup")?;
    let is_damaged = saved::is_damaged(dir)?;
    if is_damaged && again {
        world.say(&Line::ProxyUnknown.into());
    } else if is_damaged && unsaved_pairing(dir).is_some() {
        // Nobody asked for a new start this time, so they may still count on the proxy.
        world.say(&Line::NeedAProxy.into());
        if !world.is_there() || !world.returned().await {
            world.say(&Line::NotAnswered.into());
            return Ok(None);
        }
    }
    let flow = Flow {
        dir,
        world,
        is_damaged,
        again: Cell::new(again),
        is_renewed: Cell::new(false),
        now: RefCell::default(),
        told: RefCell::default(),
        restart: Cell::new(Restart::No),
        is_paired_one_away: Cell::new(false),
        tailnet: RefCell::default(),
        pause: Cell::new(FIRST_PAUSE),
    };
    flow.run().await
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Restart {
    No,
    /// The owner heard that the iPhone will restart.
    Asked,
    /// It left Tailscale after that.
    Gone,
}

struct Flow<'a, W> {
    dir: &'a Path,
    world: &'a W,
    is_damaged: bool,
    again: Cell<bool>,
    /// Setup made a new pairing by itself. It does so only once.
    is_renewed: Cell<bool>,
    /// What the owner should do now. Return says it again.
    now: RefCell<Vec<Words>>,
    /// Said already, and not to be said twice.
    told: RefCell<Vec<Line>>,
    restart: Cell<Restart>,
    /// Another iPhone was in Tailscale, but not the paired one.
    is_paired_one_away: Cell<bool>,
    /// What Tailscale said a moment ago.
    tailnet: RefCell<Option<Tailnet>>,
    pause: Cell<Duration>,
}

impl<W: World> Flow<'_, W> {
    async fn run(&self) -> Result<Option<Address>> {
        if self.world.is_there() && unsaved_pairing(self.dir).is_none() {
            // Whoever comes back knows it. A damaged file is said later.
            if !matches!(Address::load(self.dir), Ok(Some(_))) {
                self.once(Line::Hello);
            }
        }
        loop {
            let (what, watch) = match self.go_on().await {
                Ok(address) => return Ok(Some(address)),
                Err(Stop::Todo(what, watch)) => (what, watch),
                Err(Stop::Refused) if self.may_renew() => {
                    self.is_renewed.set(true);
                    self.again.set(true);
                    self.once(Line::PairNew);
                    continue;
                }
                Err(Stop::Refused) => {
                    self.world.say(&Line::PairingRefused.into());
                    return Ok(None);
                }
                Err(Stop::End(why)) => {
                    self.world.say(&why);
                    return Ok(None);
                }
            };
            if what.line == Line::DeveloperModeOff && self.restart.get() == Restart::No {
                self.restart.set(Restart::Asked);
            }
            self.ask(what);
            if !self.world.is_there() {
                self.world.say(&Line::RunAgain.into());
                return Ok(None);
            }
            self.once(Line::Noticing);
            if !self.notice(&watch).await {
                self.world.say(&Line::RunAgain.into());
                return Ok(None);
            }
        }
    }

    /// A proxy was the owner's own choice, and a new pairing would lose it.
    fn may_renew(&self) -> bool {
        let has_proxy =
            || matches!(Address::load(self.dir), Ok(Some(saved)) if saved.proxy.is_some());
        !self.is_renewed.get() && !has_proxy()
    }

    fn once(&self, line: Line) {
        if !self.told.borrow().contains(&line) {
            self.told.borrow_mut().push(line);
            self.world.say(&line.into());
        }
    }

    /// Says it, unless it was the last thing to do anyway.
    fn ask(&self, what: Words) {
        if *self.now.borrow() != [what.clone()] {
            self.world.say(&what);
            self.now.replace(vec![what]);
            self.pause.set(FIRST_PAUSE);
        }
    }

    fn repeat(&self) {
        self.now
            .borrow()
            .iter()
            .for_each(|words| self.world.say(words));
    }

    /// Return says again what to do, while this goes on.
    async fn during<T>(&self, work: impl Future<Output = T>) -> T {
        let mut work = pin!(work);
        let mut is_there = self.world.is_there();
        loop {
            tokio::select! {
                biased;
                done = &mut work => return done,
                pressed = self.world.returned(), if is_there => match pressed {
                    true => self.repeat(),
                    false => is_there = false,
                },
            }
        }
    }

    /// Waits until it is worth to go on. `false` when nobody is there anymore.
    async fn notice(&self, watch: &Watch) -> bool {
        let began = Instant::now();
        let mut next = began + self.pause.get();
        let before = self.tailnet.take();
        let mut is_reminded = false;
        loop {
            tokio::select! {
                biased;
                pressed = self.world.returned() => {
                    if !pressed {
                        return false;
                    }
                    self.repeat();
                    // They may have done it just now.
                    next = Instant::now();
                }
                () = sleep(TICK) => {}
            }
            match watch {
                Watch::Control if !is_taken(self.dir) => return true,
                Watch::Server => match Store::open(self.dir) {
                    Ok(store) if handover::is_served(&store) => {}
                    _ => return true,
                },
                Watch::Control => {}
                Watch::Tailnet | Watch::Iphone(_) => {
                    // An iPhone behind a proxy is not in there.
                    if let Some(before) = &before {
                        let now = self.world.tailnet().await;
                        // A busy computer may not answer in time.
                        if now != *before && now != Tailnet::Unknown {
                            self.tailnet.replace(Some(now));
                            return true;
                        }
                    }
                }
            }
            if let Watch::Iphone(address) = watch
                && Instant::now() >= next
            {
                let pause = self.pause.get();
                self.pause.set((pause * 2).min(LONGEST_PAUSE));
                next = Instant::now() + self.pause.get();
                match address {
                    Some(address) if self.world.is_locked(address).await => {}
                    _ => return true,
                }
            }
            if !is_reminded && began.elapsed() >= REMIND {
                is_reminded = true;
                self.remind();
            }
        }
    }

    /// Once, and only where another word helps.
    fn remind(&self) {
        let line = self.now.borrow().first().map(|words| words.line);
        match line {
            Some(Line::NoIphone | Line::Offline | Line::OtherIphone) => {
                self.once(Line::StillWaiting);
            }
            // Tailscale did not come back with it.
            Some(Line::Restarting) => self.ask(Line::Offline.into()),
            _ => {}
        }
    }

    async fn go_on(&self) -> Step<Address> {
        let dir = self.dir;
        let again = self.again.get();
        let unsaved = if again { None } else { unsaved_pairing(dir) };
        let saved = match unsaved {
            // It is newer, so the owner wanted that one.
            Some(_) => None,
            None if again => None,
            None => Address::load(dir)
                .map_err(|e| Stop::End(Words::with(Line::PairingFile, sentence(&e.to_string()))))?,
        };
        // Tailscale here knows nothing of what is behind a proxy.
        if let Some(address) = saved.as_ref().filter(|address| address.proxy.is_some()) {
            return self.look(address).await;
        }
        let fresh = self.tailnet.take();
        let tailnet = match fresh {
            Some(tailnet) => tailnet,
            None => self.world.tailnet().await,
        };
        self.tailnet.replace(Some(tailnet.clone()));
        let iphones = match (tailnet, &saved) {
            (Tailnet::On(iphones), _) => iphones,
            (Tailnet::Off, _) => return todo(Line::TailscaleOff, Watch::Tailnet),
            // It can still work, for example when only the command is missing.
            (Tailnet::Unknown, Some(address)) => return self.look(address).await,
            (Tailnet::Unknown, None) => return todo(Line::TailscaleMissing, Watch::Tailnet),
        };
        let at = saved.as_ref().map(|address| address.host);
        let known = iphones.iter().find(|iphone| Some(iphone.address) == at);
        if known.is_some_and(|iphone| iphone.online) {
            self.came_back();
            self.once(Line::AlreadyPaired);
            return self.look(saved.as_ref().expect("it has an address")).await;
        }
        // Not paired yet, or it may be back with a new address.
        let mut own = iphones.iter().filter(|iphone| iphone.is_own).peekable();
        if own.peek().is_none() {
            return todo(Line::NoIphone, Watch::Tailnet);
        }
        let online: Vec<IpAddr> = own.filter(|i| i.online).map(|i| i.address).collect();
        if online.is_empty() {
            return self.offline();
        }
        // Before anybody types a code for nothing.
        if handover::is_served(&Store::open(dir)?) {
            return match known {
                Some(_) => self.offline(),
                None => todo(Line::Served, Watch::Server),
            };
        }
        if known.is_some() && self.restart.get() == Restart::No {
            self.once(Line::NewAddress);
        }
        let (file, port) = match (unsaved, saved) {
            (Some(file), _) => {
                self.once(Line::AlreadyPaired);
                (file, REMOTE_PAIRING_PORT)
            }
            (None, Some(address)) => (address.pairing_file, address.port),
            (None, None) => {
                let file = self.pair().await?;
                self.again.set(false);
                (file, REMOTE_PAIRING_PORT)
            }
        };
        if known.is_none() {
            self.connecting();
        }
        let address = match self.during(self.find(&file, port, &online)).await? {
            Ok(address) => address,
            // What other devices answer does not matter then.
            Err(why) if known.is_some() && !why.as_deref().is_some_and(is_ours) => {
                return self.offline();
            }
            Err(Some(why)) => return Err(explain(&why, None)),
            Err(None) => {
                self.is_paired_one_away.set(true);
                return todo(Line::OtherIphone, Watch::Tailnet);
            }
        };
        // Only now it is sure which one it is.
        self.came_back();
        if self.is_paired_one_away.replace(false) {
            self.world.say(&Line::InTailscale.into());
        }
        choose(dir, &address).await?;
        self.look(&address).await
    }

    fn connecting(&self) {
        self.once(Line::Connecting);
        if self.now.borrow().is_empty() {
            self.now.replace(vec![Line::Connecting.into()]);
        }
    }

    fn offline(&self) -> Step<Address> {
        if self.restart.get() == Restart::No {
            return todo(Line::Offline, Watch::Tailnet);
        }
        self.restart.set(Restart::Gone);
        todo(Line::Restarting, Watch::Tailnet)
    }

    fn came_back(&self) {
        if self.restart.get() == Restart::Gone {
            self.restart.set(Restart::No);
            self.ask(Line::Back.into());
        }
    }

    async fn pair(&self) -> Step<PathBuf> {
        let is_there = self.world.is_there();
        let was_shown = Cell::new(false);
        let tell = |event: Event| match event {
            Event::Listening => {
                let how = [Line::SameWifi, Line::Choose].map(Words::from);
                how.iter().for_each(|words| self.world.say(words));
                self.now.replace(how.into());
            }
            Event::Code(code) => {
                // The commas make a screen reader rest after each digit.
                let digits = pair::spread(&code, ", ");
                let line = match was_shown.replace(true) {
                    true => Line::DigitsChanged,
                    false if is_there => Line::Digits,
                    false => Line::DigitsAlone,
                };
                self.world.say(&Words::with(line, &digits));
                self.now
                    .replace(vec![Words::with(Line::DigitsAgain, digits)]);
            }
            // The next digits say so.
            Event::Again => {}
            Event::WrongCode => self.ask(Line::WrongDigits.into()),
            Event::WrongCodes => self.ask(Line::ThreeWrong.into()),
            Event::TooOld => self.ask(Line::DigitsTooOld.into()),
            Event::Ended => self.ask(Line::Cancelled.into()),
            Event::NotStarted | Event::CannotStart(_) => self.ask(Line::NotStarted.into()),
        };
        let total = (!is_there).then_some(ALONE);
        let paired = tokio::select! {
            paired = self.during(self.world.pair(total, &tell)) => paired,
            () = self.give_hints(&was_shown) => unreachable!("never ends"),
        };
        // The digits are of no use anymore.
        self.now.take();
        let pairing = paired.map_err(|e| {
            let why = e.to_string();
            let what = match why.contains(pair::NOBODY) {
                true => Line::NobodyCame.into(),
                false => Words::with(Line::PairingFailed, sentence(&why)),
            };
            Stop::Todo(what, Watch::Iphone(None))
        })?;
        let file = numbered(self.dir, last_number(self.dir) + 1);
        write_new(&file, &pairing).map_err(|e| {
            let why = sentence(&e.kind().to_string());
            Stop::End(Words::with(Line::NotSaved, why))
        })?;
        self.world.say(&Line::Paired.into());
        // They know that now.
        self.told.borrow_mut().push(Line::AlreadyPaired);
        Ok(file)
    }

    /// While no iPhone came that got a code. Never ends.
    async fn give_hints(&self, was_shown: &Cell<bool>) {
        for (after, line) in HINTS {
            sleep(after).await;
            // Whoever got a code has found the way.
            if was_shown.get() {
                pending::<()>().await;
            }
            self.once(line);
        }
        let trust = || self.once(Line::Trust);
        while !was_shown.get() {
            match self.world.show_developer_mode(&trust).await {
                Some(Ok(())) => {
                    self.once(Line::Shown);
                    break;
                }
                Some(Err(_)) => {
                    self.once(Line::CableAgain);
                    sleep(FIRST_PAUSE).await;
                }
                None => sleep(TICK).await,
            }
        }
        pending().await
    }

    /// The one that proves to be the paired iPhone, or why there is none if anything but
    /// another device answered. Nothing is saved before that.
    async fn find(
        &self,
        file: &Path,
        port: u16,
        hosts: &[IpAddr],
    ) -> Result<std::result::Result<Address, Option<String>>> {
        let mut why = None;
        for host in hosts {
            let proxy = match self.is_damaged {
                // The owner was told.
                true => None,
                false => saved::proxy_for(self.dir, *host)?,
            };
            let address = Address::new(*host, port, file)?.through(proxy);
            match self.world.prove(&address).await.map_err(|e| e.to_string()) {
                Ok(()) => return Ok(Ok(address)),
                // Another one of the owner's devices, which says nothing about this one.
                Err(e) if Cause::of(&e) == Cause::OtherDevice => {}
                // Only the paired one says this, whatever the others say.
                Err(e) if is_ours(&e) => why = Some(e),
                Err(e) => why = why.or(Some(e)),
            }
        }
        Ok(Err(why))
    }

    async fn look(&self, address: &Address) -> Step<Address> {
        if is_taken(self.dir) {
            return todo(Line::Taken, Watch::Control);
        }
        if handover::is_served(&Store::open(self.dir)?) {
            self.world.say(&Line::AlreadyServed.into());
            return Ok(address.clone());
        }
        self.connecting();
        let tell = |cause| match cause {
            Cause::Preparing => self.once(Line::Preparing),
            Cause::Locked => self.ask(Line::Locked.into()),
            _ => {}
        };
        let answer = self.during(self.world.look(address, &tell)).await;
        let here = || Watch::Iphone(Some(address.clone()));
        let answer = answer.map_err(|e| explain(&e.to_string(), Some(address)))?;
        // There is a picture of the lock screen too.
        if answer.app.as_deref() == Some("locked") {
            return todo(Line::Locked, here());
        }
        let Some(why) = answer.reason else {
            self.world.say(&Line::Connected.into());
            return Ok(address.clone());
        };
        match why.code.as_str() {
            "locked" => todo(Line::Locked, here()),
            "app_hidden" => todo(Line::DeveloperModeOff, here()),
            "taken_over" => todo(Line::Taken, Watch::Control),
            // The iPhone answered, and what it shows is not for ohand.
            "protected" | "app_unclear" | "app_switcher" | "app_changed" => {
                self.world.say(&Line::ConnectedUnseen.into());
                Ok(address.clone())
            }
            _ => Err(explain(&why.message, Some(address))),
        }
    }
}

/// `ohand take` was used, and `ohand give` not yet.
fn is_taken(dir: &Path) -> bool {
    let rules = Rules::in_folder(dir.into());
    rules.permit().is_err_and(|why| why.code == "taken_over")
}

/// Only the paired iPhone gets far enough to say this.
fn is_ours(message: &str) -> bool {
    matches!(Cause::of(message), Cause::Locked | Cause::DeveloperMode) || is_refused(message)
}

/// Only these words are said after the iPhone has proved itself. Anyone on the way can
/// refuse before that, and then a new pairing would help them.
fn is_refused(message: &str) -> bool {
    message.contains("this pairing was refused")
}

fn explain(message: &str, address: Option<&Address>) -> Stop {
    let line = match Cause::of(message) {
        Cause::PairingRefused if is_refused(message) => return Stop::Refused,
        Cause::PairingRefused => return Stop::End(Line::PairingRefused.into()),
        Cause::PairingFile => {
            return Stop::End(Words::with(Line::PairingFile, sentence(message)));
        }
        Cause::OtherDevice => return Stop::End(Line::OtherDevice.into()),
        Cause::NoTailscale => return Stop::Todo(Line::TailscaleOff.into(), Watch::Tailnet),
        Cause::Locked => Line::Locked,
        Cause::DeveloperMode => Line::DeveloperModeOff,
        Cause::Refused => Line::NotOnWifi,
        Cause::NoAnswer | Cause::Lost | Cause::Offline | Cause::NotInTailnet => Line::NoAnswer,
        Cause::Preparing | Cause::Connecting => Line::Preparing,
        Cause::DeveloperImage => Line::NotReady,
        Cause::InUse => Line::InUse,
        Cause::Proxy => Line::Proxy,
        Cause::Tunnel => Line::Tunnel,
        Cause::NoCable | Cause::Unknown => Line::Unknown,
    };
    let words = match line {
        Line::Unknown => Words::with(line, sentence(message)),
        _ => line.into(),
    };
    Stop::Todo(words, Watch::Iphone(address.cloned()))
}

fn sentence(text: &str) -> String {
    let mut chars = text.trim().chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string());
    let text = first.unwrap_or_default() + chars.as_str();
    let ends = text.ends_with(['.', '?', '!']);
    text + if ends { "" } else { "." }
}

// --- The pairing files of setup, which are never written over ---

fn numbered(dir: &Path, number: u32) -> PathBuf {
    dir.join(format!("pairing-{number}.plist"))
}

fn last_number(dir: &Path) -> u32 {
    let files = fs::read_dir(dir).into_iter().flatten().flatten();
    let number = |name: &str| {
        let number = name.strip_prefix("pairing-")?.strip_suffix(".plist")?;
        number.parse().ok()
    };
    files
        .filter_map(|file| number(file.file_name().to_str()?))
        .max()
        .unwrap_or(0)
}

/// The last pairing, if setup ended before it could save the iPhone.
fn unsaved_pairing(dir: &Path) -> Option<PathBuf> {
    let changed = |file: &Path| fs::metadata(file).and_then(|about| about.modified()).ok();
    let last = numbered(dir, last_number(dir));
    let paired = changed(&last)?;
    let is_newer = changed(&Address::file(dir)).is_none_or(|saved| paired > saved);
    is_newer.then_some(last)
}

// --- The real iPhone ---

pub struct Real<'a> {
    dir: &'a Path,
    language: Language,
    /// How to call this program here.
    ohand: String,
    is_there: bool,
    /// Every line that someone types. Reading cannot be stopped, so it has one thread
    /// for all of setup, and no Return is lost between two questions.
    lines: Mutex<Option<mpsc::UnboundedReceiver<()>>>,
}

impl<'a> Real<'a> {
    pub fn new(dir: &'a Path) -> Self {
        Self {
            dir,
            language: Language::of_this_computer(),
            ohand: words::this_program(),
            is_there: std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
            lines: Mutex::default(),
        }
    }
}

fn read_lines() -> mpsc::UnboundedReceiver<()> {
    let (pressed, lines) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let read = || std::io::stdin().read_line(&mut String::new());
        while read().is_ok_and(|bytes| bytes > 0) && pressed.send(()).is_ok() {}
    });
    lines
}

impl World for Real<'_> {
    fn say(&self, words: &Words) {
        println!("{}", words.told_in(self.language, &self.ohand));
    }

    fn is_there(&self) -> bool {
        self.is_there
    }

    async fn returned(&self) -> bool {
        let mut lines = self.lines.lock().await;
        lines.get_or_insert_with(read_lines).recv().await.is_some()
    }

    async fn tailnet(&self) -> Tailnet {
        way::tailnet().await
    }

    async fn pair(&self, total: Option<Duration>, tell: &dyn Fn(Event)) -> Result<Vec<u8>> {
        Ok(pair::until_paired(total, tell).await?.to_bytes())
    }

    async fn show_developer_mode(&self, trust: &dyn Fn()) -> Option<Result<()>> {
        let iphone = native::usb_provider().await.ok()?;
        Some(developer_mode::show(&*iphone, developer_mode::PATIENCE, &|_| trust()).await)
    }

    async fn prove(&self, address: &Address) -> Result<()> {
        // It would keep trying the iPhone from before.
        keeper::stop(self.dir).await?;
        let claim = keeper::claim_to_look(self.dir);
        let _claim = claim
            .map_err(|e| Error::Invalid(format!("cannot claim the iPhone: {e}")))?
            .ok_or_else(|| Error::Invalid("another ohand uses the iPhone".into()))?;
        let file = &address.pairing_file;
        Native::over_network(address.host, address.port, file, address.proxy).await?;
        Ok(())
    }

    async fn look(&self, address: &Address, tell: &dyn Fn(Cause)) -> Result<Answer> {
        // The keeper wants something that threads can share.
        let (said, mut heard) = mpsc::unbounded_channel();
        let say = move |line: &str| {
            let _ = said.send(Cause::of(line));
        };
        let mut asked = pin!(keeper::ask(
            self.dir,
            address,
            &Request::Screen,
            &say,
            &|| {}
        ));
        loop {
            tokio::select! {
                Some(cause) = heard.recv() => tell(cause),
                answer = &mut asked => {
                    let mut answer = answer?;
                    answer.png = None;
                    return Ok(answer);
                }
            }
        }
    }

    async fn is_locked(&self, address: &Address) -> bool {
        let found = keeper::check(self.dir, address).await;
        matches!(found, Ok(Some(found)) if found.connected && found.locked == Some(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words come from another module, and a new pairing depends on them.
    #[test]
    fn only_an_iphone_that_proved_itself_can_ask_for_a_new_pairing() {
        let refused = Error::Invalid(crate::identity::FORGOTTEN.into()).to_string();
        assert!(matches!(explain(&refused, None), Stop::Refused));
        for other in [
            "it refused the pairing",
            "whatever answered refused the connection before it proved that it is your iPhone",
            "whatever answered is not the iPhone that was paired, so nothing was sent to it",
        ] {
            assert!(matches!(explain(other, None), Stop::End(_)), "{other}");
        }
    }
}
