//! What must survive a restart: connections, wrong pairing codes, pausing and
//! protected apps.
//!
//! The server and the local commands share one file, so a command takes effect
//! at the server's next look. Being able to write the file is what makes someone
//! the owner; nothing on the network can. When the file cannot be read, every
//! request is refused.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::private;
use crate::phone::{Error, Result};

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
pub const ACCESS_TOKEN_LIFE: u64 = HOUR;
/// An agent that stays away this long has to be connected again.
const REFRESH_TOKEN_LIFE: u64 = 30 * DAY;
pub const PAIRING_CODE_LIFE: u64 = 5 * MINUTE;
/// This many wrong codes in a row block pairing: for a minute, then two, four...
const TRIES: u32 = 3;
const LONGEST_BLOCK: u64 = DAY;
/// Registering needs no permission, so it must not fill the disk.
const MAX_CLIENTS: usize = 100;

/// Apps that are protected until the owner removes them.
const RECOMMENDED: &[&str] = &[
    // Passwords and settings
    "com.apple.Passwords",
    "com.apple.Preferences",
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

/// An app that registered itself at `/register`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Registered {
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub created: u64,
}

/// One agent the owner let in. Tokens are kept as hashes only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub name: String,
    pub client_id: String,
    pub rights: Rights,
    /// The one MCP endpoint its tokens are good for.
    pub resource: String,
    pub created: u64,
    access: String,
    access_until: u64,
    /// Part of every refresh token of this connection, however old. With the
    /// wrong `refresh` part it proves that an old token was used again.
    family: String,
    refresh: String,
    refresh_until: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
struct Pairing {
    code: Option<PairingCode>,
    /// In a row, across codes and restarts.
    wrong: u32,
    blocked_until: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct PairingCode {
    salt: String,
    hash: String,
    until: u64,
}

#[derive(Debug, PartialEq)]
pub enum CodeError {
    /// The owner did not ask for a code, or it is used up or too old.
    None,
    Wrong,
    /// Seconds left.
    Blocked(u64),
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
    pub paused: bool,
    /// See [`crate::control::HiddenApp::TrustCapture`].
    #[serde(default)]
    pub trust_captures: bool,
    pub protected: BTreeSet<String>,
    pairing: Pairing,
    pub clients: BTreeMap<String, Registered>,
    pub connections: BTreeMap<String, Connection>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: 1,
            paused: false,
            trust_captures: false,
            protected: RECOMMENDED.iter().map(|id| (*id).to_owned()).collect(),
            pairing: Pairing::default(),
            clients: BTreeMap::new(),
            connections: BTreeMap::new(),
        }
    }
}

impl State {
    /// A new pairing code, which replaces the last one. The error is how many
    /// seconds pairing stays blocked.
    pub fn new_code(&mut self, now: u64) -> std::result::Result<String, u64> {
        if let Some(left) = self.pairing.blocked_until.checked_sub(now)
            && left > 0
        {
            return Err(left);
        }
        let code = six_digits();
        let salt = secret();
        self.pairing.code = Some(PairingCode {
            hash: hash(&format!("{salt}{code}")),
            salt,
            until: now + PAIRING_CODE_LIFE,
        });
        Ok(code)
    }

    /// Uses the code up. The caller must save the state before it answers.
    pub fn use_code(&mut self, now: u64, given: &str) -> std::result::Result<(), CodeError> {
        let pairing = &mut self.pairing;
        if pairing.blocked_until > now {
            return Err(CodeError::Blocked(pairing.blocked_until - now));
        }
        let Some(code) = pairing.code.take_if(|code| code.until > now) else {
            pairing.code = None;
            return Err(CodeError::None);
        };
        if same(&hash(&format!("{}{given}", code.salt)), &code.hash) {
            pairing.wrong = 0;
            return Ok(());
        }
        pairing.wrong = pairing.wrong.saturating_add(1);
        if pairing.wrong.is_multiple_of(TRIES) {
            let doublings = (pairing.wrong / TRIES - 1).min(20);
            pairing.blocked_until = now + (MINUTE << doublings).min(LONGEST_BLOCK);
        } else {
            pairing.code = Some(code);
        }
        Err(CodeError::Wrong)
    }

    pub fn register(&mut self, client: Registered) -> String {
        let used: BTreeSet<&str> = self
            .connections
            .values()
            .map(|c| c.client_id.as_str())
            .collect();
        let mut unused: Vec<(u64, String)> = self
            .clients
            .iter()
            .filter(|(id, _)| !used.contains(id.as_str()))
            .map(|(id, client)| (client.created, id.clone()))
            .collect();
        unused.sort();
        let excess = (unused.len() + 1).saturating_sub(MAX_CLIENTS);
        for (_, id) in unused.into_iter().take(excess) {
            self.clients.remove(&id);
        }
        let id = format!("ohand-{}", short_id(16));
        self.clients.insert(id.clone(), client);
        id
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
            if !self.connections.contains_key(&id) {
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

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("this computer has no source of randomness");
    bytes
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

/// The state on disk. Clones share the clock.
#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
    /// Only tests move it.
    ahead: Arc<AtomicU64>,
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
        private::secure_dir(dir).map_err(|e| broken("secure the folder", &e))?;
        let store = Self {
            dir: dir.to_owned(),
            ahead: Arc::default(),
        };
        let _lock = store.lock(true)?;
        if !store.file().exists() {
            store.write(&State::default())?;
        }
        store.load()?;
        Ok(store)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Seconds since 1970.
    pub fn now(&self) -> u64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        now.map_or(0, |d| d.as_secs()) + self.ahead.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub fn wait(&self, seconds: u64) {
        self.ahead.fetch_add(seconds, Ordering::SeqCst);
    }

    pub fn read(&self) -> Result<State> {
        let _lock = self.lock(false)?;
        self.load()
    }

    /// Change the state. Nothing else can change it in between, and it is on
    /// disk when this returns.
    pub fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> Result<T> {
        let _lock = self.lock(true)?;
        let before = self.load()?;
        let mut state = before.clone();
        let result = change(&mut state);
        if state != before {
            self.write(&state)?;
        }
        Ok(result)
    }

    /// Held until the file is dropped.
    pub fn lock(&self, exclusive: bool) -> Result<fs::File> {
        let file = private::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join("lock"))
            .and_then(|file| {
                if exclusive {
                    file.lock()?;
                } else {
                    file.lock_shared()?;
                }
                Ok(file)
            });
        file.map_err(|e| broken("lock the state", &e))
    }

    fn file(&self) -> PathBuf {
        self.dir.join("state.json")
    }

    fn load(&self) -> Result<State> {
        let data = fs::read(self.file()).map_err(|e| broken("read the state", &e))?;
        serde_json::from_slice(&data).map_err(|_| {
            // Starting over would unpause and forget wrong codes.
            Error::Invalid(format!(
                "{} is damaged. Everything is refused until you delete it, which disconnects \
                 every agent",
                self.file().display()
            ))
        })
    }

    fn write(&self, state: &State) -> Result<()> {
        let save = || {
            let data = serde_json::to_vec_pretty(state)?;
            let new = self.dir.join("state.new");
            let mut file = private::options()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&new)?;
            file.write_all(&data)?;
            file.sync_all()?;
            drop(file);
            fs::rename(new, self.file())
        };
        save().map_err(|e: io::Error| broken("save the state", &e))
    }
}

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

    #[test]
    fn a_pairing_code_works_once() {
        let mut state = State::default();
        assert_eq!(state.use_code(0, "000000"), Err(CodeError::None));
        let code = state.new_code(0).unwrap();
        assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(state.use_code(0, &code), Ok(()));
        assert_eq!(state.use_code(0, &code), Err(CodeError::None));
    }

    #[test]
    fn a_pairing_code_expires_and_is_replaced() {
        let mut state = State::default();
        let old = state.new_code(0).unwrap();
        assert_eq!(
            state.use_code(PAIRING_CODE_LIFE, &old),
            Err(CodeError::None)
        );
        let old = state.new_code(0).unwrap();
        let new = loop {
            let new = state.new_code(0).unwrap();
            if new != old {
                break new;
            }
        };
        assert_eq!(state.use_code(0, &old), Err(CodeError::Wrong));
        assert_eq!(state.use_code(0, &new), Ok(()));
    }

    #[test]
    fn wrong_codes_block_longer_each_time_even_after_a_restart() {
        let store = temporary();
        let mut now = 0;
        for minutes in [1, 2, 4, 8] {
            let code = store.update(|s| s.new_code(now)).unwrap().unwrap();
            for _ in 0..TRIES {
                let wrong = store.update(|s| s.use_code(now, "wrong")).unwrap();
                assert_eq!(wrong, Err(CodeError::Wrong));
            }
            // A new process reads the same folder.
            let store = Store::open(store.dir()).unwrap();
            let blocked = Err(CodeError::Blocked(minutes * MINUTE));
            assert_eq!(store.update(|s| s.use_code(now, &code)).unwrap(), blocked);
            assert_eq!(
                store.update(|s| s.new_code(now)).unwrap(),
                Err(minutes * MINUTE)
            );
            now += minutes * MINUTE;
            // The code that was being guessed is gone.
            let gone = store.update(|s| s.use_code(now, &code)).unwrap();
            assert_eq!(gone, Err(CodeError::None));
        }
        let mut state = State::default();
        state.pairing.wrong = TRIES * 1000 - 1;
        state.new_code(0).unwrap();
        assert_eq!(state.use_code(0, "wrong"), Err(CodeError::Wrong));
        assert_eq!(state.pairing.blocked_until, LONGEST_BLOCK);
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
    fn registrations_cannot_pile_up_or_push_out_a_connected_app() {
        let mut state = State::default();
        let client = |created| Registered {
            name: "App".into(),
            redirect_uris: vec![],
            created,
        };
        let connected = state.register(client(0));
        let resource = RESOURCE.to_owned();
        state.connect(0, "App".into(), connected.clone(), Rights::ALL, resource);
        for n in 1..=3 * MAX_CLIENTS {
            state.register(client(n as u64));
        }
        assert!(state.clients.contains_key(&connected));
        assert_eq!(state.clients.len(), MAX_CLIENTS + 1);
    }

    #[test]
    fn secrets_are_not_on_disk() {
        let store = temporary();
        let code = store.update(|s| s.new_code(0)).unwrap().unwrap();
        let tokens = store.update(|s| connect(s).1).unwrap();
        let data = fs::read_to_string(store.file()).unwrap();
        assert!(!data.contains(&format!("\"{code}\"")));
        for token in [&tokens.access, &tokens.refresh] {
            for part in token.split('.').skip(1) {
                assert!(!data.contains(part));
            }
        }
    }

    #[test]
    fn a_damaged_or_missing_file_refuses_instead_of_starting_over() {
        let store = temporary();
        store.update(|s| s.paused = true).unwrap();
        fs::write(store.file(), "{").unwrap();
        assert!(store.read().is_err());
        assert!(store.update(|s| s.paused = false).is_err());
        assert!(Store::open(store.dir()).is_err());
        fs::remove_file(store.file()).unwrap();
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
