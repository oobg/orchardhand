//! `ohand setup`: looks at how things are and does only what is missing. It keeps
//! no list of finished steps, so it can end anywhere and be run again.
//!
//! What it says is meant to be heard: whole sentences, one thing at a time, and
//! never an address, the name of a device or a key.

use std::{
    fs,
    io::IsTerminal,
    net::IpAddr,
    path::{Path, PathBuf},
};

use super::{
    answer::{Answer, Request},
    cause::Cause,
    choose, keeper,
    saved::{self, Address, write_new},
    way::{self, Tailnet},
};
use crate::{
    native::{Native, REMOTE_PAIRING_PORT},
    pair,
    phone::{Error, Result},
    serve::{handover, state::Store},
};

const TAILSCALE_MISSING: &str = "Tailscale was not found on this computer. Install it from \
    tailscale.com, turn it on and log in.";
const TAILSCALE_OFF: &str =
    "Tailscale is off on this computer. Open it, turn it on and log in if it asks.";
const NO_IPHONE: &str = "Your iPhone is not in Tailscale yet. On the iPhone, install Tailscale \
    from the App Store, open it, and log in with the same account as on this computer.";
const OFFLINE: &str =
    "Your iPhone is offline in Tailscale. On the iPhone, open the Tailscale app and turn it on.";
const OTHER_IPHONE: &str = "The iPhone that was paired did not answer in Tailscale, but another \
    device did. On the iPhone that you paired, open the Tailscale app, turn it on, and log in with \
    the same account as on this computer. If you paired the wrong iPhone, run `ohand setup \
    --pair-again` and choose the right one.";
const SERVED: &str = "A running `ohand serve` uses the iPhone, so setup cannot connect to it. Stop \
    `ohand serve` first. Nothing was changed.";
const PROXY_UNKNOWN: &str = "The file with the saved iPhone is damaged, so ohand cannot tell if you \
    had set up a proxy. Setup now connects without a proxy. If you need one, press Control-C, and \
    use `ohand use` with --proxy instead.";
const NEED_A_PROXY: &str = "The file with the saved iPhone is damaged, so ohand cannot tell if you \
    had set up a proxy. Check if you need one. If you do, stop here, and use `ohand use` with \
    --proxy instead. If you do not, setup can go on without one.";
const NOT_ANSWERED: &str = "Nobody answered, so ohand did not connect. Run `ohand setup` again in \
    a terminal to go on.";
const DEVELOPER_MODE_FIRST: &str = "This iPhone was not paired yet. First, on the iPhone, open \
    Settings, then Privacy & Security, then Developer Mode. Turn it on if it is off. The iPhone \
    then restarts, asks once more, and needs to be unlocked. If Developer Mode is not there, \
    connect the iPhone by cable and run `ohand pair --show-developer-mode` in another window.";
const DEVELOPER_MODE: &str = "Developer Mode is off. On the iPhone, open Settings, then Privacy & \
    Security, then Developer Mode, and turn it on. The iPhone then restarts, asks once more, and \
    needs to be unlocked.";
const LOCKED: &str = "The iPhone is locked. Unlock it, and keep it unlocked for a moment.";
const HOW_TO_PAIR: &[&str] = &[
    "Now pair the iPhone. It has to be on the same Wi-Fi as this computer, only this once.",
    "On the iPhone, open Settings, then Privacy & Security, then Developer Mode, then Remote \
     Device Pairing, and choose orchardhand.",
    "A code of 6 digits then appears here. Type it on the iPhone.",
    "Waiting for 5 minutes. To stop, press Control-C.",
];
const PAIR_AGAIN: &str = "Only if you removed the pairing on the iPhone or erased it, run `ohand \
    setup --pair-again`.";
const TAKEN: &str = "You have control of the iPhone, so ohand does not look at it. Run `ohand \
    give` to hand it back, and then `ohand setup`.";

/// What setup needs from outside. The tests put a pretend iPhone in its place.
pub trait World {
    fn say(&self, line: &str);
    /// Waits until the owner did what was just said. `false` when nobody is there.
    fn wait(&self) -> impl Future<Output = bool>;
    fn tailnet(&self) -> impl Future<Output = Tailnet>;
    /// The content of a new pairing file.
    fn pair(&self, how: &[&str]) -> impl Future<Output = Result<Vec<u8>>>;
    /// Whether the iPhone at this address is the one that was paired.
    fn prove(&self, address: &Address) -> impl Future<Output = Result<()>>;
    /// Looks at the screen once.
    fn look(&self, address: &Address) -> impl Future<Output = Result<Answer>>;
}

enum Stop {
    /// The owner can do this, and then it goes on.
    Todo(String),
    /// Trying again would not help.
    End(String),
}

impl From<Error> for Stop {
    fn from(e: Error) -> Self {
        Self::End(sentence(&e.to_string()))
    }
}

fn todo<T>(what: &str) -> std::result::Result<T, Stop> {
    Err(Stop::Todo(what.into()))
}

/// The iPhone that is ready now, or `None` when something is left to do. That was
/// said then. `again` makes a new pairing and leaves the old file alone.
pub async fn run(dir: &Path, mut again: bool, world: &impl World) -> Result<Option<Address>> {
    let _only_one = saved::lock(dir, "setup")?;
    let is_damaged = saved::is_damaged(dir)?;
    if is_damaged && again {
        world.say(PROXY_UNKNOWN);
    } else if is_damaged && unsaved_pairing(dir).is_some() {
        // Nobody asked for a new start this time, so they may still count on the proxy.
        world.say(NEED_A_PROXY);
        if !world.wait().await {
            world.say(NOT_ANSWERED);
            return Ok(None);
        }
    }
    loop {
        match go_on(dir, &mut again, is_damaged, world).await {
            Ok(address) => return Ok(Some(address)),
            Err(Stop::Todo(what)) => {
                world.say(&what);
                if !world.wait().await {
                    world.say("Then run `ohand setup` again. It goes on from here.");
                    return Ok(None);
                }
            }
            Err(Stop::End(why)) => {
                world.say(&why);
                return Ok(None);
            }
        }
    }
}

async fn go_on(
    dir: &Path,
    again: &mut bool,
    is_damaged: bool,
    world: &impl World,
) -> std::result::Result<Address, Stop> {
    let unsaved = if *again { None } else { unsaved_pairing(dir) };
    let saved = match unsaved {
        // It is newer, so the owner wanted that one.
        Some(_) => None,
        None if *again => None,
        None => Address::load(dir).map_err(|e| {
            let why = sentence(&e.to_string());
            Stop::End(format!(
                "{why} If you lost the pairing file, run `ohand setup --pair-again`."
            ))
        })?,
    };
    // Tailscale here knows nothing of what is behind a proxy.
    if let Some(address) = saved.as_ref().filter(|address| address.proxy.is_some()) {
        return look(dir, address, world).await;
    }
    let iphones = match (world.tailnet().await, &saved) {
        (Tailnet::On(iphones), _) => iphones,
        (Tailnet::Off, _) => return todo(TAILSCALE_OFF),
        // It can still work, for example when only the command is missing.
        (Tailnet::Unknown, Some(address)) => return look(dir, address, world).await,
        (Tailnet::Unknown, None) => return todo(TAILSCALE_MISSING),
    };
    world.say("Tailscale is on.");
    let at = saved.as_ref().map(|address| address.host);
    let known = iphones.iter().find(|iphone| Some(iphone.address) == at);
    match known {
        // It may be back with a new address.
        Some(iphone) if !iphone.online => {}
        Some(_) => {
            world.say("The iPhone was paired before.");
            return look(dir, saved.as_ref().expect("it has an address"), world).await;
        }
        // Not paired yet, or it has a new address.
        None => {}
    }
    let mut own = iphones.iter().filter(|iphone| iphone.is_own).peekable();
    if own.peek().is_none() {
        return todo(NO_IPHONE);
    }
    let online: Vec<IpAddr> = own.filter(|i| i.online).map(|i| i.address).collect();
    if online.is_empty() {
        return todo(OFFLINE);
    }
    // Before anybody types a code for nothing.
    if handover::is_served(&Store::open(dir)?) {
        return match known {
            Some(_) => todo(OFFLINE),
            None => Err(Stop::End(SERVED.into())),
        };
    }
    if known.is_some() {
        world.say("The saved iPhone is offline. Checking if it has a new address.");
    }
    let (file, port) = match (unsaved, saved) {
        (Some(file), _) => (file, REMOTE_PAIRING_PORT),
        (None, Some(address)) => (address.pairing_file, address.port),
        (None, None) => {
            let file = pair(dir, world).await?;
            *again = false;
            (file, REMOTE_PAIRING_PORT)
        }
    };
    let address = match find(dir, &file, port, &online, is_damaged, world).await? {
        Ok(address) => address,
        // What other devices answer does not matter then.
        Err(why) if known.is_some() && !why.as_deref().is_some_and(is_ours) => {
            return todo(OFFLINE);
        }
        Err(why) => return Err(why.map_or(Stop::Todo(OTHER_IPHONE.into()), |why| explain(&why))),
    };
    choose(dir, &address).await?;
    world.say("The iPhone was found and saved.");
    look(dir, &address, world).await
}

async fn pair(dir: &Path, world: &impl World) -> std::result::Result<PathBuf, Stop> {
    world.say(DEVELOPER_MODE_FIRST);
    world.wait().await;
    let pairing = world.pair(HOW_TO_PAIR).await.map_err(|e| {
        Stop::Todo(format!(
            "{} To try again, keep the iPhone at hand and unlocked.",
            sentence(&e.to_string())
        ))
    })?;
    let file = numbered(dir, last_number(dir) + 1);
    write_new(&file, &pairing).map_err(|e| {
        Stop::End(format!(
            "The pairing could not be saved: {}. The iPhone now lists a pairing that this \
             computer lost. Remove it there.",
            e.kind()
        ))
    })?;
    world.say("Paired. The code is not needed again.");
    Ok(file)
}

/// Only the paired iPhone gets far enough to say this.
fn is_ours(message: &str) -> bool {
    matches!(Cause::of(message), Cause::Locked | Cause::DeveloperMode)
}

/// The one that proves to be the paired iPhone, or why there is none if anything but
/// another device answered. Nothing is saved before that.
async fn find(
    dir: &Path,
    file: &Path,
    port: u16,
    hosts: &[IpAddr],
    is_damaged: bool,
    world: &impl World,
) -> Result<std::result::Result<Address, Option<String>>> {
    let mut why = None;
    for host in hosts {
        let proxy = match is_damaged {
            // The owner was told.
            true => None,
            false => saved::proxy_for(dir, *host)?,
        };
        let address = Address::new(*host, port, file)?.through(proxy);
        match world.prove(&address).await.map_err(|e| e.to_string()) {
            Ok(()) => return Ok(Ok(address)),
            // Another one of the owner's devices, which says nothing about this one.
            Err(e) if Cause::of(&e) == Cause::OtherDevice => {}
            Err(e) => why = why.or(Some(e)),
        }
    }
    Ok(Err(why))
}

async fn look(
    dir: &Path,
    address: &Address,
    world: &impl World,
) -> std::result::Result<Address, Stop> {
    if handover::is_served(&Store::open(dir)?) {
        world.say("A running `ohand serve` uses the iPhone, so nothing was checked.");
        return Ok(address.clone());
    }
    world.say("Looking at the screen once. The first time after a restart takes a minute or more.");
    let answer = world.look(address).await;
    let answer = answer.map_err(|e| explain(&e.to_string()))?;
    // There is a picture of the lock screen too.
    if answer.app.as_deref() == Some("locked") {
        return todo(LOCKED);
    }
    let Some(why) = answer.reason else {
        world.say(
            "Your iPhone is ready. The connection works, and ohand can see the screen. The \
             picture was not kept.",
        );
        return Ok(address.clone());
    };
    match why.code.as_str() {
        "locked" => todo(LOCKED),
        "app_hidden" => todo(DEVELOPER_MODE),
        "taken_over" => Err(Stop::End(TAKEN.into())),
        // The iPhone answered, and what it shows is not for ohand.
        "protected" | "app_unclear" | "app_switcher" | "app_changed" => {
            world.say(
                "Your iPhone is ready. The connection works. ohand did not look at the screen, because an app that you \
                 protect may be open.",
            );
            Ok(address.clone())
        }
        _ => Err(explain(&why.message)),
    }
}

fn explain(message: &str) -> Stop {
    let cause = Cause::of(message);
    match cause {
        Cause::Locked => Stop::Todo(LOCKED.into()),
        Cause::DeveloperMode => Stop::Todo(DEVELOPER_MODE.into()),
        Cause::NoTailscale => Stop::Todo(TAILSCALE_OFF.into()),
        Cause::PairingRefused => Stop::End(format!("{} {PAIR_AGAIN}", cause.means())),
        Cause::PairingFile => Stop::End(format!(
            "{} To pair again, run `ohand setup --pair-again`.",
            sentence(message)
        )),
        Cause::OtherDevice => Stop::End(format!("{} {PAIR_AGAIN}", cause.means())),
        Cause::Unknown => Stop::Todo(format!(
            "{} Keep the iPhone unlocked and on Wi-Fi to try again.",
            sentence(message)
        )),
        _ => Stop::Todo(format!("{} {}", cause.means(), cause.next())),
    }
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

pub struct Real<'a>(pub &'a Path);

impl World for Real<'_> {
    fn say(&self, line: &str) {
        println!("{line}");
    }

    async fn wait(&self) -> bool {
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            return false;
        }
        println!("When that is done, press Return. To stop, press Control-C.");
        // Waiting for a line cannot be stopped, so it gets a thread of its own.
        let (done, waiting) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let read = std::io::stdin().read_line(&mut String::new());
            let _ = done.send(read.is_ok_and(|bytes| bytes > 0));
        });
        waiting.await.unwrap_or(false)
    }

    async fn tailnet(&self) -> Tailnet {
        way::tailnet().await
    }

    async fn pair(&self, how: &[&str]) -> Result<Vec<u8>> {
        let pairing = pair::over_wifi(how, &|line| self.say(line)).await?;
        Ok(pairing.to_bytes())
    }

    async fn prove(&self, address: &Address) -> Result<()> {
        // It would keep trying the iPhone from before.
        keeper::stop(self.0).await?;
        let claim = keeper::claim_to_look(self.0);
        let _claim = claim
            .map_err(|e| Error::Invalid(format!("cannot claim the iPhone: {e}")))?
            .ok_or_else(|| Error::Invalid("another ohand uses the iPhone".into()))?;
        let file = &address.pairing_file;
        Native::over_network(address.host, address.port, file, address.proxy).await?;
        Ok(())
    }

    async fn look(&self, address: &Address) -> Result<Answer> {
        let say = |line: &str| println!("{line}");
        let mut answer = keeper::ask(self.0, address, &Request::Screen, &say, &|| {}).await?;
        answer.png = None;
        Ok(answer)
    }
}
