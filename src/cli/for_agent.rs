//! `ohand pair --for-agent`: the owner's part, at a computer near the iPhone, when an
//! agent on another computer gets a pairing of its own. See [`near`](crate::pair::near).

use std::{
    cell::{Cell, RefCell},
    net::IpAddr,
    path::Path,
    pin::pin,
    time::Duration,
};

use tokio::{
    sync::Notify,
    time::{sleep, timeout},
};

use super::{
    setup::{
        telling::Telling,
        words::{Line, Words},
    },
    terminal::Terminal,
    way::{self, Iphone, Tailnet},
};
use crate::{
    developer_mode,
    ending::asked_to_end,
    native,
    pair::{
        Event,
        near::{Near, Tried, Why},
    },
    phone::{Error, Result},
    serve::welcome,
};

/// So that rules for the network can name it. Next to that of `ohand serve`.
pub const PORT: u16 = 7718;
/// Between two looks at Tailscale on this computer.
const TICK: Duration = Duration::from_secs(2);

/// What this needs from outside. The tests put a pretend one in its place.
pub trait World {
    fn say(&self, words: &Words);
    /// As it is, because the owner has to copy it.
    fn show(&self, text: &str);
    fn copy(&self, text: &str) -> bool;
    fn is_there(&self) -> bool;
    /// What somebody typed before Return. `None` when nobody can press it anymore.
    fn typed(&self) -> impl Future<Output = Option<String>>;
    fn tailnet(&self) -> impl Future<Output = Tailnet>;
    /// Whether the iPhone may list this computer from before.
    fn has_pairings(&self) -> bool;
    /// See [`Near::run`]. `ready` hears the text for the agent, and `stands` how it stands
    /// with the iPhone, whenever that changes.
    fn pass_on(
        &self,
        iphone: IpAddr,
        ready: &dyn Fn(&str),
        allows: impl AsyncFnOnce(u8) -> bool,
        tell: &dyn Fn(Event),
        leave: &Notify,
        stands: &dyn Fn(Stand),
    ) -> impl Future<Output = Result<Ended>>;
    fn show_developer_mode(&self, trust: &dyn Fn()) -> impl Future<Output = Option<Result<()>>>;
}

/// `None` inside when the agent did not say what it could do.
pub type Ended = std::result::Result<Option<Tried>, Why>;

/// How it stands with the iPhone, for whoever ends this in the middle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stand {
    #[default]
    NotPaired,
    /// An iPhone got an answer. The last one may have arrived although nobody here heard of
    /// it.
    MaybePaired,
    Paired,
}

/// Whether the agent reached the iPhone by itself. What happened was said.
pub async fn run(world: &impl World, wanted: Option<&str>, stand: &Cell<Stand>) -> Result<bool> {
    if !world.is_there() {
        return Err(Error::Invalid(
            "the owner has to answer, so run `ohand pair --for-agent` in a terminal".into(),
        ));
    }
    let Some(iphone) = find(world, wanted).await else {
        return Ok(false);
    };
    let start = [
        Line::ForAgent,
        Line::OnlyMistakes,
        Line::HowToStop,
        Line::ReadyForAgent,
    ];
    start.into_iter().for_each(|line| world.say(&line.into()));
    if world.typed().await.is_none() {
        return Ok(false);
    }
    let ended = help(world, iphone, stand).await;
    let line = match ended {
        Err(why) => {
            world.say(&Words::because(Line::NotForAgent, why));
            world.say(&again(stand.get()).into());
            return Ok(false);
        }
        Ok(Err(why)) => {
            world.say(&reason(why).into());
            // What this computer saw counts, not what the agent says.
            again(stand.get())
        }
        Ok(Ok(tried)) => match tried {
            Some(Tried::Connected) => Line::AgentReached,
            Some(Tried::NotConnected) => Line::AgentNotYet,
            Some(Tried::NotSaved) => Line::AgentLostIt,
            None => Line::AgentSilent,
        },
    };
    world.say(&line.into());
    Ok(line == Line::AgentReached)
}

/// The same until Ctrl-C, or whatever else ends this command.
pub async fn until_ended(world: &Real<'_>, wanted: Option<&str>) -> Result<bool> {
    let stand = Cell::default();
    tokio::select! {
        biased;
        () = asked_to_end() => {
            if stand.get() != Stand::Paired {
                world.say(&Line::ForAgentStopped.into());
            }
            world.say(&again(stand.get()).into());
            Ok(false)
        }
        done = Box::pin(run(world, wanted, &stand)) => done,
    }
}

fn again(stand: Stand) -> Line {
    match stand {
        Stand::NotPaired => Line::ForAgentAgain,
        Stand::MaybePaired => Line::MaybePaired,
        Stand::Paired => Line::AgentSilent,
    }
}

fn reason(why: Why) -> Line {
    match why {
        Why::OtherVersion => Line::AgentOtherVersion,
        Why::UsedTwice => Line::TextUsedTwice,
        Why::NotAnnounced => Line::NotInList,
        Why::TooManyWrong => Line::TooManyForAgent,
        Why::TimeOver | Why::Nobody => Line::TenMinutesOver,
        // Only a wrong number does that.
        Why::Refused => Line::OtherNumber,
        Why::NotInvited | Why::Other => Line::AgentLeft,
    }
}

/// The one iPhone that the agent hears of. Waits until there is one, and says what is
/// missing.
async fn find(world: &impl World, wanted: Option<&str>) -> Option<IpAddr> {
    let mut now = None;
    loop {
        let missing = match world.tailnet().await {
            Tailnet::Unclear => {
                world.say(&Line::ChoicesChanged.into());
                return None;
            }
            Tailnet::Unknown => Line::TailscaleMissing,
            Tailnet::Off => Line::TailscaleOff,
            Tailnet::On(all) => {
                let is_online = |iphone: &&Iphone| iphone.is_own && iphone.online;
                let online: Vec<_> = all.iter().filter(is_online).collect();
                let names = || {
                    let names: Vec<_> = online.iter().map(|i| i.name.as_str()).collect();
                    names.join(", ") + "."
                };
                let named = |name: &str| online.iter().find(|i| i.name.eq_ignore_ascii_case(name));
                match (wanted.map(named), &online[..]) {
                    (Some(Some(iphone)), _) | (None, [iphone]) => return Some(iphone.address),
                    (_, []) if all.iter().any(|iphone| iphone.is_own) => Line::Offline,
                    (_, []) => Line::NoIphone,
                    (Some(None), _) => {
                        world.say(&Words::with(Line::NoSuchIphone, names()));
                        return None;
                    }
                    (None, _) => {
                        world.say(&Words::with(Line::ManyForAgent, names()));
                        return None;
                    }
                }
            }
        };
        if now != Some(missing) {
            world.say(&missing.into());
            now = Some(missing);
        }
        // Return says it again.
        if let Ok(typed) = timeout(TICK, world.typed()).await {
            typed?;
            world.say(&missing.into());
        }
    }
}

/// Where the owner is in between, which decides what a Return means.
#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    /// The agent did not come yet.
    Text,
    /// An agent came, and has this number.
    Number(u8),
    Pairing,
}

async fn help(world: &impl World, iphone: IpAddr, stand: &Cell<Stand>) -> Result<Ended> {
    let now = RefCell::new(Vec::new());
    let told = RefCell::new(Vec::new());
    let text = RefCell::new(String::new());
    let at = Cell::new(At::Text);
    let (typed, is_right) = (Notify::new(), Cell::new(false));
    let say = |words: &Words| world.say(&words.for_agent());
    let ask = |line: Line| {
        world.say(&line.into());
        now.replace(vec![line.into()]);
    };
    let give = || match world.copy(&text.borrow()) {
        true => world.say(&Line::CopiedForAgent.into()),
        false => {
            world.say(&Line::TextForAgent.into());
            world.show(&text.borrow());
            world.say(&Line::TextEnds.into());
        }
    };
    let ready = |invitation: &str| {
        text.replace(for_the_agent(invitation));
        give();
    };
    let allows = async |number| {
        at.set(At::Number(number));
        ask(Line::WhichNumber);
        typed.notified().await;
        is_right.get()
    };
    let stands = |now: Stand| {
        stand.set(now);
        if now == Stand::Paired {
            ask(Line::AgentPaired);
        }
    };
    let once = |line: Line| {
        if !told.borrow().contains(&line) {
            told.borrow_mut().push(line);
            say(&line.into());
        }
    };
    let telling = Telling::new(&say, &now, true, world.has_pairings());
    let answer = |line: &str| match (at.get(), line.trim().parse::<u32>()) {
        (At::Text, _) => give(),
        // There is only one try, but words are none.
        (At::Number(number), Ok(told)) => {
            at.set(At::Pairing);
            is_right.set(told == u32::from(number));
            if is_right.get() {
                world.say(&Line::ThatNumber.into());
            }
            typed.notify_one();
        }
        (At::Pairing, _) if telling.let_go() => {}
        (at, _) => {
            if at == At::Pairing {
                telling.help(&once);
            }
            now.borrow().iter().for_each(|words| say(&words.again()));
        }
    };
    let hints = async {
        // They are about the page on the iPhone.
        while at.get() != At::Pairing {
            sleep(TICK).await;
        }
        let show = async |trust: &dyn Fn()| world.show_developer_mode(trust).await;
        telling.give_hints(&once, show).await;
    };
    let mut hints = pin!(hints);
    let tell = |event: Event| telling.tell(event);
    let mut work = pin!(world.pass_on(iphone, &ready, allows, &tell, &telling.leave, &stands));
    let mut is_there = true;
    loop {
        tokio::select! {
            biased;
            ended = &mut work => return ended,
            line = world.typed(), if is_there => match line {
                Some(line) => answer(&line),
                None => is_there = false,
            },
            () = &mut hints, if stand.get() != Stand::Paired => unreachable!("never ends"),
        }
    }
}

/// What the owner gives to the agent. Agents read English best.
fn for_the_agent(invitation: &str) -> String {
    format!(
        "Pair with my iPhone, so that you can use it with `ohand` from where you run. This text \
         is a secret. It works once, for 10 minutes.\n\
         \n\
         1. Run this in the background, so that you can read its output while it runs. It ends by \
         itself within 12 minutes. If the file exists already, choose another name.\n\
         \n\
         ohand pair ~/orchardhand-iphone.plist --through '{invitation}'\n\
         \n\
         2. It prints a number at once. Tell me exactly that number right away. I type it at my computer, \
         and I have only one try.\n\
         3. Then I pair the iPhone. I hear the digits for that here, so do not ask me for them.\n\
         4. When the command ends, tell me what it said, with the name and the address of the iPhone.\n\
         \n\
         The file is the key to my iPhone. Never show it, send it or copy it. If you reach my \
         network only through a proxy, or something does not work, read \
         https://github.com/oobg/orchardhand/blob/main/docs/guides/cloud-agent.md\n"
    )
}

// --- The real one ---

pub struct Real<'a> {
    pub dir: &'a Path,
    pub terminal: &'a Terminal,
    /// Which of this computer's own Tailscale addresses to use, if not the first.
    pub address: Option<IpAddr>,
    pub port: u16,
}

impl World for Real<'_> {
    fn say(&self, words: &Words) {
        self.terminal.say(words);
    }

    fn show(&self, text: &str) {
        self.terminal.show(text);
    }

    fn copy(&self, text: &str) -> bool {
        welcome::copy(text)
    }

    fn is_there(&self) -> bool {
        self.terminal.is_there()
    }

    async fn typed(&self) -> Option<String> {
        self.terminal.line().await
    }

    async fn tailnet(&self) -> Tailnet {
        way::tailnet().await
    }

    fn has_pairings(&self) -> bool {
        super::setup::has_pairings(self.dir)
    }

    async fn pass_on(
        &self,
        iphone: IpAddr,
        ready: &dyn Fn(&str),
        allows: impl AsyncFnOnce(u8) -> bool,
        tell: &dyn Fn(Event),
        leave: &Notify,
        stands: &dyn Fn(Stand),
    ) -> Result<Ended> {
        let near = Near::open(self.address, self.port).await?;
        ready(&near.invitation().text());
        let answered = || stands(Stand::MaybePaired);
        Ok(
            match near.run(iphone, allows, leave, tell, &answered).await {
                Ok(done) => {
                    stands(Stand::Paired);
                    Ok(done.tried().await)
                }
                Err(why) => Err(why),
            },
        )
    }

    async fn show_developer_mode(&self, trust: &dyn Fn()) -> Option<Result<()>> {
        let iphone = native::usb_provider().await.ok()?;
        Some(developer_mode::show(&*iphone, developer_mode::PATIENCE, &|_| trust()).await)
    }
}
