//! `ohand setup`: looks at how things are and does only what is missing. It keeps
//! no list of finished steps, so it can end anywhere and be run again.
//!
//! It asks for nothing that it can notice by itself. While the owner does something, it
//! looks again and again and goes on when that is done. Without a terminal it says what
//! is missing and ends.

pub mod end;
pub mod telling;
pub mod words;

use std::{
    cell::{Cell, RefCell},
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    pin::pin,
    time::Duration,
};

use tokio::{
    sync::{Notify, mpsc},
    time::{Instant, sleep, sleep_until},
};

use super::{
    answer::{Answer, Request},
    cause::Cause,
    choose, keeper, listening, question,
    rules::Rules,
    saved::{self, Address, write_new},
    terminal::{Terminal, is_yes},
    versions,
    way::{self, Iphone, Tailnet},
};
use crate::{
    developer_mode,
    native::{self, Native, REMOTE_PAIRING_PORT},
    pair::{self, Event},
    phone::{Error, Result},
    serve::{
        handover,
        state::{SETTINGS, Store},
    },
};
use telling::Telling;
use words::{Line, Words};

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
/// What setup needs from outside. The tests put a pretend iPhone in its place.
pub trait World {
    fn say(&self, words: &Words);
    /// Whether someone sits at a terminal. Otherwise setup never waits for them.
    fn is_there(&self) -> bool;
    /// What somebody typed before Return. `None` when nobody can press it anymore.
    fn typed(&self) -> impl Future<Output = Option<String>>;
    /// Says this question. The answer is nothing that was typed before it.
    fn answer(&self, question: &Words) -> impl Future<Output = Option<String>>;
    fn tailnet(&self) -> impl Future<Output = Tailnet>;
    /// The content of a new pairing file. Without `total` it only ends with one.
    fn pair(
        &self,
        total: Option<Duration>,
        leave: &Notify,
        tell: &dyn Fn(Event),
    ) -> impl Future<Output = Result<Vec<u8>>>;
    /// Asks the iPhone on the cable to show Developer Mode in its settings. `None` when
    /// there is none. `trust` is called when its owner has to allow that first.
    fn show_developer_mode(&self, trust: &dyn Fn()) -> impl Future<Output = Option<Result<()>>>;
    /// Whether the iPhone at this address is the one that was paired.
    fn prove(&self, address: &Address) -> impl Future<Output = Result<()>>;
    /// Looks at the screen once. `tell` hears why that takes long.
    fn look(&self, address: &Address, tell: &dyn Fn(News)) -> impl Future<Output = Result<Answer>>;
    /// Whether the open connection says that the iPhone is locked. Without a connection
    /// it is `false`.
    fn is_locked(&self, address: &Address) -> impl Future<Output = bool>;
}

/// What a look at the iPhone tells while it takes long.
pub enum News {
    /// What it waits for.
    Waits(Cause),
    ThroughRelay,
}

enum Stop {
    /// The owner can do this, and then it goes on.
    Todo(Words, Watch),
    /// The iPhone proved itself and then refused the pairing.
    Refused,
    /// Trying again would not help.
    End(Words),
    /// Something changed, so everything is looked at again.
    Again,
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

/// The iPhone to go on with.
pub struct Ready {
    pub address: Address,
    /// It was paired just now.
    pub is_new: bool,
}

/// The iPhone that is ready now, or `None` when something is left to do. That was
/// said then.
///
/// With `again`, it makes a new pairing and leaves the old file alone. `iphone` is the name of the only one that it may
/// look at when it has to find the paired one, as Tailscale calls it.
pub async fn run(
    dir: &Path,
    again: bool,
    iphone: Option<&str>,
    world: &impl World,
) -> Result<Option<Ready>> {
    let _only_one = saved::lock(dir, "setup")?;
    let is_damaged = saved::is_damaged(dir)?;
    if is_damaged && again {
        world.say(&Line::ProxyUnknown.into());
    } else if is_damaged && unsaved_pairing(dir).is_some() {
        // Nobody asked for a new start this time, so they may still count on the proxy.
        if !world.is_there() {
            world.say(&Line::NeedAProxyAlone.into());
            return Ok(None);
        }
        world.say(&Line::NeedAProxy.into());
        if world.typed().await.is_none() {
            world.say(&Line::NotAnswered.into());
            return Ok(None);
        }
    }
    let flow = Flow {
        dir,
        world,
        is_damaged,
        again: Cell::new(again),
        is_new: Cell::new(false),
        is_first: Cell::new(false),
        is_renewed: Cell::new(false),
        now: RefCell::default(),
        told: RefCell::default(),
        restart: Cell::new(Restart::No),
        is_paired_one_away: Cell::new(false),
        others: RefCell::default(),
        tried: RefCell::default(),
        numbers: RefCell::default(),
        chosen: Cell::new(None),
        confirmed: RefCell::default(),
        wanted: iphone,
        tailnet: RefCell::default(),
        pause: Cell::new(FIRST_PAUSE),
    };
    Ok(flow.run().await?.map(|address| Ready {
        address,
        is_new: flow.is_new.get(),
    }))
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
    /// The newest pairing was made just now.
    is_new: Cell<bool>,
    /// And there was none before.
    is_first: Cell<bool>,
    /// Setup made a new pairing by itself. It does so only once.
    is_renewed: Cell<bool>,
    /// What the owner should do now. Return says it again.
    now: RefCell<Vec<Words>>,
    /// Said already, and not to be said twice.
    told: RefCell<Vec<Line>>,
    restart: Cell<Restart>,
    /// Another iPhone was in Tailscale, but not the paired one.
    is_paired_one_away: Cell<bool>,
    /// Iphones that are not the paired one. They are left alone.
    others: RefCell<Vec<IpAddr>>,
    /// Failed automatic attempts. A name cannot pass silently to another address.
    tried: RefCell<Vec<Iphone>>,
    /// Those that the owner was asked about, the first one as number 1. A number stays
    /// with its iPhone. Once there are any, none is used without an answer.
    numbers: RefCell<Vec<Iphone>>,
    /// Which one the owner says it is.
    chosen: Cell<Option<usize>>,
    /// Only after the numbered choice proved itself and was saved.
    confirmed: RefCell<Option<(Iphone, Address)>>,
    /// The name of the one that the owner named before.
    wanted: Option<&'a str>,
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
                self.ask_who_listens().await?;
                if versions::is_on(self.dir) {
                    self.once(Line::LooksForNew);
                }
            }
        }
        loop {
            let (what, watch) = match self.go_on().await {
                Ok(address) => return Ok(Some(address)),
                Err(Stop::Todo(what, watch)) => (what, watch),
                Err(Stop::Refused) if self.may_renew() => {
                    self.is_renewed.set(true);
                    self.again.set(true);
                    self.confirmed.take();
                    self.once(Line::PairNew);
                    continue;
                }
                Err(Stop::Refused) => {
                    self.world.say(&Line::PairingRefused.into());
                    return Ok(None);
                }
                Err(Stop::Again) => continue,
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

    /// Only once, and everything but a yes is a no.
    async fn ask_who_listens(&self) -> Result<()> {
        if listening::said(self.dir).is_some() {
            return Ok(());
        }
        // Whoever left did not say no.
        let Some(answer) = self.world.answer(&Line::AsksWhoListens.into()).await else {
            return Ok(());
        };
        let listens = is_yes(&answer);
        listening::save(self.dir, listens)?;
        if listens {
            self.world.say(&Line::Listens.into());
        }
        Ok(())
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
            .for_each(|words| self.world.say(&words.again()));
    }

    /// Return says again what to do, while this goes on.
    async fn during<T>(&self, work: impl Future<Output = T>) -> T {
        self.during_or(work, || false).await
    }

    /// The same, unless Return is good for something else, and `other` did that.
    async fn during_or<T>(&self, work: impl Future<Output = T>, other: impl Fn() -> bool) -> T {
        let mut work = pin!(work);
        let mut is_there = self.world.is_there();
        loop {
            tokio::select! {
                biased;
                done = &mut work => return done,
                typed = self.world.typed(), if is_there => match typed {
                    Some(_) if other() => {}
                    Some(_) => self.repeat(),
                    None => is_there = false,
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
                typed = self.world.typed() => {
                    let Some(typed) = typed else {
                        return false;
                    };
                    if typed.trim() == "0" && self.chosen.take().is_some() {
                        self.now.take();
                        return true;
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
        // A saved address cannot answer an outstanding question.
        let asked = !self.numbers.borrow().is_empty();
        // Tailscale here knows nothing of what is behind a proxy.
        if let Some(address) = saved.as_ref().filter(|address| address.proxy.is_some()) {
            if asked {
                return Err(Stop::End(Line::ChoicesChanged.into()));
            }
            self.unnamed()?;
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
            (Tailnet::Unclear, _) => {
                return Err(Stop::End(if asked || saved.is_some() {
                    Line::ChoicesChanged.into()
                } else {
                    Line::TailscaleMissing.into()
                }));
            }
            // It can still work, for example when only the command is missing.
            (Tailnet::Unknown, Some(address)) if !asked => {
                self.unnamed()?;
                return self.look(address).await;
            }
            (Tailnet::Unknown, _) => return todo(Line::TailscaleMissing, Watch::Tailnet),
        };
        // A restart can change the list but cannot answer a new question.
        let confirmed = self.confirmed.borrow().clone();
        if let Some((phone, address)) = confirmed {
            if saved.as_ref() != Some(&address) {
                return Err(Stop::End(Line::ChoicesChanged.into()));
            }
            if !iphones.contains(&phone)
                || iphones.iter().filter(|i| i.address == address.host).count() != 1
            {
                return self.offline();
            }
            self.came_back();
            return self.look(&address).await;
        }
        let at = saved.as_ref().map(|address| address.host);
        let known = iphones.iter().find(|iphone| Some(iphone.address) == at);
        if let Some(iphone) = known.filter(|iphone| !self.is_wanted(iphone)) {
            if unnamed(iphone) {
                return Err(Stop::End(Line::SavedUnnamed.into()));
            }
            return Err(Stop::End(Words::with(Line::OtherSaved, &iphone.name)));
        }
        if !asked && known.is_some_and(|iphone| iphone.online && !self.reused_name(iphone)) {
            if self.wanted.is_some()
                && own(&iphones)
                    .filter(|i| i.online && self.is_wanted(i))
                    .count()
                    > 1
            {
                return Err(Stop::End(Line::SavedAmbiguous.into()));
            }
            self.came_back();
            self.once(Line::AlreadyPaired);
            return self.look(saved.as_ref().expect("it has an address")).await;
        }
        // Not paired yet, or it may be back with a new address.
        let mut own = own(&iphones).peekable();
        if own.peek().is_none() {
            return todo(Line::NoIphone, Watch::Tailnet);
        }
        let online: Vec<_> = own.filter(|iphone| iphone.online).collect();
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
        if !online.iter().any(|iphone| self.is_wanted(iphone)) {
            return Err(Stop::End(if online.iter().any(|i| unnamed(i)) {
                Line::NoNamedMatch.into()
            } else {
                Words::with(Line::NoSuchIphone, names(&online))
            }));
        }
        // Do not start pairing if nobody can answer the question.
        if !self.world.is_there() && online.iter().filter(|i| self.is_wanted(i)).count() > 1 {
            return Err(alone(&online));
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
                self.is_new.set(true);
                self.others.take();
                self.tried.take();
                self.numbers.take();
                self.chosen.take();
                (file, REMOTE_PAIRING_PORT)
            }
        };
        if known.is_some() && self.restart.get() != Restart::No && online.len() > 1 {
            return self.offline();
        }
        let Some(selected) = self.which(&online).await? else {
            return self.not_there(known.is_some());
        };
        // The list may have changed while pairing or typing. Proof still follows.
        self.recheck(selected).await?;
        let host = selected.address;
        if known.is_none() {
            self.connecting();
        }
        let found = self.during(self.find(&file, port, host)).await?;
        if found.is_err() && self.chosen.get().is_none() && !self.tried.borrow().contains(selected)
        {
            self.tried.borrow_mut().push(selected.clone());
        }
        if let Err(None) = &found {
            self.others.borrow_mut().push(host);
        }
        let address = match found {
            Ok(address) => address,
            // What other devices answer does not matter then.
            Err(why)
                if self.chosen.get().is_none()
                    && known.is_some()
                    && !why.as_deref().is_some_and(is_ours) =>
            {
                return self.offline();
            }
            Err(Some(why)) => {
                // It may be asleep, or the wrong one.
                if self.chosen.get().is_some() && !is_ours(&why) {
                    self.once(Line::ChooseAnother);
                }
                return Err(explain(&why, None));
            }
            Err(None) => {
                if self.chosen.take().is_some() {
                    self.now.take();
                    self.world.say(&Line::NotThatOne.into());
                    return Err(Stop::Again);
                }
                // Somebody else may have paired, or it is an iPhone for later. Its file
                // stays the newest, so that the next setup looks for it again.
                if !self.is_new.get()
                    && let Some(before) = self.earlier_pairing(&file).await?
                {
                    self.once(Line::PairingFromBefore);
                    return self.look(&before).await;
                }
                return self.not_there(false);
            }
        };
        // Only now it is sure which one it is.
        self.came_back();
        if self.is_paired_one_away.replace(false) {
            self.world.say(&Line::InTailscale.into());
        }
        let chosen = choose(dir, &address).await?;
        if self.chosen.take().is_some() {
            self.confirmed
                .replace(Some((selected.clone(), address.clone())));
        }
        if !chosen.left_behind.is_empty() {
            let names = chosen.left_behind.join(", ") + ".";
            self.world.say(&Words::with(Line::ZonesLeftBehind, names));
        }
        // If that fails, Settings stays closed, as for everyone who was here before.
        if self.is_first.take()
            && self.world.is_there()
            && Store::open(dir)
                .and_then(|store| store.guide_from_the_start())
                .unwrap_or(false)
        {
            self.world
                .say(&Words::with(Line::SettingsFromTheStart, SETTINGS));
        }
        self.look(&address).await
    }

    /// Whether the owner named this one, or none.
    fn is_wanted(&self, iphone: &Iphone) -> bool {
        self.wanted
            .is_none_or(|wanted| iphone.name.eq_ignore_ascii_case(wanted))
    }

    /// Nobody can tell the name of the saved iPhone, so it may not be the one that the
    /// owner named.
    fn unnamed(&self) -> Step<()> {
        match self.wanted {
            Some(_) => Err(Stop::End(Line::SavedUnnamed.into())),
            None => Ok(()),
        }
    }

    /// None of those in Tailscale is the paired one.
    fn not_there(&self, is_known: bool) -> Step<Address> {
        if is_known {
            return self.offline();
        }
        self.is_paired_one_away.set(true);
        todo(Line::OtherIphone, Watch::Tailnet)
    }

    /// The one to connect to. The owner says which one if there are several, so that no
    /// other one hears of this. After that question nothing is done without an answer,
    /// also when only one is left. `None` when all of them are others.
    async fn which<'b>(&self, online: &[&'b Iphone]) -> Step<Option<&'b Iphone>> {
        let left = self.left(online);
        if left.is_empty() {
            return Ok(None);
        }
        if left.len() == 1 && self.automatic(left[0], online) {
            return Ok(Some(left[0]));
        }
        if let Some(number) = self.chosen.get() {
            if let Some(iphone) = self.numbered(number, &left) {
                return Ok(Some(iphone));
            }
            self.chosen.take();
        }
        if !self.world.is_there() {
            return Err(alone(&left));
        }
        let question = self.question(&left)?;
        // Only what is new to the owner is said without a Return.
        if *self.now.borrow() != question {
            self.now.replace(question.clone());
            self.repeat();
        }
        let mut before = self.tailnet.borrow().clone();
        let mut next = Instant::now() + TICK;
        let answer = async {
            loop {
                tokio::select! {
                    biased;
                    typed = self.world.typed() => {
                        let Some(typed) = typed else {
                            return Err(alone(&left));
                        };
                        let number = typed.trim().parse::<usize>().ok();
                        if let Some(number) = number
                            && let Some(iphone) = self.numbered(number, &left)
                        {
                            self.now.take();
                            self.chosen.set(Some(number));
                            return Ok(Some(iphone));
                        }
                        self.repeat();
                    }
                    () = sleep_until(next) => {
                        next += TICK;
                        let now = self.world.tailnet().await;
                        if Some(&now) == before.as_ref() || now == Tailnet::Unknown {
                            continue;
                        }
                        let is_same = match &now {
                            Tailnet::On(all) => {
                                let online: Vec<_> = own(all).filter(|i| i.online).collect();
                                self.question(&self.left(&online))? == question
                            }
                            _ => false,
                        };
                        self.tailnet.replace(Some(now.clone()));
                        if !is_same {
                            return Err(Stop::Again);
                        }
                        before = Some(now);
                    }
                }
            }
        };
        question::waiting(self.dir, answer).await
    }

    fn reused_name(&self, iphone: &Iphone) -> bool {
        self.tried
            .borrow()
            .iter()
            .any(|i| i.address != iphone.address && same_name(i, iphone))
    }

    fn automatic(&self, iphone: &Iphone, online: &[&Iphone]) -> bool {
        self.numbers.borrow().is_empty()
            && !self.reused_name(iphone)
            && online.iter().filter(|i| same_name(i, iphone)).count() == 1
    }

    async fn recheck(&self, selected: &Iphone) -> Step<()> {
        if let Tailnet::On(all) = self.world.tailnet().await {
            let online: Vec<_> = own(&all).filter(|i| i.online).collect();
            let left = self.left(&online);
            if left.contains(&selected)
                && (self.chosen.get().is_some()
                    || left.len() == 1 && self.automatic(selected, &online))
                && all.iter().filter(|i| i.address == selected.address).count() == 1
            {
                return Ok(());
            }
        }
        Err(Stop::End(Line::ChoicesChanged.into()))
    }

    fn numbered<'b>(&self, number: usize, left: &[&'b Iphone]) -> Option<&'b Iphone> {
        let numbers = self.numbers.borrow();
        let chosen = numbers.get(number.checked_sub(1)?)?;
        left.iter().copied().find(|i| same_choice(i, chosen))
    }

    /// Those that did not prove to be others.
    fn left<'b>(&self, online: &[&'b Iphone]) -> Vec<&'b Iphone> {
        let others = self.others.borrow();
        let left = online
            .iter()
            .filter(|i| self.is_wanted(i) && !others.contains(&i.address));
        left.copied().collect()
    }

    /// Which one of these it is, by number.
    fn question(&self, left: &[&Iphone]) -> Step<Vec<Words>> {
        let mut numbers = self.numbers.borrow_mut();
        let mut all: Vec<_> = left
            .iter()
            .map(|iphone| {
                let known = numbers.iter().position(|known| same_choice(known, iphone));
                let at = known.unwrap_or_else(|| {
                    numbers.push((*iphone).clone());
                    numbers.len() - 1
                });
                (at + 1, *iphone)
            })
            .collect();
        all.sort_unstable_by_key(|(number, _)| *number);
        let first = match all.len() {
            1 => Line::OneLeft,
            _ => Line::ManyIphones,
        };
        let tried = self.tried.borrow();
        let mut question = vec![first.into()];
        for (n, iphone) in all {
            if left.iter().filter(|i| i.address == iphone.address).count() > 1 {
                return Err(Stop::End(Line::ChoicesChanged.into()));
            }
            // Keep the hint when a namesake disappears or failed to prove itself.
            let others: Vec<_> = numbers
                .iter()
                .chain(tried.iter())
                .filter(|i| i.address != iphone.address && same_name(i, iphone))
                .collect();
            let words = if unnamed(iphone) || !others.is_empty() {
                let end = ending(iphone, &others)
                    .ok_or_else(|| Stop::End(Line::ChoicesChanged.into()))?;
                let name = (!unnamed(iphone)).then_some(iphone.name.as_str());
                Words::choice(n, name, &end)
            } else {
                Words::with(Line::OneIphone, format!("{n}, {}", iphone.name))
            };
            question.push(words);
        }
        Ok(question)
    }

    /// The saved iPhone, if its own pairing proves that it is there.
    async fn earlier_pairing(&self, newest: &Path) -> Step<Option<Address>> {
        let Ok(Some(saved)) = Address::load(self.dir) else {
            return Ok(None);
        };
        let is_named = || match &*self.tailnet.borrow() {
            Some(Tailnet::On(all)) => all
                .iter()
                .any(|iphone| iphone.address == saved.host && self.is_wanted(iphone)),
            _ => false,
        };
        let is_wanted = self.wanted.is_none() || is_named();
        if saved.proxy.is_some() || saved.pairing_file == newest || !is_wanted {
            return Ok(None);
        }
        let is_there = self.during(self.world.prove(&saved)).await.is_ok();
        Ok(is_there.then_some(saved))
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
        loop {
            if let Some(file) = self.pair_once().await? {
                return Ok(file);
            }
            // It may be a whole night until then.
            if !self.world.is_there() {
                return Err(Stop::End(Line::ManyWrongAlone.into()));
            }
            self.world.say(&Line::ManyWrong.into());
            if self.world.typed().await.is_none() {
                return Err(Stop::End(Line::NotAnswered.into()));
            }
        }
    }

    /// `None` when the digits were wrong too often.
    async fn pair_once(&self) -> Step<Option<PathBuf>> {
        let is_there = self.world.is_there();
        let has_pairings = has_pairings(self.dir);
        let say = |words: &Words| self.world.say(words);
        let telling = Telling::new(&say, &self.now, is_there, has_pairings);
        let tell = |event| telling.tell(event);
        let total = (!is_there).then_some(ALONE);
        let once = |line| self.once(line);
        let show = async |trust: &dyn Fn()| self.world.show_developer_mode(trust).await;
        let pairing = self.world.pair(total, &telling.leave, &tell);
        let paired = tokio::select! {
            paired = self.during_or(pairing, || {
                let was_there = telling.let_go();
                if !was_there {
                    telling.help(&once);
                }
                was_there
            }) => paired,
            () = telling.give_hints(&once, show) => unreachable!("never ends"),
        };
        // The digits are of no use anymore.
        self.now.take();
        if let Err(e) = &paired
            && e.to_string().contains(pair::TOO_MANY)
        {
            return Ok(None);
        }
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
        self.is_first.set(!has_pairings);
        // Whoever guessed them cannot do anything with it, but setup would look for
        // their iPhone from now on.
        self.world.say(&Line::NotTyped.into());
        // They know that now.
        self.told.borrow_mut().push(Line::AlreadyPaired);
        Ok(Some(file))
    }

    /// The iPhone there if it proves to be the paired one, or why not if anything but
    /// another device answered. Nothing is saved before that.
    async fn find(
        &self,
        file: &Path,
        port: u16,
        host: IpAddr,
    ) -> Result<std::result::Result<Address, Option<String>>> {
        let proxy = match self.is_damaged {
            // The owner was told.
            true => None,
            false => saved::proxy_for(self.dir, host)?,
        };
        let address = Address::new(host, port, file)?.through(proxy);
        let proved = self.world.prove(&address).await.map_err(|e| e.to_string());
        Ok(match proved {
            Ok(()) => Ok(address),
            // Another one of the owner's devices, which says nothing about this one.
            Err(e) if Cause::of(&e) == Cause::OtherDevice => Err(None),
            Err(e) => Err(Some(e)),
        })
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
        let tell = |news| match news {
            News::Waits(Cause::Preparing) => self.once(Line::Preparing),
            News::Waits(Cause::Locked) => self.ask(Line::Locked.into()),
            News::Waits(_) => {}
            News::ThroughRelay => self.once(Line::ThroughRelay),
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
            "protected" | "app_unclear" | "ios_asks" | "app_switcher" | "app_changed" => {
                self.world.say(&Line::ConnectedUnseen.into());
                Ok(address.clone())
            }
            _ => Err(explain(&why.message, Some(address))),
        }
    }
}

fn names(online: &[&Iphone]) -> String {
    let names: Vec<_> = online.iter().map(|i| i.name.as_str()).collect();
    names.join(", ") + "."
}

// An absent name is represented by the address in the Tailscale list.
pub(super) fn unnamed(iphone: &Iphone) -> bool {
    iphone.name.is_empty() || iphone.name.parse::<IpAddr>().is_ok()
}

// Only the numbering ignores case. The final check compares the entire row.
fn same_choice(a: &Iphone, b: &Iphone) -> bool {
    a.address == b.address && a.name.eq_ignore_ascii_case(&b.name)
}

fn same_name(a: &Iphone, b: &Iphone) -> bool {
    a.name.eq_ignore_ascii_case(&b.name) || unnamed(a) && unnamed(b)
}

fn unclear(iphone: &Iphone, all: &[&Iphone]) -> bool {
    unnamed(iphone)
        || all
            .iter()
            .filter(|i| i.name.eq_ignore_ascii_case(&iphone.name))
            .count()
            > 1
}

fn alone(online: &[&Iphone]) -> Stop {
    Stop::End(if online.iter().any(|i| unclear(i, online)) {
        Line::NeedChoice.into()
    } else {
        Words::with(Line::ManyAlone, names(online))
    })
}

// Use only enough of the IPv4 address to tell these choices apart.
fn ending(iphone: &Iphone, others: &[&Iphone]) -> Option<String> {
    let address = iphone.address.to_string();
    for (at, _) in address.rmatch_indices('.') {
        if !others
            .iter()
            .any(|i| i.address.to_string().ends_with(&address[at..]))
        {
            return Some(address[at + 1..].to_owned());
        }
    }
    None
}

fn own(iphones: &[Iphone]) -> impl Iterator<Item = &Iphone> {
    iphones.iter().filter(|iphone| iphone.is_own)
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
        // The iPhone is tried again, because without a Tailscale command nothing else tells
        // that it is on.
        Cause::NoTailscale => Line::TailscaleOff,
        Cause::Locked => Line::Locked,
        Cause::DeveloperMode => Line::DeveloperModeOff,
        Cause::Refused => Line::NotOnWifi,
        Cause::NoAnswer | Cause::Lost | Cause::Offline | Cause::NotInTailnet => Line::NoAnswer,
        Cause::Preparing | Cause::Connecting => Line::Preparing,
        Cause::DeveloperImage => Line::NotReady,
        Cause::InUse | Cause::OtherOhand => Line::InUse,
        Cause::Proxy => Line::Proxy,
        Cause::Tunnel => Line::Tunnel,
        // Setup asks for no apps, and it does not look at what is in front.
        Cause::AppsSilent
        | Cause::NoCable
        | Cause::NoNetwork
        | Cause::NoInternet
        | Cause::AsksLocation
        | Cause::Asks
        | Cause::Unknown => Line::Unknown,
    };
    let words = match line {
        Line::Unknown => Words::with(line, sentence(message)),
        _ => line.into(),
    };
    Stop::Todo(words, Watch::Iphone(address.cloned()))
}

/// For what is only known as a part of an error.
pub(crate) fn sentence(text: &str) -> String {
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

/// Whether an iPhone may list this computer from before.
pub(super) fn has_pairings(dir: &Path) -> bool {
    last_number(dir) > 0 || Address::file(dir).exists()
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
    terminal: &'a Terminal,
}

impl<'a> Real<'a> {
    pub fn new(dir: &'a Path, terminal: &'a Terminal) -> Self {
        Self { dir, terminal }
    }
}

impl World for Real<'_> {
    fn say(&self, words: &Words) {
        self.terminal.say(words);
    }

    fn is_there(&self) -> bool {
        self.terminal.is_there()
    }

    async fn typed(&self) -> Option<String> {
        self.terminal.line().await
    }

    async fn answer(&self, question: &Words) -> Option<String> {
        self.terminal.forget_lines().await;
        self.terminal.say(question);
        question::waiting(self.dir, self.terminal.line()).await
    }

    async fn tailnet(&self) -> Tailnet {
        way::tailnet().await
    }

    async fn pair(
        &self,
        total: Option<Duration>,
        leave: &Notify,
        tell: &dyn Fn(Event),
    ) -> Result<Vec<u8>> {
        Ok(pair::until_paired(total, leave, tell).await?.to_bytes())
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

    async fn look(&self, address: &Address, tell: &dyn Fn(News)) -> Result<Answer> {
        // The keeper wants something that threads can share.
        let (said, mut heard) = mpsc::unbounded_channel();
        let say = move |line: &str| {
            let _ = said.send(match line {
                way::THROUGH_RELAY => News::ThroughRelay,
                line => News::Waits(Cause::of(line)),
            });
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
                // A relay tip already claimed for this session must reach the terminal.
                biased;
                Some(news) = heard.recv() => tell(news),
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
