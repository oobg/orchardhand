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
    /// See [`Near::run`]. `ready` hears the text for the agent, and `paired` when the
    /// iPhone is paired. Then only what the agent could do with that is still open.
    fn pass_on(
        &self,
        iphone: IpAddr,
        ready: &dyn Fn(&str),
        allows: impl AsyncFnOnce(u8) -> bool,
        telling: &Telling<'_>,
        paired: &dyn Fn(),
    ) -> impl Future<Output = Result<Ended>>;
    fn show_developer_mode(&self, trust: &dyn Fn()) -> impl Future<Output = Option<Result<()>>>;
}

/// `None` inside when the agent did not say what it could do.
pub type Ended = std::result::Result<Option<Tried>, Why>;

/// Whether the agent reached the iPhone by itself. What happened was said. `is_paired`
/// is for whoever ends this in the middle.
pub async fn run(world: &impl World, wanted: Option<&str>, is_paired: &Cell<bool>) -> Result<bool> {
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
    let ended = help(world, iphone, is_paired).await;
    let line = match ended {
        Err(why) => {
            world.say(&Words::because(Line::NotForAgent, why));
            world.say(&Line::ForAgentAgain.into());
            return Ok(false);
        }
        Ok(Err(why)) => {
            world.say(&reason(why).into());
            Line::ForAgentAgain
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
    let is_paired = Cell::new(false);
    tokio::select! {
        biased;
        () = asked_to_end() => {
            world.say(&match is_paired.get() {
                true => Line::AgentSilent.into(),
                false => Line::ForAgentStopped.into(),
            });
            Ok(false)
        }
        done = Box::pin(run(world, wanted, &is_paired)) => done,
    }
}

fn reason(why: Why) -> Line {
    match why {
        Why::OtherVersion => Line::AgentOtherVersion,
        Why::UsedTwice => Line::TextUsedTwice,
        Why::NotAnnounced => Line::NotInList,
        Why::TooManyWrong => Line::TooManyForAgent,
        Why::TimeOver | Why::Nobody => Line::TenMinutesOver,
        Why::NotInvited | Why::Refused | Why::Other => Line::AgentLeft,
    }
}

/// The one iPhone that the agent hears of. Waits until there is one, and says what is
/// missing.
async fn find(world: &impl World, wanted: Option<&str>) -> Option<IpAddr> {
    let mut now = None;
    loop {
        let missing = match world.tailnet().await {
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

async fn help(world: &impl World, iphone: IpAddr, is_paired: &Cell<bool>) -> Result<Ended> {
    let now = RefCell::new(Vec::new());
    let told = RefCell::new(Vec::new());
    let text = RefCell::new(String::new());
    let at = Cell::new(At::Text);
    let allowed = Notify::new();
    let say = |words: &Words| world.say(words);
    let ask = |line: Line| {
        world.say(&line.into());
        now.replace(vec![line.into()]);
    };
    let give = || match world.copy(&text.borrow()) {
        true => world.say(&Line::CopiedForAgent.into()),
        false => {
            world.say(&Line::TextForAgent.into());
            world.show(&text.borrow());
        }
    };
    let ready = |invitation: &str| {
        text.replace(for_the_agent(invitation));
        give();
    };
    let allows = async |number| {
        at.set(At::Number(number));
        ask(Line::WhichNumber);
        // Only the right number ends this, or the end of all.
        allowed.notified().await;
        true
    };
    let paired = || {
        is_paired.set(true);
        ask(Line::AgentPaired);
    };
    let once = |line: Line| {
        if !told.borrow().contains(&line) {
            told.borrow_mut().push(line);
            world.say(&line.into());
        }
    };
    let telling = Telling::new(&say, &now, true, world.has_pairings());
    let answer = |typed: &str| match at.get() {
        At::Text => give(),
        At::Number(number) if typed.trim() == number.to_string() => {
            at.set(At::Pairing);
            world.say(&Line::ThatNumber.into());
            allowed.notify_one();
        }
        At::Number(_) if !typed.trim().is_empty() => world.say(&Line::OtherNumber.into()),
        At::Pairing if telling.let_go() => {}
        _ => now.borrow().iter().for_each(&say),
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
    let mut work = pin!(world.pass_on(iphone, &ready, allows, &telling, &paired));
    let mut is_there = true;
    loop {
        tokio::select! {
            biased;
            ended = &mut work => return ended,
            typed = world.typed(), if is_there => match typed {
                Some(typed) => answer(&typed),
                None => is_there = false,
            },
            () = &mut hints, if !is_paired.get() => unreachable!("never ends"),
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
         2. It prints a number at once. Tell me that number right away. I type it at my computer.\n\
         3. Then I pair the iPhone. I hear the digits for that here, so do not ask me for them.\n\
         4. When the command ends, tell me what it said.\n\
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
        telling: &Telling<'_>,
        paired: &dyn Fn(),
    ) -> Result<Ended> {
        let near = Near::open(self.address, self.port).await?;
        ready(&near.invitation().text());
        let tell = |event: Event| telling.tell(event);
        Ok(
            match near.run(iphone, allows, &telling.leave, &tell).await {
                Ok(done) => {
                    paired();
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
