//! What the server and the owner's commands share: connections, apps that wait
//! for approval, who has control and protected apps.
//!
//! The server and the local commands share one file, so a command takes effect
//! at the server's next look. Being able to write the file is what makes someone
//! the owner; nothing on the network can. When the file cannot be read, every
//! request is refused.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    io::Write,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize, de::IgnoredAny};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::{handover, invite, journal, private, shortcut};
use crate::{
    cli::{way::Computer, why},
    phone::{Error, Result},
};

/// How long to wait for another process that changes something. That takes a moment,
/// unless it was suspended.
const LOCK: Duration = Duration::from_secs(3);
/// The same for the owner who takes control. A mark does it after this.
const TAKING: Duration = Duration::from_millis(300);
/// The same for a file that could not be read. Every request reads several.
const REPLACING: Duration = Duration::from_millis(300);

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
pub(super) const DAY: u64 = 24 * HOUR;
pub const ACCESS_TOKEN_LIFE: u64 = HOUR;
/// An agent that stays away this long has to be connected again.
const REFRESH_TOKEN_LIFE: u64 = 30 * DAY;
/// How long an app waits for approval.
pub const APPROVAL_LIFE: u64 = 10 * MINUTE;
/// How long an invitation waits for its agent.
pub const INVITATION_LIFE: u64 = 10 * MINUTE;
/// How long the page on the iPhone waits for its button, and how often someone may
/// guess the code that opens it.
pub const WELCOME_LIFE: u64 = 5 * MINUTE;
const GUESSES: u8 = 5;
/// How many times computers can ask while one page is open.
const PLEAS: usize = 3;
/// Whoever asked and is not heard of for this long, is gone.
const PLEA_LIFE: u64 = 2 * MINUTE;
/// How long the page can still hear what became of it.
const WELCOME_MEMORY: u64 = 2 * MINUTE;
/// More at once are a mistake. The oldest ones end.
const INVITATIONS: usize = 10;
/// Asking and registering need no permission. So there are limits for each device
/// and for all of them together, and nobody is pushed out while a login may still
/// be going on.
const ASKING_FROM_ONE_DEVICE: usize = 10;
const ASKING: usize = 60;
const NEW_CLIENTS_FROM_ONE_DEVICE: usize = 10;
const MAX_CLIENTS: usize = 100;

/// The only app that agents may open while it is protected, see [`State::guide`].
pub const SETTINGS: &str = "com.apple.Preferences";

pub(crate) fn is_guided(guided: &BTreeSet<String>, bundle_id: &str) -> bool {
    bundle_id.eq_ignore_ascii_case(SETTINGS) && has(guided, bundle_id)
}

/// Apps that are protected until the owner removes them.
pub(crate) const RECOMMENDED: &[&str] = &[
    // Passwords and settings
    "com.apple.Passwords",
    SETTINGS,
    "com.1password.1password",
    "com.8bit.bitwarden",
    "com.dashlane.dashlanephonefinal",
    "com.keepassium.ios",
    "com.keepassium.ios.pro",
    "com.lastpass.ilastpass",
    "me.proton.pass.ios",
    // Sign-in codes and identity
    "com.authy",
    "com.bitwarden.authenticator",
    "com.duosecurity.DuoMobile",
    "com.google.Authenticator",
    "com.kt.ktauth",
    "com.lastpass.authenticator",
    "com.microsoft.azureauthenticator",
    "com.sktelecom.tauth",
    "kr.go.mobileid",
    "me.proton.authenticator",
    // Money
    "com.apple.Passbook",
    "com.bankofamerica.BofA",
    "com.chase",
    "com.hanabank.oqf",
    "com.ibk.ios.ionebank",
    "com.kakaobank.channel",
    "com.kakaopay.payapp.store",
    "com.kbankwith.smartbank",
    "com.kbstar.kbbank",
    "com.naverfin.payapp",
    "com.nonghyup.newsmartbanking",
    "com.revolut.revolut",
    "com.shinhan.sbank",
    "com.squareup.cash",
    "com.vilcsak.bitcoin2",
    "com.vivarepublica.cash",
    "com.wf.mobilebanking",
    "com.wooribank.smart.npib",
    "com.yourcompany.PPClient",
    "net.kortina.labs.Venmo",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rights {
    /// See the screen.
    pub read: bool,
    /// Tap, type, open apps and lock.
    pub control: bool,
}

impl Rights {
    pub const READ: &str = "iphone.read";
    pub const CONTROL: &str = "iphone.control";
    pub const ALL: Self = Self {
        read: true,
        control: true,
    };

    /// `None` for a scope this server does not know.
    pub fn parse(scope: &str) -> Option<Self> {
        let mut rights = Self::default();
        for word in scope.split_ascii_whitespace() {
            match word {
                Self::READ => rights.read = true,
                Self::CONTROL => rights.control = true,
                _ => return None,
            }
        }
        (rights != Self::default()).then_some(rights)
    }

    pub fn scope(self) -> String {
        let mut words = Vec::new();
        if self.read {
            words.push(Self::READ);
        }
        if self.control {
            words.push(Self::CONTROL);
        }
        words.join(" ")
    }

    /// What the owner is told.
    fn words(self) -> &'static str {
        match (self.read, self.control) {
            (true, true) => "see the screen, and control it: tap, scroll, type, open apps",
            (true, false) => "see the screen",
            (false, true) => "control the iPhone: tap, scroll, type, open apps",
            (false, false) => "nothing",
        }
    }

    /// The end of a sentence about an app.
    pub fn in_korean(self) -> &'static str {
        match (self.read, self.control) {
            (true, true) => {
                "화면을 보고 조작할 수 있습니다. 누르기, 넘기기, 글자 입력, 앱 열기를 할 수 있습니다"
            }
            (true, false) => "화면을 볼 수 있습니다",
            (false, true) => {
                "아이폰을 조작할 수 있습니다. 누르기, 넘기기, 글자 입력, 앱 열기를 할 수 있습니다"
            }
            (false, false) => "아무것도 할 수 없습니다",
        }
    }

    pub fn within(self, other: Self) -> bool {
        (!self.read || other.read) && (!self.control || other.control)
    }

    pub fn and(self, other: Self) -> Self {
        Self {
            read: self.read && other.read,
            control: self.control && other.control,
        }
    }
}

impl std::fmt::Display for Rights {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.words())
    }
}

/// Whether this can be the name of an app at all. A name with anything added
/// could open an app without being equal to its protected name.
pub fn is_bundle_id(text: &str) -> bool {
    let valid = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_');
    text.contains('.') && text.bytes().all(valid)
}

/// An app that registered itself at `/register`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Registered {
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub created: u64,
    /// The device it registered from.
    pub device: IpAddr,
}

/// An app that waits for the owner to approve the number on its page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asking {
    /// The hash of the page's secret name. Only that page can continue.
    pub page: String,
    pub name: String,
    pub client_id: String,
    pub returns_to: String,
    pub rights: Rights,
    /// The device that opened the page.
    pub device: IpAddr,
    pub until: u64,
    /// What the owner gave. Nothing means no.
    pub given: Option<Rights>,
}

/// Lets one agent in without an approval. Kept by the hash of its secret.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Invitation {
    /// What the owner calls the agent.
    pub name: String,
    pub rights: Rights,
    pub until: u64,
    /// Still there for a while, to notice when it comes back.
    pub used: bool,
    /// It came back, so not even its first login goes on.
    #[serde(default)]
    pub ended: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Nobody pressed the button yet.
    Waiting,
    /// There is an invitation that nobody has used yet.
    Invited,
    Connected,
    /// Its time is over, or the owner ended it.
    Over,
}

/// Another computer of the owner that asks to be let in, see [`super::welcome`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plea {
    /// The page answers with it, so that a button is only for the one that it shows.
    pub id: String,
    /// The hash of what only the one who asked has.
    key: String,
    device: IpAddr,
    pub computer: Computer,
    /// The owner compares it with what the agent shows.
    pub number: String,
    /// When it was last heard of.
    seen: u64,
    is_allowed: bool,
}

/// Why the owner is not asked.
#[derive(Debug, PartialEq)]
pub enum NoAsk {
    /// The page is not open, or there is an invitation already.
    Closed,
    Busy,
    /// This computer was refused, or there were too many.
    Enough,
}

/// What a computer that asked is told.
#[derive(Debug, PartialEq)]
pub enum Told {
    Wait,
    Allowed(Rights),
    Over,
}

/// One go of `ohand invite` in a terminal: the page on the iPhone that makes an
/// invitation. The owner has control from the first step until the invitation is
/// used or worth nothing. So no agent sees the page or the text, and none can press
/// the button.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Welcome {
    /// The hash of the digits.
    code: String,
    /// The hash of what comes with the address instead. It is too long to guess, so a
    /// wrong one costs nothing. Otherwise any page could use up the guesses.
    #[serde(default)]
    link: String,
    guesses: u8,
    pub name: String,
    pub rights: Rights,
    /// The agent is told to do something small at once, which the owner knows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub starts: bool,
    pub until: u64,
    pub step: Step,
    /// The page was there, with the right code.
    pub is_open: bool,
    /// The hash of the invitation.
    pub invitation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plea: Option<Plea>,
    /// Of all who asked. None comes twice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    numbers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    refused: Vec<IpAddr>,
    /// The take that keeps the agents out.
    take: u64,
    /// Agents had control before, so they get it back.
    gives_back: bool,
}

impl Welcome {
    /// It ended because of too many wrong digits.
    pub fn is_guessed_out(&self) -> bool {
        self.guesses == 0
    }

    /// The take that keeps the agents out.
    pub fn take(&self) -> u64 {
        self.take
    }

    pub fn is_going_on(&self) -> bool {
        matches!(self.step, Step::Waiting | Step::Invited)
    }

    /// The computer that asks now.
    pub fn plea(&self, now: u64) -> Option<&Plea> {
        self.plea.as_ref().filter(|plea| plea.is_there(now))
    }

    /// Whether the invitation went to a computer that asked.
    pub fn is_answer(&self) -> bool {
        self.plea.as_ref().is_some_and(|plea| plea.is_allowed)
    }
}

impl Plea {
    fn is_there(&self, now: u64) -> bool {
        self.seen + PLEA_LIFE > now
    }
}

/// What opens the page of a [`Welcome`].
pub struct Keys {
    /// Six digits, which the owner can type.
    pub code: String,
    /// The end of the address, for the ways that open it.
    pub link: String,
}

/// What an invitation gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Accepted {
    pub name: String,
    pub rights: Rights,
    /// The hash of the invitation.
    pub invitation: String,
}

/// Why an invitation does not let someone in.
#[derive(Debug, PartialEq)]
pub enum Uninvited {
    /// It never existed, or its time is over.
    Unknown,
    /// The one with this name was used before. Whoever used it is disconnected now.
    Used {
        name: String,
        /// It had not come back before.
        is_news: bool,
    },
    /// It came from another device than the one that opened the page.
    Elsewhere,
    /// It gives nothing of what the app asks for, and is still good.
    Nothing,
}

/// Too many others ask already.
#[derive(Debug, PartialEq)]
pub struct TooMany;

/// One agent the owner let in. Tokens are kept as hashes only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub name: String,
    pub client_id: String,
    pub rights: Rights,
    /// The one MCP endpoint its tokens are good for.
    pub resource: String,
    pub created: u64,
    /// The device that picked up the tokens. Older versions did not note it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<IpAddr>,
    /// The hash of the invitation that it came with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invitation: Option<String>,
    access: String,
    access_until: u64,
    /// Part of every refresh token of this connection, however old. With the
    /// wrong `refresh` part it proves that an old token was used again.
    family: String,
    refresh: String,
    refresh_until: u64,
}

#[derive(Debug, PartialEq)]
pub enum RefreshError {
    Invalid,
    /// An old refresh token came back. The connection, named here, was ended.
    Reused {
        id: String,
        name: String,
    },
}

/// Fresh tokens. They exist only here and in the answer to the agent.
pub struct Tokens {
    pub access: String,
    pub refresh: String,
    pub rights: Rights,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    version: u32,
    /// The owner has control, so agents can do nothing.
    #[serde(rename = "paused")]
    taken: bool,
    /// Goes up whenever the owner takes control, see [`after`]. What an agent saw or
    /// asked for before no longer counts. Older versions added one, or had no such number.
    #[serde(rename = "pauses", default)]
    takes: u64,
    /// The marks that `takes` has counted. Older versions do not know it, so it is only
    /// there when needed.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    counted: BTreeSet<String>,
    /// An older version wrote this. It means nothing any more.
    #[serde(default, skip_serializing, rename = "trust_captures")]
    _trust_captures: IgnoredAny,
    pub protected: BTreeSet<String>,
    /// Protected apps that agents may still open for the owner. They only get what
    /// [`crate::guide`] tells. Older versions do not know it, so it is only there when needed.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    guided: BTreeSet<String>,
    /// Identifies one Settings guide grant. Legacy grants have no identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    guide_epoch: Option<[u8; 16]>,
    /// Goes up when the owner disconnects everyone. Whatever was approved before
    /// is worth nothing then.
    generation: u64,
    /// By the number on the page.
    asking: BTreeMap<String, Asking>,
    /// Older versions do not know it, so it is only there when needed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    invitations: BTreeMap<String, Invitation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    welcome: Option<Welcome>,
    pub clients: BTreeMap<String, Registered>,
    pub connections: BTreeMap<String, Connection>,
    /// The iPhone that all of this is about. Older versions did not note it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    iphone: Option<String>,
    /// Connections for other iPhones. They are good again when `ohand serve` runs
    /// for that iPhone.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub elsewhere: BTreeMap<String, BTreeMap<String, Connection>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: 1,
            taken: false,
            takes: 0,
            counted: BTreeSet::new(),
            _trust_captures: IgnoredAny,
            protected: RECOMMENDED.iter().map(|id| (*id).to_owned()).collect(),
            guided: BTreeSet::new(),
            guide_epoch: None,
            generation: 0,
            asking: BTreeMap::new(),
            invitations: BTreeMap::new(),
            welcome: None,
            clients: BTreeMap::new(),
            connections: BTreeMap::new(),
            iphone: None,
            elsewhere: BTreeMap::new(),
        }
    }
}

/// iOS does not tell capital letters in a bundle ID apart.
pub fn has(apps: &BTreeSet<String>, bundle_id: &str) -> bool {
    apps.iter().any(|id| id.eq_ignore_ascii_case(bundle_id))
}

fn remove(apps: &mut BTreeSet<String>, bundle_id: &str) -> bool {
    let before = apps.len();
    apps.retain(|id| !id.eq_ignore_ascii_case(bundle_id));
    before != apps.len()
}

/// What it means for the agents that were connected.
#[derive(Debug, Default, PartialEq)]
pub struct Served {
    /// They belong to another iPhone.
    pub left_out: usize,
    /// They came before ohand noted for which iPhone. They count for this one.
    pub adopted: usize,
}

impl State {
    /// The server runs for this iPhone now. What the owner allowed for another one
    /// does not count here.
    pub fn serves(&mut self, iphone: &str) -> Served {
        let Some(last) = self.iphone.replace(iphone.to_owned()) else {
            return Served {
                adopted: self.connections.len(),
                ..Served::default()
            };
        };
        if last == iphone {
            return Served::default();
        }
        self.generation += 1;
        self.asking.clear();
        self.end_welcome(Step::Over);
        self.invitations.clear();
        let own = self.elsewhere.remove(iphone).unwrap_or_default();
        let left = std::mem::replace(&mut self.connections, own);
        let left_out = left.len();
        if left_out > 0 {
            self.elsewhere.insert(last, left);
        }
        Served {
            left_out,
            ..Served::default()
        }
    }

    /// The server may run for this iPhone soon, and whoever came before anybody noted for
    /// which iPhone has to be invited again.
    pub fn starts_anew(&mut self, iphone: &str) {
        if self.iphone.is_none() {
            self.iphone = Some(iphone.to_owned());
            self.generation += 1;
            self.connections.clear();
            self.asking.clear();
            self.end_welcome(Step::Over);
            self.invitations.clear();
        }
    }

    /// Whether it is noted for which iPhone the connections are.
    pub fn knows_its_iphone(&self) -> bool {
        self.iphone.is_some()
    }

    /// Whether the server that ran last was for this iPhone.
    pub fn is_for(&self, iphone: &str) -> bool {
        self.iphone.as_deref() == Some(iphone)
    }

    /// Changes when a different iPhone is served or everyone is disconnected.
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    /// Ends the login of one agent, for whichever iPhone.
    pub fn disconnect(&mut self, id: &str) -> bool {
        let mut all = std::iter::once(&mut self.connections).chain(self.elsewhere.values_mut());
        let is_found = all.any(|connections| connections.remove(id).is_some());
        self.elsewhere
            .retain(|_, connections| !connections.is_empty());
        is_found
    }

    /// Also those for other iPhones.
    pub fn all_connections(&self) -> impl Iterator<Item = (&String, &Connection)> {
        self.connections
            .iter()
            .chain(self.elsewhere.values().flatten())
    }

    pub fn is_protected(&self, bundle_id: &str) -> bool {
        has(&self.protected, bundle_id)
    }

    /// Whether agents may open it. For a protected app that is all they may do, and it is
    /// only possible for Settings, whatever the file says.
    pub fn may_open(&self, bundle_id: &str) -> bool {
        !self.is_protected(bundle_id) || is_guided(&self.guided, bundle_id)
    }

    /// Agents can do nothing with it from now on, not even open it.
    pub fn protect(&mut self, bundle_id: String) {
        remove(&mut self.guided, &bundle_id);
        self.protected.insert(bundle_id);
    }

    /// Agents may open it for the owner from now on, and nothing else.
    pub fn guide(&mut self, bundle_id: &str) {
        self.unprotect(bundle_id);
        self.protected.insert(bundle_id.to_owned());
        self.guided.insert(bundle_id.to_owned());
    }

    /// For someone new: agents may open Settings from the start. `false` when anything was
    /// changed before, and then all stays as it is.
    fn guide_from_the_start(&mut self) -> bool {
        let is_untouched = *self == Self::default();
        if is_untouched {
            self.guide(SETTINGS);
        }
        is_untouched
    }

    /// `false` when it was not protected.
    pub fn unprotect(&mut self, bundle_id: &str) -> bool {
        remove(&mut self.guided, bundle_id);
        remove(&mut self.protected, bundle_id)
    }

    /// Whether the owner has control.
    pub fn is_taken(&self) -> bool {
        self.taken
    }

    pub fn takes(&self) -> u64 {
        self.takes
    }

    /// Gives control to the owner. Returns the number of this take, and whether agents
    /// had control until now.
    pub fn take(&mut self) -> (u64, bool) {
        // One that is going on gives back what it took.
        self.end_welcome(Step::Over);
        self.takes = after(self.takes);
        (self.takes, !std::mem::replace(&mut self.taken, true))
    }

    /// Returns control to the agents, once no mark is left. `false` when they had it
    /// already.
    pub fn give(&mut self) -> bool {
        let was_taken = self.taken;
        self.end_welcome(Step::Over);
        self.taken = false;
        was_taken
    }

    /// Takes control for a page on the iPhone that makes one invitation. Returns what
    /// [`State::take`] does, and what opens the page.
    fn welcome(
        &mut self,
        now: u64,
        name: String,
        rights: Rights,
        starts: bool,
    ) -> (u64, bool, Keys) {
        let (take, gives_back) = self.take();
        let code = six_digits();
        let link = BASE64_URL_SAFE_NO_PAD.encode(random::<16>());
        self.welcome = Some(Welcome {
            code: hash(&code),
            link: hash(&link),
            guesses: GUESSES,
            name,
            rights,
            // It has to see what it does.
            starts: starts && rights == Rights::ALL,
            until: now + WELCOME_LIFE,
            step: Step::Waiting,
            is_open: false,
            invitation: None,
            plea: None,
            numbers: Vec::new(),
            refused: Vec::new(),
            take,
            gives_back,
        });
        (take, gives_back, Keys { code, link })
    }

    /// The latest one, also when it has just ended.
    pub fn welcomed(&self) -> Option<&Welcome> {
        self.welcome.as_ref()
    }

    /// The same for a page that says this code. While nobody pressed the button, wrong
    /// digits are a guess. Later the code gives nothing away.
    pub fn welcomed_with(&mut self, now: u64, code: &str) -> Option<&mut Welcome> {
        let welcome = self.welcome.as_mut()?;
        if welcome.is_going_on() && welcome.until <= now {
            return None;
        }
        let said = hash(code);
        let knows_digits = welcome.guesses > 0 && same(&welcome.code, &said);
        if knows_digits || same(&welcome.link, &said) {
            return self.welcome.as_mut();
        }
        let is_guess = code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit());
        if is_guess && welcome.step == Step::Waiting {
            welcome.guesses -= 1;
            if welcome.guesses == 0 {
                self.end_welcome(Step::Over);
            }
        }
        None
    }

    /// Whether the page is there, so that another computer of the owner can ask.
    pub fn may_be_asked(&self, now: u64) -> bool {
        let waits = |w: &Welcome| w.step == Step::Waiting && w.is_open && w.until > now;
        self.welcome.as_ref().is_some_and(waits)
    }

    /// Whether this device can ask now, if it is a computer of the owner.
    pub fn may_ask_welcome(&self, now: u64, device: IpAddr) -> std::result::Result<(), NoAsk> {
        let welcome = self.welcome.as_ref().filter(|_| self.may_be_asked(now));
        let welcome = welcome.ok_or(NoAsk::Closed)?;
        if welcome.refused.contains(&device) || welcome.numbers.len() >= PLEAS {
            return Err(NoAsk::Enough);
        }
        match welcome.plea(now) {
            // It may have missed the first answer, and with it the key.
            Some(plea) if plea.device != device || plea.is_allowed => Err(NoAsk::Busy),
            _ => Ok(()),
        }
    }

    /// Puts it on the page, instead of an earlier one of the same device. Returns a key
    /// for the answer, and the number to compare.
    pub fn ask_welcome(
        &mut self,
        now: u64,
        device: IpAddr,
        computer: Computer,
    ) -> std::result::Result<(String, String), NoAsk> {
        self.may_ask_welcome(now, device)?;
        let welcome = self.welcome.as_mut().ok_or(NoAsk::Closed)?;
        let key = secret();
        let number = loop {
            // The last two of six are as random as all.
            let number = six_digits()[4..].to_owned();
            if !welcome.numbers.contains(&number) {
                break number;
            }
        };
        welcome.numbers.push(number.clone());
        welcome.plea = Some(Plea {
            id: secret(),
            key: hash(&key),
            device,
            computer,
            number: number.clone(),
            seen: now,
            is_allowed: false,
        });
        Ok((key, number))
    }

    /// For the computer that asked with this key.
    pub fn told(&mut self, now: u64, device: IpAddr, key: &str) -> Told {
        let waits = |w: &&mut Welcome| w.step == Step::Waiting && w.until > now;
        let Some(welcome) = self.welcome.as_mut().filter(waits) else {
            return Told::Over;
        };
        let rights = welcome.rights;
        let plea = welcome.plea.as_mut().filter(|plea| plea.is_there(now));
        match plea {
            Some(plea) if plea.device == device && same(&plea.key, &hash(key)) => {
                plea.seen = now;
                if plea.is_allowed {
                    Told::Allowed(rights)
                } else {
                    Told::Wait
                }
            }
            _ => Told::Over,
        }
    }

    /// The owner's answer on the page, to the one with this [`Plea::id`]. `false` when it
    /// is gone, also when another one came since.
    pub fn answer_plea(&mut self, now: u64, id: &str, allows: bool) -> bool {
        let waits = |w: &&mut Welcome| w.step == Step::Waiting && w.until > now;
        let Some(welcome) = self.welcome.as_mut().filter(waits) else {
            return false;
        };
        let Some(plea) = welcome.plea.as_mut() else {
            return false;
        };
        if !plea.is_there(now) || plea.is_allowed || !same(&plea.id, id) {
            return false;
        }
        if allows {
            plea.is_allowed = true;
        } else {
            welcome.refused.push(plea.device);
            welcome.plea = None;
        }
        true
    }

    /// Makes the invitation of the page. `false` when that was done, or it is over.
    pub fn invite_welcomed(&mut self, now: u64, code: String) -> bool {
        let waits = |w: &&mut Welcome| w.step == Step::Waiting && w.until > now;
        let Some(welcome) = self.welcome.as_mut().filter(waits) else {
            return false;
        };
        welcome.step = Step::Invited;
        welcome.until = now + INVITATION_LIFE;
        welcome.invitation = Some(code.clone());
        let invitation = Invitation {
            name: welcome.name.clone(),
            rights: welcome.rights,
            until: welcome.until,
            used: false,
            ended: false,
        };
        self.invite(now, code, invitation);
        true
    }

    /// Ends it, together with an invitation that nobody used, and returns control to
    /// the agents, unless the owner took it otherwise. `false` when it had ended.
    pub fn end_welcome(&mut self, step: Step) -> bool {
        let Some(welcome) = self.welcome.as_mut().filter(|w| w.is_going_on()) else {
            return false;
        };
        welcome.step = step;
        if step != Step::Connected
            && let Some(invitation) = &welcome.invitation
        {
            self.invitations.remove(invitation);
        }
        if welcome.gives_back && self.takes == welcome.take {
            self.taken = false;
        }
        true
    }

    /// Ends the one of this take, and the owner keeps control. `false` when it had ended,
    /// which may have returned control.
    pub fn keep_from_welcome(&mut self, take: u64) -> bool {
        let Some(welcome) = self.welcome.as_mut().filter(|w| w.take == take) else {
            return false;
        };
        welcome.gives_back = false;
        self.end_welcome(Step::Over)
    }

    /// Ends the one of this take. `false` when it had ended.
    pub fn end_welcome_of(&mut self, take: u64) -> bool {
        self.welcome.as_ref().is_some_and(|w| w.take == take) && self.end_welcome(Step::Over)
    }

    /// Whether [`State::lapse`] would change something.
    pub fn is_lapsed(&self, now: u64) -> bool {
        let life = |w: &Welcome| if w.is_going_on() { 0 } else { WELCOME_MEMORY };
        self.welcome
            .as_ref()
            .is_some_and(|w| w.until + life(w) <= now)
    }

    /// Also when the command that began it is gone.
    pub fn lapse(&mut self, now: u64) {
        if self.is_lapsed(now) && !self.end_welcome(Step::Over) {
            self.welcome = None;
        }
    }

    /// So that whatever was asked for before these takes stays refused without the marks.
    fn count(&mut self, marks: &Marks) {
        self.takes = marks.add_to(self.takes, &self.counted);
        self.counted.extend(marks.0.iter().cloned());
    }

    fn with(mut self, marks: &Marks) -> Self {
        self.taken |= marks.are_there();
        self.takes = marks.add_to(self.takes, &self.counted);
        self
    }

    /// Whether this device may open another approval page.
    pub fn may_ask(&self, now: u64, device: IpAddr) -> std::result::Result<(), TooMany> {
        let open = self.asking.values().filter(|a| a.until > now);
        let (mut all, mut own) = (0, 0);
        for asking in open {
            all += 1;
            own += usize::from(asking.device == device);
        }
        if all >= ASKING || own >= ASKING_FROM_ONE_DEVICE {
            return Err(TooMany);
        }
        Ok(())
    }

    /// The number that the owner has to approve.
    pub fn ask(&mut self, now: u64, asking: Asking) -> std::result::Result<String, TooMany> {
        self.asking.retain(|_, a| a.until > now);
        self.may_ask(now, asking.device)?;
        let number = loop {
            let number = six_digits();
            if !self.asking.contains_key(&number) {
                break number;
            }
        };
        self.asking.insert(number.clone(), asking);
        Ok(number)
    }

    pub fn asking(&self, now: u64, number: &str) -> Option<&Asking> {
        self.asking.get(number).filter(|a| a.until > now)
    }

    /// The owner's answer. It must be about `seen`, which the owner has read.
    pub fn answer(&mut self, now: u64, number: &str, seen: &Asking, given: Rights) -> bool {
        let asking = self.asking.get_mut(number).filter(|a| a.until > now);
        let Some(asking) = asking.filter(|a| *a == seen) else {
            return false;
        };
        asking.given = Some(given.and(asking.rights));
        true
    }

    /// Ends the wait of this page. Returns what it was given and the current
    /// generation.
    pub fn collect(&mut self, now: u64, number: &str, page: &str) -> Option<(Rights, u64)> {
        let given = self.asking(now, number).filter(|a| a.page == page)?.given;
        self.asking.remove(number);
        Some((given.unwrap_or_default(), self.generation))
    }

    /// Pages do not survive a restart of the server.
    pub fn forget_asking(&mut self) {
        self.asking.clear();
    }

    pub fn invite(&mut self, now: u64, code: String, invitation: Invitation) {
        self.invitations.retain(|_, i| i.until > now);
        while self.invitations.len() >= INVITATIONS {
            let oldest = self.invitations.iter().min_by_key(|(_, i)| i.until);
            let Some(oldest) = oldest.map(|(code, _)| code.clone()) else {
                break;
            };
            self.invitations.remove(&oldest);
        }
        self.invitations.insert(code, invitation);
    }

    /// Uses up an invitation, for what of `wanted` it gives. When it comes back, two
    /// parties had it, and what the first one got ends.
    pub fn accept(
        &mut self,
        now: u64,
        code: &str,
        wanted: Rights,
    ) -> std::result::Result<Accepted, Uninvited> {
        let key = hash(code);
        // Noticed for as long as the connection lasts.
        let came = |c: &Connection| c.invitation.as_ref() == Some(&key);
        let first = self.all_connections().find(|(_, c)| came(c));
        if let Some((id, name)) = first.map(|(id, c)| (id.clone(), c.name.clone())) {
            self.disconnect(&id);
            if let Some(invitation) = self.invitations.get_mut(&key) {
                invitation.ended = true;
            }
            return Err(Uninvited::Used {
                name,
                is_news: true,
            });
        }
        let invitation = self.invitations.get_mut(&key);
        let Some(invitation) = invitation.filter(|i| i.until > now) else {
            return Err(Uninvited::Unknown);
        };
        if invitation.used {
            return Err(Uninvited::Used {
                is_news: !std::mem::replace(&mut invitation.ended, true),
                name: invitation.name.clone(),
            });
        }
        let given = invitation.rights.and(wanted);
        if given == Rights::default() {
            return Err(Uninvited::Nothing);
        }
        invitation.used = true;
        invitation.until = now + INVITATION_LIFE;
        let name = invitation.name.clone();
        // The text is worth nothing now, so agents may see the iPhone again.
        let welcome = self.welcome.as_ref();
        if welcome.is_some_and(|w| w.invitation.as_ref() == Some(&key)) {
            self.end_welcome(Step::Connected);
        }
        Ok(Accepted {
            name,
            rights: given,
            invitation: key,
        })
    }

    /// Whether a login with this used invitation may go on.
    pub fn is_invited(&self, invitation: &str) -> bool {
        let invitation = self.invitations.get(invitation);
        invitation.is_some_and(|i| i.used && !i.ended)
    }

    /// Ends a used invitation, so that its login cannot go on. `false` when its agent is
    /// connected already: then nothing changes.
    pub fn give_up(&mut self, invitation: &str) -> bool {
        let mut all = self.connections.values();
        if all.any(|c| c.invitation.as_deref() == Some(invitation)) {
            return false;
        }
        if let Some(invitation) = self.invitations.get_mut(invitation) {
            invitation.ended = true;
        }
        true
    }

    /// Answers an open page with an invitation in place of the owner. `None` when
    /// the page is gone or was answered already.
    pub fn answer_invited(
        &mut self,
        now: u64,
        number: &str,
        page: &str,
        code: &str,
        device: IpAddr,
    ) -> Option<std::result::Result<Accepted, Uninvited>> {
        let asking = self.asking(now, number)?;
        if asking.page != page || asking.given.is_some() {
            return None;
        }
        if asking.device != device {
            return Some(Err(Uninvited::Elsewhere));
        }
        let accepted = self.accept(now, code, asking.rights);
        Some(accepted.inspect(|accepted| {
            if let Some(asking) = self.asking.get_mut(number) {
                asking.given = Some(accepted.rights);
            }
        }))
    }

    /// Ends every connection, every login that is going on and every invitation.
    pub fn disconnect_all(&mut self) -> usize {
        self.generation += 1;
        self.asking.clear();
        self.end_welcome(Step::Over);
        self.invitations.clear();
        let count = self.all_connections().count();
        self.connections.clear();
        self.elsewhere.clear();
        count
    }

    pub fn register(
        &mut self,
        now: u64,
        client: Registered,
    ) -> std::result::Result<String, TooMany> {
        let used: BTreeSet<&str> = self
            .all_connections()
            .map(|(_, c)| c.client_id.as_str())
            .chain(self.asking.values().map(|a| a.client_id.as_str()))
            .collect();
        let mut unused: Vec<(u64, IpAddr, String)> = self
            .clients
            .iter()
            .filter(|(id, _)| !used.contains(id.as_str()))
            .map(|(id, client)| (client.created, client.device, id.clone()))
            .collect();
        unused.sort();
        let is_new = |created: u64| created + APPROVAL_LIFE > now;
        let own = unused
            .iter()
            .filter(|(created, device, _)| is_new(*created) && *device == client.device);
        if own.count() >= NEW_CLIENTS_FROM_ONE_DEVICE {
            return Err(TooMany);
        }
        if unused.len() >= MAX_CLIENTS {
            let (created, _, oldest) = &unused[0];
            if is_new(*created) {
                return Err(TooMany);
            }
            self.clients.remove(oldest);
        }
        let id = format!("ohand-{}", short_id(16));
        self.clients.insert(id.clone(), client);
        Ok(id)
    }

    /// Like [`State::connect`], for something approved in `generation`.
    pub fn connect_approved(
        &mut self,
        generation: u64,
        now: u64,
        client: (String, String),
        rights: Rights,
        resource: String,
    ) -> Option<(String, Tokens)> {
        let (name, client_id) = client;
        (generation == self.generation)
            .then(|| self.connect(now, name, client_id, rights, resource))
    }

    pub fn connect(
        &mut self,
        now: u64,
        name: String,
        client_id: String,
        rights: Rights,
        resource: String,
    ) -> (String, Tokens) {
        self.forget_expired(now);
        let id = loop {
            let id = short_id(8);
            if self.all_connections().all(|(other, _)| *other != id) {
                break id;
            }
        };
        let family = secret();
        let mut connection = Connection {
            name,
            client_id,
            rights,
            resource,
            created: now,
            device: None,
            invitation: None,
            access: String::new(),
            access_until: 0,
            family: hash(&family),
            refresh: String::new(),
            refresh_until: 0,
        };
        let tokens = connection.renew(now, &id, &family);
        self.connections.insert(id.clone(), connection);
        (id, tokens)
    }

    /// Notes where a new connection came from.
    pub fn came(&mut self, id: &str, device: IpAddr, invitation: Option<String>) {
        if let Some(connection) = self.connections.get_mut(id) {
            connection.device = Some(device);
            connection.invitation = invitation;
        }
    }

    /// The live connection this access token belongs to.
    pub fn identify(&self, now: u64, token: &str, resource: &str) -> Option<(&str, &Connection)> {
        let (id, given) = token.split_once('.')?;
        let (id, connection) = self.connections.get_key_value(id)?;
        let valid = same(&hash(given), &connection.access)
            && connection.access_until > now
            && connection.resource == resource;
        valid.then_some((id.as_str(), connection))
    }

    pub fn refresh(
        &mut self,
        now: u64,
        token: &str,
        client_id: &str,
        resource: &str,
    ) -> std::result::Result<Tokens, RefreshError> {
        self.forget_expired(now);
        let mut parts = token.split('.');
        let (Some(id), Some(family), Some(given), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(RefreshError::Invalid);
        };
        let Some(connection) = self.connections.get_mut(id) else {
            return Err(RefreshError::Invalid);
        };
        if !same(&hash(family), &connection.family)
            || connection.client_id != client_id
            || connection.resource != resource
        {
            return Err(RefreshError::Invalid);
        }
        if !same(&hash(given), &connection.refresh) {
            let name = connection.name.clone();
            self.connections.remove(id);
            return Err(RefreshError::Reused {
                id: id.to_owned(),
                name,
            });
        }
        Ok(connection.renew(now, id, family))
    }

    pub fn forget_expired(&mut self, now: u64) {
        for connections in self.elsewhere.values_mut() {
            connections.retain(|_, c| c.refresh_until > now);
        }
        self.elsewhere
            .retain(|_, connections| !connections.is_empty());
        self.connections.retain(|_, c| c.refresh_until > now);
    }
}

impl Connection {
    /// Replaces both tokens, so the old ones stop working.
    fn renew(&mut self, now: u64, id: &str, family: &str) -> Tokens {
        let (access, refresh) = (secret(), secret());
        self.access = hash(&access);
        self.access_until = now + ACCESS_TOKEN_LIFE;
        self.refresh = hash(&refresh);
        self.refresh_until = now + REFRESH_TOKEN_LIFE;
        Tokens {
            access: format!("{id}.{access}"),
            refresh: format!("{id}.{family}.{refresh}"),
            rights: self.rights,
        }
    }

    pub fn is_live(&self, now: u64) -> bool {
        self.refresh_until > now
    }
}

/// 256 random bits. Guessing is hopeless, so a plain hash protects it.
pub fn secret() -> String {
    BASE64_URL_SAFE_NO_PAD.encode(random::<32>())
}

pub fn hash(text: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(text))
}

pub fn same(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("this computer has no source of randomness");
    bytes
}

/// A new take gets a multiple of this. A mark and an older version only add one.
const APART: u64 = 1 << 10;
/// From here on. No older version has counted this far.
const FIRST: u64 = 1 << 62;
/// How much random there is in the first number, and in each step after it. Some ten
/// thousand steps fit.
const START: u64 = FIRST / APART;
const STEP: u64 = 1 << 38;

/// The number of a new take, whatever the last one was. It is higher, and has enough random
/// in it that nobody has to expect it again when the state starts over or an older one
/// comes back. Only when there is no room left does it start from below.
fn after(last: u64) -> u64 {
    let random = u64::from_le_bytes(random());
    let next = (last / APART + 1 + random % STEP).checked_mul(APART);
    match next {
        Some(next) if last >= FIRST => next,
        _ => FIRST + random % START * APART,
    }
}

/// Whether the number looks like one from [`after`], and not like one that was counted.
pub(super) fn is_unique(take: u64) -> bool {
    take >= FIRST && take.is_multiple_of(APART)
}

fn short_id(digits: usize) -> String {
    let all: String = random::<16>().iter().map(|b| format!("{b:02x}")).collect();
    all[..digits].to_owned()
}

fn six_digits() -> String {
    const CODES: u32 = 1_000_000;
    loop {
        let n = u32::from_le_bytes(random());
        // Without this, low codes would be slightly more likely.
        if n < u32::MAX - u32::MAX % CODES {
            return format!("{:06}", n % CODES);
        }
    }
}

pub(super) const STATE: &str = "state.json";

/// Files that say that the owner took control, each with a random name. Making one needs
/// no lock and no state that can be read. Only returning control deletes them, so whoever
/// writes an older state later changes nothing about it.
///
/// They have to be read before the state. Otherwise control could be returned in between,
/// and it would look as if nobody had taken it.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Marks(BTreeSet<String>);

impl Marks {
    const FOLDER: &str = "taken";

    pub fn read(dir: &Path) -> io::Result<Self> {
        let entries = match fs::read_dir(dir.join(Self::FOLDER)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            entries => entries?,
        };
        let name = |entry: io::Result<fs::DirEntry>| {
            entry.map(|entry| entry.file_name().to_string_lossy().into_owned())
        };
        entries.map(name).collect::<io::Result<_>>().map(Self)
    }

    fn add(dir: &Path) -> io::Result<()> {
        let folder = dir.join(Self::FOLDER);
        fs::create_dir_all(&folder)?;
        let name = uuid::Uuid::new_v4().to_string();
        let mut file = private::options();
        let file = file.write(true).create_new(true).open(folder.join(name))?;
        // It counts already. This is only for a computer that loses its power now.
        let _ = file.sync_all();
        Ok(())
    }

    fn remove(&self, dir: &Path) -> Result<()> {
        for name in &self.0 {
            let mark = dir.join(Self::FOLDER).join(name);
            match fs::remove_file(&mark) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(
                        why::MARK_STAYS.error(&[&mark.display().to_string(), &e.to_string()])
                    );
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn are_there(&self) -> bool {
        !self.0.is_empty()
    }

    /// The number of the latest take, with the marks that `takes` has not `counted`. It
    /// changes with each of them, also when there is no higher number.
    pub fn add_to(&self, takes: u64, counted: &BTreeSet<String>) -> u64 {
        let more = self.0.difference(counted).count() as u64;
        takes.checked_add(more).unwrap_or(more)
    }
}

/// The takes that whoever returns control knows of. Later ones stay.
pub(super) struct Known {
    marks: Marks,
    takes: u64,
}

/// The state on disk. Clones share the clock and what is held back.
#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
    /// Only tests move it.
    ahead: Arc<AtomicU64>,
    /// What the activity log could not take yet.
    pub(super) held_back: Arc<Mutex<journal::HeldBack>>,
    /// Tells apart who may have left a finger down, see `handover`.
    pub(crate) holder: uuid::Uuid,
    /// For the server with a pretend iPhone. What happens there says nothing about the
    /// real one, which the commands can use meanwhile.
    pub(crate) pretends: bool,
}

impl Store {
    /// The current user's own folder, or `OHAND_STATE_DIR`.
    pub fn open_default() -> Result<Self> {
        Self::open(&Self::default_dir()?)
    }

    pub fn default_dir() -> Result<PathBuf> {
        Ok(match std::env::var_os("OHAND_STATE_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => dirs::data_local_dir()
                .ok_or_else(|| Error::Invalid("this computer has no user data folder".into()))?
                .join("orchardhand"),
        })
    }

    pub fn open(dir: &Path) -> Result<Self> {
        Self::open_within(dir, LOCK)
    }

    pub(super) fn open_to_take(dir: &Path) -> Result<Self> {
        Self::open_within(dir, TAKING)
    }

    /// Without looking whether anything in it can be used.
    pub(crate) fn unchecked(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            ahead: Arc::default(),
            held_back: Arc::default(),
            holder: uuid::Uuid::new_v4(),
            pretends: false,
        }
    }

    fn open_within(dir: &Path, longest: Duration) -> Result<Self> {
        private::secure_dir(dir).map_err(|e| broken("secure the folder", &e))?;
        let store = Self::unchecked(dir);
        let lock = store.lock_within(true, longest)?;
        if !store.file().exists() {
            let mut state = State::default();
            // The owner deleted the state, but the shortcuts still work.
            if shortcut::needs_protection(&store.dir) {
                state.protected.insert(shortcut::APP.into());
            }
            store.write(&state)?;
        }
        store.load_locked(&lock)?;
        Ok(store)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Remembers that it is decided what agents may do in Settings, apart from the rules, which
    /// do not say whether the owner chose them. `false` when it was decided before.
    pub fn settings_decided(&self) -> Result<bool> {
        let mut options = fs::OpenOptions::new();
        let file = self.dir.join(DECIDED);
        match options.write(true).create_new(true).open(file) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(broken("remember what you chose for Settings", &e)),
        }
    }

    /// Lets agents open Settings, unless anything says that this is not for someone new.
    pub fn guide_from_the_start(&self) -> Result<bool> {
        Ok(self.settings_decided()? && self.update(State::guide_from_the_start)?)
    }

    /// Seconds since 1970.
    pub fn now(&self) -> u64 {
        self.now_exactly().as_secs()
    }

    /// Since 1970.
    pub fn now_exactly(&self) -> Duration {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        now.unwrap_or_default() + Duration::from_secs(self.ahead.load(Ordering::SeqCst))
    }

    #[cfg(test)]
    pub fn wait(&self, seconds: u64) {
        self.ahead.fetch_add(seconds, Ordering::SeqCst);
    }

    pub fn read(&self) -> Result<State> {
        let marks = self.marks()?;
        Ok(self.parse(self.whole(STATE))?.with(&marks))
    }

    pub(super) fn marks(&self) -> Result<Marks> {
        Marks::read(&self.dir).map_err(|e| {
            let folder = self.dir.join(Marks::FOLDER);
            let what = format!("see in {} whether you have control", folder.display());
            broken(&what, &e)
        })
    }

    /// Reads a file that is only ever changed with [`Store::replace`]. That does not
    /// need the lock. Every request reads one, and many at once would keep whoever
    /// wants to change something waiting, such as the owner who takes control. Whoever
    /// holds the lock uses [`Store::whole_locked`], because this may wait for it.
    pub fn whole(&self, name: &str) -> io::Result<Vec<u8>> {
        let file = self.dir.join(name);
        fs::read(&file).or_else(|e| {
            if name == STATE && e.kind() == io::ErrorKind::NotFound {
                return Self::check_missing(&self.dir, e);
            }
            // Only on Windows does a file that is being replaced look unreadable.
            if cfg!(unix) || e.kind() == io::ErrorKind::NotFound {
                return Err(e);
            }
            // Perhaps that was just now. Why it cannot be read says more
            // than why there is no lock.
            let _lock = self.lock_within(false, REPLACING);
            fs::read(&file)
        })
    }

    /// Windows can report NotFound during rename. A writer must already have
    /// created the lock file. Confirm the state is missing while no one can replace it.
    pub(crate) fn check_missing(dir: &Path, error: io::Error) -> io::Result<Vec<u8>> {
        if !cfg!(windows)
            || error.kind() != io::ErrorKind::NotFound
            || !dir.join("lock").try_exists()?
        {
            return Err(error);
        }
        let store = Self::unchecked(dir);
        let lock = store
            .lock_within(false, REPLACING)
            .map_err(|e| io::Error::new(io::ErrorKind::WouldBlock, e))?;
        store.whole_locked(&lock, STATE)
    }

    /// The same for whoever holds the lock.
    pub fn whole_locked(&self, _: &fs::File, name: &str) -> io::Result<Vec<u8>> {
        fs::read(self.dir.join(name))
    }

    /// Change the state. Nothing else can change it in between, and it is on
    /// disk when this returns.
    ///
    /// `change` does not see the marks.
    pub fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> Result<T> {
        self.update_within(LOCK, change)
    }

    /// See [`State::welcome`]. The owner may have control by a mark already.
    pub(super) fn welcome(
        &self,
        iphone: &str,
        name: String,
        rights: Rights,
        starts: bool,
    ) -> Result<(u64, bool, Keys)> {
        let (now, marks) = (self.now(), self.marks()?);
        let begun = self.update(|state| {
            state.is_for(iphone).then(|| {
                state.end_welcome(Step::Over);
                state.count(&marks);
                state.taken |= marks.are_there();
                handover::forget_answers(&self.dir);
                state.welcome(now, name, rights, starts)
            })
        })?;
        begun.ok_or_else(invite::another_server)
    }

    /// Gives control to the owner, and does not need the settings for that. Returns the
    /// number of the take, if it can tell, whether it is new, and why the settings
    /// were not changed.
    pub(super) fn take(&self) -> Result<Taken> {
        let had_control = self.read().is_ok_and(|state| state.is_taken());
        let take = |state: &mut State| {
            handover::forget_answers(&self.dir);
            state.take()
        };
        match self.update_within(TAKING, take) {
            Ok((takes, is_new)) => {
                let is_new = is_new && !had_control;
                Ok(Taken {
                    count: self.read().ok().map(|state| state.takes()),
                    is_new,
                    // Not what is read afterwards: the owner may have taken it since.
                    known: is_new.then(|| Known {
                        marks: Marks::default(),
                        takes,
                    }),
                    trouble: None,
                })
            }
            Err(why) => self.take_by_mark(why),
        }
    }

    pub(super) fn take_by_mark(&self, why: Error) -> Result<Taken> {
        let had_control = self.read().is_ok_and(|state| state.is_taken());
        handover::forget_answers(&self.dir);
        if Marks::add(&self.dir).is_err() {
            return Err(why);
        }
        Ok(Taken {
            count: self.read().ok().map(|state| state.takes()),
            is_new: !had_control,
            known: None,
            trouble: Some(why),
        })
    }

    /// For [`Store::give`]. Whoever returns control calls this before anything that may
    /// wait, because the owner can take it again meanwhile.
    pub(super) fn known(&self) -> Result<Known> {
        let marks = self.marks()?;
        // Without a state there was no take.
        let takes = match self.whole(STATE) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            data => self.parse(data)?.takes,
        };
        Ok(Known { marks, takes })
    }

    /// Returns control to the agents. `false` when they had it already. An error when the
    /// owner took it again meanwhile.
    pub(super) fn give(&self, known: &Known) -> Result<bool> {
        let given = self.update(|state| {
            if state.taken && state.takes != known.takes {
                return None;
            }
            state.count(&known.marks);
            Some(state.give())
        })?;
        let again = || why::TAKEN_AGAIN.error(&[]);
        let given = given.ok_or_else(again)?;
        known.marks.remove(&self.dir)?;
        if self.marks()?.are_there() {
            return Err(again());
        }
        Ok(given || known.marks.are_there())
    }

    fn update_within<T>(
        &self,
        longest: Duration,
        change: impl FnOnce(&mut State) -> T,
    ) -> Result<T> {
        let lock = self.lock_within(true, longest)?;
        let before = self.load_locked(&lock)?;
        let mut state = before.clone();
        if !state.counted.is_empty() {
            let marks = self.marks()?;
            state.counted.retain(|name| marks.0.contains(name));
        }
        let result = change(&mut state);
        // Older readers reject unknown fields. Disabling the guide must remove
        // both fields. Never copy a previous grant back when enabling it again.
        let guides = |s: &State| s.is_protected(SETTINGS) && s.may_open(SETTINGS);
        state.guide_epoch = match (guides(&before), guides(&state)) {
            (_, false) => None,
            (true, true) => before.guide_epoch,
            (false, true) => Some(*uuid::Uuid::new_v4().as_bytes()),
        };
        if state != before {
            self.write(&state)?;
        }
        Ok(result)
    }

    /// Held until the file is dropped. Gives up when another process does not let go of
    /// it. The same process must not ask for it again meanwhile.
    pub fn lock(&self, exclusive: bool) -> Result<fs::File> {
        self.lock_within(exclusive, LOCK)
    }

    pub(super) fn lock_within(&self, exclusive: bool, longest: Duration) -> Result<fs::File> {
        let until = Instant::now() + longest;
        let file = private::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join("lock"))
            .and_then(|file| {
                loop {
                    let locked = if exclusive {
                        file.try_lock()
                    } else {
                        file.try_lock_shared()
                    };
                    match locked {
                        Ok(()) => return Ok(file),
                        Err(fs::TryLockError::Error(e)) => return Err(e),
                        Err(fs::TryLockError::WouldBlock) if Instant::now() < until => {
                            #[cfg(all(windows, test))]
                            tests::finish_save();
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(fs::TryLockError::WouldBlock) => {
                            return Err(io::Error::other(
                                "another ohand has been changing it for too long. It may be \
                                 suspended with Ctrl-Z. Let it go on with fg, or end it, and try \
                                 again",
                            ));
                        }
                    }
                }
            });
        file.map_err(|e| broken("lock the state", &e))
    }

    fn file(&self) -> PathBuf {
        self.dir.join(STATE)
    }

    pub(super) fn load_locked(&self, lock: &fs::File) -> Result<State> {
        self.parse(self.whole_locked(lock, STATE))
    }

    fn parse(&self, data: io::Result<Vec<u8>>) -> Result<State> {
        let file = self.file();
        let file = file.display();
        // Starting over would return control to the agents, so only the owner does it.
        let delete = "delete it. That disconnects every agent and protects only the recommended \
                      apps. Run `ohand take` first, or agents can use the iPhone after that";
        let data = data.map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => broken("read the state", &e),
            io::ErrorKind::WouldBlock => Error::Invalid(
                "cannot read the state while it is being saved. Try again shortly.".into(),
            ),
            _ => Error::Invalid(format!(
                "cannot read {file}: {e}. Everything is refused until you make it a file that \
                 you can read, or {delete}"
            )),
        })?;
        serde_json::from_slice(&data).map_err(|_| {
            Error::Invalid(format!(
                "{file} is damaged. Everything is refused until you {delete}"
            ))
        })
    }

    fn write(&self, state: &State) -> Result<()> {
        serde_json::to_vec_pretty(state)
            .map_err(io::Error::from)
            .and_then(|data| self.replace(STATE, &data))
            .map_err(|e| broken("save the state", &e))
    }

    /// Writes a whole file, or nothing. The caller holds the lock.
    pub fn replace(&self, name: &str, data: &[u8]) -> io::Result<()> {
        let new = self.dir.join(format!("{name}.new"));
        let mut file = private::options()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&new)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(new, self.dir.join(name))
    }
}

/// What came of [`Store::take`].
pub(super) struct Taken {
    pub count: Option<u64>,
    pub is_new: bool,
    /// Only this take, to return it. `None` when the owner had control already, or when
    /// only a mark says that they have it.
    pub known: Option<Known>,
    pub trouble: Option<Error>,
}

/// Stays when the rules or the pairings are deleted.
const DECIDED: &str = "settings-decided";

fn broken(what: &str, e: &io::Error) -> Error {
    Error::Invalid(format!("cannot {what}: {e}"))
}

#[cfg(test)]
pub fn temporary() -> Store {
    let name = format!("ohand-state-{}", uuid::Uuid::new_v4());
    Store::open(&std::env::temp_dir().join(name)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESOURCE: &str = "http://100.64.0.1:7717/mcp";

    fn connect(state: &mut State) -> (String, Tokens) {
        let resource = RESOURCE.to_owned();
        state.connect(0, "App".into(), "app".into(), Rights::ALL, resource)
    }

    fn device(n: u8) -> IpAddr {
        IpAddr::from([100, 64, 0, n])
    }

    fn asking(from: u8) -> Asking {
        Asking {
            page: "page".into(),
            name: "App".into(),
            client_id: "app".into(),
            returns_to: "http://127.0.0.1/back".into(),
            rights: Rights::ALL,
            device: device(from),
            until: APPROVAL_LIFE,
            given: None,
        }
    }

    #[test]
    fn only_settings_can_be_opened_while_it_is_protected() {
        let mut state = State::default();
        for app in [SETTINGS, "com.apple.Passwords"] {
            state.guide(app);
        }
        let state: State = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(state.is_protected(SETTINGS) && state.may_open("com.apple.preferences"));
        assert!(!state.may_open("com.apple.Passwords"));
    }

    #[cfg(windows)]
    thread_local! {
        static SAVING: std::cell::Cell<Option<(PathBuf, fs::File)>> = const { std::cell::Cell::new(None) };
    }

    // Finish the save only once this reader has encountered the writer's lock.
    #[cfg(windows)]
    pub(super) fn finish_save() {
        if let Some((file, lock)) = SAVING.take() {
            fs::rename(file.with_extension("saving"), file).unwrap();
            drop(lock);
        }
    }

    #[cfg(windows)]
    #[test]
    fn reads_the_saved_state_during_a_change() {
        let store = temporary();
        let take = store.update(|s| s.take().0).unwrap();
        let begin = || {
            let lock = store.lock(true).unwrap();
            let file = store.file();
            fs::rename(&file, file.with_extension("saving")).unwrap();
            SAVING.set(Some((file, lock)));
        };
        let rules = crate::cli::rules::Rules::in_folder(store.dir().to_owned());
        begin();
        assert_eq!(rules.takes().unwrap(), (take, true));
        begin();
        assert_eq!(store.read().unwrap().takes(), take);
        begin();
        let why = handover::not_taken(store.dir(), &Error::Invalid("test".into()));
        assert!(why.to_string().contains("you had control already"), "{why}");
    }

    #[test]
    fn reading_does_not_wait_for_a_change_and_never_sees_half_of_one() {
        let store = temporary();
        let lock = store.lock(true).unwrap();
        let (done, read) = std::sync::mpsc::channel();
        let reader = store.clone();
        std::thread::spawn(move || done.send(reader.read().is_ok()));
        assert_eq!(read.recv_timeout(Duration::from_secs(5)), Ok(true));
        drop(lock);
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|all| {
            for _ in 0..4 {
                all.spawn(|| {
                    let mut last = 0;
                    while !stop.load(Ordering::SeqCst) {
                        let takes = store.read().unwrap().takes();
                        assert!(takes >= last);
                        last = takes;
                    }
                });
            }
            let mut last = 0;
            for _ in 0..200 {
                let take = store.update(|s| s.take().0).unwrap();
                assert!(take > last && is_unique(take));
                assert_eq!(store.read().unwrap().takes(), take);
                last = take;
            }
            stop.store(true, Ordering::SeqCst);
        });
    }

    #[test]
    fn a_number_is_approved_once_and_only_for_its_page() {
        let mut state = State::default();
        let number = state.ask(0, asking(1)).unwrap();
        assert!(number.len() == 6 && number.bytes().all(|b| b.is_ascii_digit()));
        let seen = state.asking(0, &number).unwrap().clone();
        let mut other = seen.clone();
        other.name = "Other".into();
        assert!(!state.answer(0, &number, &other, Rights::ALL));
        assert!(!state.answer(0, "x", &seen, Rights::ALL));
        assert!(!state.answer(APPROVAL_LIFE, &number, &seen, Rights::ALL));
        assert!(state.answer(0, &number, &seen, Rights::ALL));
        assert!(!state.answer(0, &number, &seen, Rights::ALL), "twice");
        assert!(state.collect(0, &number, "other page").is_none());
        assert!(state.collect(APPROVAL_LIFE, &number, "page").is_none());
        assert_eq!(state.collect(0, &number, "page"), Some((Rights::ALL, 0)));
        assert!(state.collect(0, &number, "page").is_none());
    }

    #[test]
    fn a_page_takes_an_invitation_only_from_its_own_device() {
        let mut state = State::default();
        let invitation = Invitation {
            name: "Cloud".into(),
            rights: Rights::ALL,
            until: 60,
            used: false,
            ended: false,
        };
        state.invite(0, hash("code"), invitation);
        let number = state.ask(0, asking(1)).unwrap();
        let mut answer = |from| state.answer_invited(0, &number, "page", "code", device(from));
        assert!(matches!(answer(2), Some(Err(Uninvited::Elsewhere))));
        let Some(Ok(accepted)) = answer(1) else {
            panic!("it is still good");
        };
        assert_eq!((&*accepted.name, accepted.rights), ("Cloud", Rights::ALL));
        assert!(answer(1).is_none(), "answered already");
        assert!(state.is_invited(&accepted.invitation));
        assert!(state.accept(0, "code", Rights::ALL).is_err());
        assert!(!state.is_invited(&accepted.invitation));
    }

    #[test]
    fn a_connection_is_good_for_one_iphone_only() {
        let mut state = State::default();
        let connect = |state: &mut State, name: &str| {
            state.connect(0, name.into(), "app".into(), Rights::ALL, "here".into())
        };
        // From an older version, which did not note the iPhone.
        let (first, mine) = connect(&mut state, "First");
        assert_eq!(
            (state.serves("one").adopted, state.serves("one").adopted),
            (1, 0)
        );
        let is_in =
            |state: &State, tokens: &Tokens| state.identify(0, &tokens.access, "here").is_some();
        assert!(is_in(&state, &mine));
        let number = state.ask(0, asking(1)).unwrap();
        let generation = state.generation;

        assert_eq!(state.serves("two").left_out, 1);
        assert!(!is_in(&state, &mine));
        let refreshed = state.refresh(0, &mine.refresh, "app", "here");
        assert!(matches!(refreshed, Err(RefreshError::Invalid)));
        assert!(state.asking(0, &number).is_none());
        let client = ("Late".into(), "app".into());
        let late = state.connect_approved(generation, 0, client, Rights::ALL, "here".into());
        assert!(late.is_none(), "approved for the other iPhone");
        let (_, second) = connect(&mut state, "Second");

        let kept = serde_json::to_vec(&state).unwrap();
        let mut state: State = serde_json::from_slice(&kept).unwrap();
        assert_eq!(
            (state.serves("two").left_out, state.serves("one").left_out),
            (0, 1)
        );
        assert!(is_in(&state, &mine) && !is_in(&state, &second));
        assert_eq!(state.serves("two").left_out, 1);
        assert!(state.disconnect(&first) && !state.disconnect(&first));
        assert_eq!(state.serves("one").left_out, 1);
        assert!(!is_in(&state, &mine));
        assert_eq!(state.disconnect_all(), 1);
        assert_eq!(state.serves("two").left_out, 0);
        assert!(!is_in(&state, &second));
    }

    #[test]
    fn nobody_is_given_more_than_was_asked() {
        let mut state = State::default();
        let see = Rights::parse(Rights::READ).unwrap();
        let ask = Asking {
            rights: see,
            ..asking(1)
        };
        let number = state.ask(0, ask.clone()).unwrap();
        assert!(state.answer(0, &number, &ask, Rights::ALL));
        assert_eq!(state.collect(0, &number, "page"), Some((see, 0)));
    }

    #[test]
    fn one_device_cannot_use_up_the_approval_pages() {
        let mut state = State::default();
        let first = state.ask(0, asking(1)).unwrap();
        while state.ask(0, asking(2)).is_ok() {}
        assert_eq!(state.asking.len(), 1 + ASKING_FROM_ONE_DEVICE);
        assert!(state.ask(0, asking(1)).is_ok());
        for n in 3..=250 {
            let _ = state.ask(0, asking(n));
        }
        assert_eq!(state.asking.len(), ASKING);
        assert!(state.asking(0, &first).is_some(), "still there");
        let later = Asking {
            until: 2 * APPROVAL_LIFE,
            ..asking(2)
        };
        assert!(state.ask(APPROVAL_LIFE, later).is_ok());
        assert_eq!(state.asking.len(), 1);
    }

    #[test]
    fn disconnecting_everyone_ends_logins_too() {
        let mut state = State::default();
        connect(&mut state);
        let number = state.ask(0, asking(1)).unwrap();
        let seen = asking(1);
        assert!(state.answer(0, &number, &seen, Rights::ALL));
        assert_eq!(state.disconnect_all(), 1);
        assert!(state.collect(0, &number, "page").is_none());
        let late = |state: &mut State, generation| {
            let client = ("App".to_owned(), "app".to_owned());
            state.connect_approved(generation, 0, client, Rights::ALL, RESOURCE.into())
        };
        assert!(late(&mut state, 0).is_none());
        assert!(state.connections.is_empty());
        assert!(late(&mut state, 1).is_some());
    }

    #[test]
    fn an_access_token_works_for_one_hour_and_one_server() {
        let mut state = State::default();
        let (id, tokens) = connect(&mut state);
        let found = |now, token: &str, resource| state.identify(now, token, resource).is_some();
        assert!(found(ACCESS_TOKEN_LIFE - 1, &tokens.access, RESOURCE));
        assert!(!found(ACCESS_TOKEN_LIFE, &tokens.access, RESOURCE));
        assert!(!found(0, &tokens.access, "http://100.64.0.1:7718/mcp"));
        for wrong in ["", ".", &id, &format!("{id}."), &tokens.refresh] {
            assert!(!found(0, wrong, RESOURCE), "{wrong}");
        }
    }

    #[test]
    fn a_refresh_token_works_once_and_its_reuse_ends_the_connection() {
        let mut state = State::default();
        let (id, first) = connect(&mut state);
        let refresh = |state: &mut State, token: &str, client: &str, resource: &str| {
            state.refresh(1, token, client, resource)
        };
        for (client, resource) in [("other", RESOURCE), ("app", "http://other/mcp")] {
            let refused = refresh(&mut state, &first.refresh, client, resource);
            assert_eq!(refused.err(), Some(RefreshError::Invalid));
        }
        let second = refresh(&mut state, &first.refresh, "app", RESOURCE)
            .ok()
            .unwrap();
        assert!(state.identify(1, &first.access, RESOURCE).is_none());
        let third = refresh(&mut state, &second.refresh, "app", RESOURCE)
            .ok()
            .unwrap();
        assert!(state.identify(1, &third.access, RESOURCE).is_some());
        // Knowing only the ID is not enough to end somebody's connection.
        let guess = format!("{id}.guess.guess");
        let refused = refresh(&mut state, &guess, "app", RESOURCE);
        assert_eq!(refused.err(), Some(RefreshError::Invalid));
        // Not just the previous token: any old one.
        let reused = refresh(&mut state, &first.refresh, "app", RESOURCE);
        assert!(matches!(reused, Err(RefreshError::Reused { .. })));
        assert!(state.identify(1, &third.access, RESOURCE).is_none());
        let after = refresh(&mut state, &third.refresh, "app", RESOURCE);
        assert_eq!(after.err(), Some(RefreshError::Invalid));
    }

    #[test]
    fn a_refresh_token_expires_when_unused() {
        let mut state = State::default();
        let (_, tokens) = connect(&mut state);
        let late = state.refresh(REFRESH_TOKEN_LIFE, &tokens.refresh, "app", RESOURCE);
        assert_eq!(late.err(), Some(RefreshError::Invalid));
        assert!(state.connections.is_empty());
    }

    #[test]
    fn one_of_many_simultaneous_refreshes_wins() {
        let store = temporary();
        let tokens = store.update(|s| connect(s).1).unwrap();
        let wins: usize = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        let store = Store::open(store.dir()).unwrap();
                        let result =
                            store.update(|s| s.refresh(1, &tokens.refresh, "app", RESOURCE));
                        usize::from(result.unwrap().is_ok())
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).sum()
        });
        assert_eq!(wins, 1);
    }

    #[test]
    fn registrations_cannot_pile_up_or_push_out_an_app_in_use() {
        let mut state = State::default();
        let client = |created, from| Registered {
            name: "App".into(),
            redirect_uris: vec![],
            created,
            device: device(from),
        };
        let connected = state.register(0, client(0, 1)).unwrap();
        let resource = RESOURCE.to_owned();
        state.connect(0, "App".into(), connected.clone(), Rights::ALL, resource);
        // One device alone reaches its own limit, and the others are not affected.
        let new = state.register(0, client(0, 1)).unwrap();
        while state.register(0, client(0, 2)).is_ok() {}
        assert_eq!(state.clients.len(), 2 + NEW_CLIENTS_FROM_ONE_DEVICE);
        for n in 3..=250 {
            let _ = state.register(0, client(0, n));
        }
        assert!(state.clients.contains_key(&new), "a login may be going on");
        assert_eq!(state.clients.len(), 1 + MAX_CLIENTS);
        let now = APPROVAL_LIFE;
        state.register(now, client(now, 1)).unwrap();
        assert_eq!(state.clients.len(), 1 + MAX_CLIENTS);
        assert!(state.clients.contains_key(&connected));
    }

    #[test]
    fn a_take_without_the_lock_lasts_until_control_is_returned() {
        let store = temporary();
        let rules = crate::cli::rules::Rules::in_folder(store.dir().to_owned());
        let now = || {
            let state = store.read().unwrap();
            let seen = (state.takes(), state.is_taken());
            assert_eq!(rules.takes().unwrap(), seen);
            seen
        };
        let give = || store.give(&store.known()?);
        let first = store.take().unwrap().count.unwrap();
        give().unwrap();
        let older = fs::read(store.file()).unwrap();
        let lock = store.lock(true).unwrap();
        let taken = store.take().unwrap();
        assert!(taken.is_new && taken.trouble.is_some());
        assert_eq!((taken.count, now()), (Some(first + 1), (first + 1, true)));
        assert!(give().is_err());
        // Whoever kept the lock saves what it had read before.
        store.replace(STATE, &older).unwrap();
        drop(lock);
        assert_eq!(now(), (first + 1, true));
        store.update(State::forget_asking).unwrap();
        assert_eq!(now(), (first + 1, true));

        // This one only knows of the first take.
        let known = store.known().unwrap();
        store.take_by_mark(Error::Invalid("again".into())).unwrap();
        let why = store.give(&known).unwrap_err().to_string();
        assert!(why.contains("again meanwhile"), "{why}");
        assert_eq!(now(), (first + 2, true));
        assert!(give().unwrap());
        assert_eq!(now(), (first + 2, false));
        assert!(!give().unwrap());
        let last = store.take().unwrap().count.unwrap();
        assert!(last > first + 2);
        assert_eq!(now(), (last, true));
        // Older versions can read it again.
        assert!(
            !fs::read_to_string(store.file())
                .unwrap()
                .contains("counted")
        );

        // It is not lost with the state either.
        fs::write(store.file(), "{").unwrap();
        let taken = store.take().unwrap();
        assert!(taken.count.is_none());
        assert!(store.read().is_err() && rules.takes().is_err());
        fs::remove_file(store.file()).unwrap();
        assert_eq!(rules.takes().unwrap(), (1, true));
        Store::open(store.dir()).unwrap();
        assert_eq!(now(), (1, true));
        assert!(give().unwrap());
        assert_eq!(now(), (1, false));
    }

    /// While `ohand give` waits, or after it was suspended.
    #[test]
    fn returning_control_does_not_end_a_take_that_came_later() {
        let store = temporary();
        for has_control in [true, false] {
            if has_control {
                store.take().unwrap();
            }
            let known = store.known().unwrap();
            assert!(store.take().unwrap().trouble.is_none());
            assert!(store.give(&known).is_err());
            assert!(store.read().unwrap().is_taken());
            // The next one knows of it.
            assert!(store.give(&store.known().unwrap()).unwrap());
            assert!(!store.read().unwrap().is_taken());
        }
        // Somebody else returned it already.
        store.take().unwrap();
        let known = store.known().unwrap();
        store.take_by_mark(Error::Invalid("x".into())).unwrap();
        assert!(store.give(&store.known().unwrap()).unwrap());
        assert!(!store.give(&known).unwrap());
    }

    #[test]
    fn what_cannot_be_deleted_is_named() {
        let store = temporary();
        let folder = store.dir().join(Marks::FOLDER).join("folder");
        fs::create_dir_all(&folder).unwrap();
        assert!(store.read().unwrap().is_taken());
        let why = store.give(&store.known().unwrap()).unwrap_err().to_string();
        assert!(why.contains(&*folder.to_string_lossy()), "{why}");
        fs::remove_dir(&folder).unwrap();
        store.give(&store.known().unwrap()).unwrap();
        assert!(!store.read().unwrap().is_taken());

        // When nobody can tell, every input is refused.
        let taken = store.dir().join(Marks::FOLDER);
        fs::remove_dir(&taken).unwrap();
        fs::write(&taken, "").unwrap();
        assert!(store.read().is_err());
        let why = Error::Invalid("why".into());
        let why = super::super::handover::not_taken(store.dir(), &why).to_string();
        assert!(why.contains("agents can send no input now"), "{why}");
    }

    /// For a person: `cargo test --release --lib how_long_a_look -- --ignored --nocapture`
    #[test]
    #[ignore = "checks nothing"]
    fn how_long_a_look_at_the_state_takes() {
        let store = temporary();
        let rules = crate::cli::rules::Rules::in_folder(store.dir().to_owned());
        for marks in [0, 1, 10] {
            for _ in 0..marks {
                store.take_by_mark(Error::Invalid("busy".into())).unwrap();
            }
            let time = |look: &dyn Fn()| {
                let mut all: Vec<_> = (0..5000)
                    .map(|_| {
                        let begin = Instant::now();
                        look();
                        begin.elapsed()
                    })
                    .collect();
                all.sort();
                (all[2500], all[4950])
            };
            println!(
                "{marks} more marks, half and 99%: only the file {:?}, server {:?}, commands {:?}",
                time(&|| drop(store.parse(store.whole(STATE)).unwrap())),
                time(&|| drop(store.read().unwrap())),
                time(&|| assert!(rules.takes().is_ok())),
            );
        }
    }

    #[test]
    fn secrets_are_not_on_disk() {
        let store = temporary();
        let tokens = store.update(|s| connect(s).1).unwrap();
        let data = fs::read_to_string(store.file()).unwrap();
        for token in [&tokens.access, &tokens.refresh] {
            for part in token.split('.').skip(1) {
                assert!(!data.contains(part));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_missing_state_is_checked_under_the_lock() {
        let store = temporary();
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let data = Store::check_missing(store.dir(), missing()).unwrap();
        assert_eq!(data, fs::read(store.file()).unwrap());
        fs::remove_file(store.file()).unwrap();
        let lock = store.lock(true).unwrap();
        let rules = crate::cli::rules::Rules::in_folder(store.dir().to_owned());
        let why = store.read().unwrap_err().to_string();
        assert!(
            why.contains("Try again") && !why.contains("delete"),
            "{why}"
        );
        assert!(store.known().is_err());
        assert!(rules.read().is_err());
        drop(lock);
        assert!(rules.read().is_ok());
        assert_eq!(
            store.whole(STATE).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn a_damaged_or_missing_file_refuses_instead_of_starting_over() {
        let store = temporary();
        store.update(|s| s.taken = true).unwrap();
        fs::write(store.file(), "{").unwrap();
        let why = store.read().unwrap_err().to_string();
        assert!(
            why.contains("damaged") && why.contains("delete it"),
            "{why}"
        );
        assert!(store.update(|s| s.taken = false).is_err());
        assert!(Store::open(store.dir()).is_err());
        fs::remove_file(store.file()).unwrap();
        assert!(store.read().is_err());
    }

    #[test]
    fn a_setting_that_was_removed_is_read_and_dropped() {
        let store = temporary();
        let mut old: serde_json::Value =
            serde_json::from_slice(&fs::read(store.file()).unwrap()).unwrap();
        for value in [true, false] {
            old["trust_captures"] = value.into();
            fs::write(store.file(), old.to_string()).unwrap();
            assert!(!store.read().unwrap().taken);
        }
        store.update(|s| s.taken = true).unwrap();
        let new = fs::read_to_string(store.file()).unwrap();
        assert!(!new.contains("trust_captures"));
        assert!(store.read().unwrap().taken);
    }

    #[test]
    fn a_file_from_before_the_takes_were_counted_is_read() {
        let store = temporary();
        let good: serde_json::Value =
            serde_json::from_slice(&fs::read(store.file()).unwrap()).unwrap();
        for taken in [true, false] {
            let mut old = good.clone();
            old["paused"] = taken.into();
            old.as_object_mut().unwrap().remove("pauses");
            fs::write(store.file(), old.to_string()).unwrap();
            // As the server opens it and as the commands read it.
            let state = Store::open(store.dir()).unwrap().read().unwrap();
            assert_eq!((state.taken, state.takes), (taken, 0));
            let rules = crate::cli::rules::Rules::in_folder(store.dir().to_owned());
            assert_eq!(rules.read().unwrap().paused, taken);
            assert_eq!(rules.permit().is_err(), taken);
        }
        // Who has control is never guessed.
        for missing in ["paused", "protected", "generation"] {
            let mut bad = good.clone();
            bad.as_object_mut().unwrap().remove(missing);
            fs::write(store.file(), bad.to_string()).unwrap();
            assert!(store.read().is_err(), "{missing}");
        }
        let mut bad = good.clone();
        bad["pauses"] = "many".into();
        fs::write(store.file(), bad.to_string()).unwrap();
        assert!(store.read().is_err());
    }

    #[test]
    fn scopes_are_strict() {
        assert_eq!(
            Rights::parse("iphone.control iphone.read"),
            Some(Rights::ALL)
        );
        for bad in ["", "iphone.admin", "iphone.read admin", "IPHONE.READ"] {
            assert_eq!(Rights::parse(bad), None, "{bad}");
        }
    }
}
