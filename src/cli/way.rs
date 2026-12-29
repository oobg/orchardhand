//! How this computer reaches the iPhone, as Tailscale on this computer tells it.
//! That is only a look at this computer, and nothing is sent to the iPhone.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    net::IpAddr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{MapAccess, SeqAccess, Visitor},
};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    time::{Instant, timeout_at},
};

use super::{session, setup::words::Language};
use crate::serve::tailnet;

/// It answers from memory, so anything longer means that it hangs.
const LIMIT: Duration = Duration::from_secs(2);
/// When nothing works without the answer. A busy computer starts programs slowly.
const LIMIT_ONCE: Duration = Duration::from_secs(10);
/// As long as a name can be in DNS.
const LONGEST_NAME: usize = 63;

/// For whoever waits long. Tailscale begins with a relay and looks for a direct way
/// then, so this is not worth a word at once:
/// <https://tailscale.com/docs/reference/connection-types>
pub const THROUGH_RELAY: &str = "The connection through a Tailscale relay can be slow. Try putting \
    the iPhone and this computer on the same Wi-Fi.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Direct,
    /// Through a relay, which is slower.
    Relay,
    /// Through the user's proxy. What comes behind that is not known.
    Proxy,
    Cable,
    Runner,
}

/// The iPhone in the list of Tailscale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Peer {
    #[default]
    Unknown,
    /// No device has the address.
    Missing,
    Offline,
    Online,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Way {
    pub peer: Peer,
    pub kind: Option<Kind>,
}

/// Only what is needed. The rest names devices and people.
#[derive(Deserialize)]
struct Status {
    #[serde(rename = "BackendState")]
    state: String,
    #[serde(rename = "Self")]
    this: Option<Entry>,
    #[serde(rename = "Peer")]
    peers: Option<HashMap<String, Entry>>,
    #[serde(rename = "User")]
    users: Option<HashMap<u64, User>>,
    #[serde(rename = "CurrentTailnet")]
    tailnet: Option<Named>,
}

#[derive(Deserialize)]
struct User {
    #[serde(rename = "LoginName", default)]
    login: String,
}

#[derive(Deserialize)]
struct Named {
    #[serde(rename = "MagicDNSEnabled", default)]
    has_names: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Entry {
    /// The name in the tailnet, and never the one that the device gives itself.
    #[serde(rename = "DNSName", default)]
    name: String,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(rename = "TailscaleIPs", default)]
    addresses: Option<Vec<IpAddr>>,
    #[serde(rename = "OS", default)]
    system: String,
    #[serde(rename = "UserID", default)]
    owner: Option<u64>,
    online: Option<bool>,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    cur_addr: String,
    #[serde(default)]
    relay: String,
    #[serde(default)]
    peer_relay: String,
    /// The networks behind it. What comes from there can look as if it came from the
    /// device: <https://tailscale.com/kb/1019/subnets>
    #[serde(default)]
    primary_routes: Option<Vec<String>>,
    #[serde(default)]
    exit_node_option: bool,
}

/// Everything stays unknown when there is no Tailscale command here, or when it
/// says something else than expected.
pub async fn find(host: IpAddr) -> Way {
    read(ask_any(LIMIT).await.ok(), host)
}

/// What Tailscale on this computer says about all iPhones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tailnet {
    /// There is no Tailscale command here, or it says something else than expected.
    Unknown,
    /// An ambiguous or refused lookup must stop even a saved connection attempt.
    Unclear,
    /// Turned off, or not logged in.
    Off,
    /// Also iPads, because Tailscale gives both the same name.
    On(Vec<Iphone>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Iphone {
    /// For the owner, who gave it or sees it in Tailscale. It proves nothing.
    pub name: String,
    pub address: IpAddr,
    pub online: bool,
    /// Tailscale identifies the same owner for this computer and the iPhone.
    pub is_own: bool,
}

pub async fn tailnet() -> Tailnet {
    iphones(None).await
}

/// For `use`, check the requested name before dropping peers with no IPv4 address.
pub(super) async fn iphones(wanted: Option<&str>) -> Tailnet {
    match ask_any(LIMIT_ONCE).await {
        Err(Failure::Stop) => Tailnet::Unclear,
        result => read_iphones(result.ok(), wanted),
    }
}

fn read_iphones(status: Option<Status>, wanted: Option<&str>) -> Tailnet {
    let Some(status) = status else {
        return Tailnet::Unknown;
    };
    if status.state != "Running" {
        return Tailnet::Off;
    }
    let owner = status.this.and_then(|this| this.owner);
    let peers = status.peers.unwrap_or_default();
    let mut iphones = Vec::new();
    for peer in peers.into_values().filter(|peer| peer.system == "iOS") {
        let short = peer.name.split('.').next().unwrap_or_default();
        let name = shown(short);
        let mut addresses = peer.addresses.into_iter().flatten().filter(IpAddr::is_ipv4);
        let address = addresses.next();
        // Neither a name changed for display nor an incomplete namesake can
        // establish a unique match. Never choose between two IPv4 addresses.
        if wanted.is_some_and(|wanted| name.eq_ignore_ascii_case(wanted))
            && (short != name || address.is_none() || addresses.next().is_some())
        {
            return Tailnet::Unclear;
        }
        let Some(address) = address else { continue };
        iphones.push(Iphone {
            name: if name.is_empty() {
                address.to_string()
            } else {
                name
            },
            address,
            online: peer.online != Some(false),
            is_own: owner.is_some() && peer.owner == owner,
        });
    }
    iphones.sort_by_key(|iphone| iphone.address);
    Tailnet::On(iphones)
}

/// The names of this computer that other devices in the tailnet can use, the short
/// one last. None when Tailscale does not say.
pub async fn own_names() -> Vec<String> {
    read_names(ask_any(LIMIT).await.ok())
}

fn read_names(status: Option<Status>) -> Vec<String> {
    let Some(status) = status else {
        return Vec::new();
    };
    let has_names = status.tailnet.is_some_and(|tailnet| tailnet.has_names);
    let name = status.this.filter(|_| has_names).map(|this| this.name);
    let name = name.unwrap_or_default().to_ascii_lowercase();
    let valid = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.');
    let name = name.trim_end_matches('.');
    match name.split_once('.') {
        Some((short, _)) if !short.is_empty() && name.chars().all(valid) => {
            vec![name.to_owned(), short.to_owned()]
        }
        _ => Vec::new(),
    }
}

/// A device, for the owner to read. It is what Tailscale says, and proves nothing.
/// Agents never hear it, and it is in no log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Device {
    /// Or a proxy on it that hides who is behind.
    This,
    Own(String),
    /// Its name and the login of whoever it belongs to.
    Of(String, String),
    Tagged(String),
    /// It passes on what others send, so it may be one of them.
    Between(Box<Self>),
    Unknown(IpAddr),
}

impl fmt::Display for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::This => write!(f, "this computer or a proxy on it"),
            Self::Own(name) => write!(f, "{}", shown(name)),
            Self::Of(name, user) => {
                write!(f, "{}, which belongs to {}", shown(name), shown(user))
            }
            Self::Tagged(name) => write!(f, "{}, a tagged device", shown(name)),
            Self::Between(device) => write!(f, "{device}, or a device behind it"),
            Self::Unknown(ip) => write!(f, "{ip} (Tailscale does not say whose it is)"),
        }
    }
}

impl Device {
    /// For a sentence of [`words`](super::setup::words), before `에서`.
    pub fn told_in(&self, language: Language) -> String {
        if language == Language::English {
            return self.to_string();
        }
        match self {
            Self::This => "이 컴퓨터 또는 그 안의 프록시".into(),
            Self::Own(name) => shown(name),
            Self::Of(name, user) => format!("{}의 기기 {}", shown(user), shown(name)),
            Self::Tagged(name) => format!("태그가 붙은 기기 {}", shown(name)),
            Self::Between(device) => {
                format!("{} 또는 그 뒤에 있는 기기", device.told_in(language))
            }
            Self::Unknown(ip) => format!("누구의 것인지 알 수 없는 기기 {ip}"),
        }
    }
}

/// Others chose these names. So nothing stays that moves the cursor or turns text
/// around, and nobody can fill the screen.
fn shown(name: &str) -> String {
    let mut name = session::shown(name);
    if let Some((end, _)) = name.char_indices().nth(LONGEST_NAME) {
        name.truncate(end);
        name.push('…');
    }
    name
}

/// Which devices these are. Asks nobody when none of them is an address of Tailscale.
pub async fn devices(addresses: &[IpAddr]) -> Vec<Device> {
    let status = match addresses.iter().any(|ip| tailnet::in_range(*ip)) {
        false => None,
        true => ask_any(LIMIT).await.ok(),
    };
    let device = |ip: &IpAddr| {
        let known = status.as_ref().and_then(|status| read_device(status, *ip));
        known.unwrap_or(Device::Unknown(*ip))
    };
    addresses.iter().map(device).collect()
}

/// A computer that belongs to the owner of this one, by the name and the login that
/// Tailscale has for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Computer {
    pub name: String,
    pub owner: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whose {
    Own(Computer),
    /// Of someone else, no computer, or it is not sure that what comes from this address
    /// comes from that computer: this computer itself may be a proxy, and some devices
    /// pass on what others send.
    Other,
    /// Tailscale does not say it now.
    Unknown,
}

pub async fn whose(ip: IpAddr) -> Whose {
    let status = ask_any(LIMIT).await.ok();
    let whose = status.and_then(|status| read_whose(&status, ip));
    whose.unwrap_or(Whose::Unknown)
}

fn read_whose(status: &Status, ip: IpAddr) -> Option<Whose> {
    let Device::Own(name) = read_device(status, ip)? else {
        return Some(Whose::Other);
    };
    let has_it = |entry: &&Entry| entry.addresses.iter().flatten().any(|own| *own == ip);
    let entry = status.peers.as_ref()?.values().find(has_it)?;
    let is_computer = ["macos", "windows", "linux"].contains(&&*entry.system.to_lowercase());
    // The owner reads it, so nothing that can look like something else.
    let is_plain = name.len() <= 63 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !is_computer || !is_plain {
        return Some(Whose::Other);
    }
    let user = status.users.as_ref()?.get(&entry.owner?)?;
    let owner: String = user.login.chars().filter(char::is_ascii_graphic).collect();
    let owner = shown(&owner);
    Some(Whose::Own(Computer { name, owner }))
}

fn read_device(status: &Status, ip: IpAddr) -> Option<Device> {
    let has_it = |entry: &&Entry| entry.addresses.iter().flatten().any(|own| *own == ip);
    if status.this.as_ref().filter(has_it).is_some() {
        return Some(Device::This);
    }
    let found = status.peers.as_ref()?.values().find(has_it)?;
    let name = found.name.split('.').next().unwrap_or_default().to_owned();
    if shown(&name).is_empty() {
        return None;
    }
    let device = if found.tags.iter().flatten().next().is_some() {
        Device::Tagged(name)
    } else if found.owner.is_some() && found.owner == status.this.as_ref()?.owner {
        Device::Own(name)
    } else {
        let user = status.users.as_ref()?.get(&found.owner?);
        let user = user.map(|user| user.login.clone());
        let user = user.filter(|login| !shown(login).is_empty());
        Device::Of(name, user.unwrap_or_else(|| "someone else".into()))
    };
    let passes_on = found.exit_node_option || found.primary_routes.iter().flatten().count() > 0;
    Some(match passes_on {
        true => Device::Between(device.into()),
        false => device,
    })
}

/// The installed app, only if the command does not already point to it.
fn other_program() -> Option<PathBuf> {
    let app = if cfg!(target_os = "macos") {
        Some("/Applications/Tailscale.app/Contents/MacOS/Tailscale".into())
    } else if cfg!(windows) {
        std::env::var_os("ProgramFiles")
            .map(|folder| Path::new(&folder).join("Tailscale").join("tailscale.exe"))
    } else {
        None
    };
    let app = app.filter(|path| path.is_absolute() && path.is_file())?;
    let target = app.canonicalize().ok()?;
    // Check for a duplicate only. Keep executable search in Command.
    let beside = std::env::current_exe()
        .ok()
        .filter(|_| cfg!(windows))
        .map(|exe| exe.with_file_name("tailscale.exe"));
    let folders = std::env::var_os("PATH").unwrap_or_default();
    let name = format!("tailscale{}", std::env::consts::EXE_SUFFIX);
    let first = beside
        .into_iter()
        .chain(std::env::split_paths(&folders).map(|p| p.join(&name)))
        .find(|file| file.is_file());
    if first.and_then(|file| file.canonicalize().ok()).as_ref() == Some(&target) {
        return None;
    }
    Some(app)
}

enum Failure {
    Retry,
    Stop,
}

async fn ask_any(limit: Duration) -> Result<Status, Failure> {
    let start = Instant::now();
    lookup(start, limit, other_program(), ask).await
}

async fn lookup(
    start: Instant,
    limit: Duration,
    other: Option<PathBuf>,
    run: impl AsyncFn(&Path, Instant) -> Result<Status, Failure>,
) -> Result<Status, Failure> {
    let end = start + limit;
    let first = if other.is_some() {
        end - limit / 2
    } else {
        end
    };
    match run(Path::new("tailscale"), first).await {
        Err(Failure::Retry) => run(&other.ok_or(Failure::Retry)?, end).await,
        result => result,
    }
}

async fn ask(program: &Path, end: Instant) -> Result<Status, Failure> {
    if Instant::now() >= end {
        return Err(Failure::Stop);
    }
    let mut child = Command::new(program)
        .args(["status", "--json"])
        // The app of macOS is its own command line, and must not open a window.
        .env("TAILSCALE_BE_CLI", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::PermissionDenied => Failure::Stop,
            _ => Failure::Retry,
        })?;
    let mut out = child.stdout.take().ok_or(Failure::Stop)?;
    let mut err = child.stderr.take().ok_or(Failure::Stop)?;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let read = async {
        tokio::try_join!(
            child.wait(),
            out.read_to_end(&mut stdout),
            err.read_to_end(&mut stderr)
        )
    };
    match timeout_at(end, read).await {
        Ok(Ok((exit, _, _))) if Instant::now() < end => answer(&stdout, &stderr, exit.code()),
        // A command that already reported a refusal can hang too.
        Err(_) if stdout.is_empty() && stderr.is_empty() => Err(Failure::Retry),
        _ => Err(Failure::Stop),
    }
}

// Check decoded keys before deserializing any maps. A repeated peer could
// otherwise replace the one the owner meant. Each object has its own keys.
struct UniqueKeys;

impl<'de> Deserialize<'de> for UniqueKeys {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        from.deserialize_any(Self)
    }
}

impl<'de> Visitor<'de> for UniqueKeys {
    type Value = Self;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON with unique keys")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self, A::Error> {
        let mut seen = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key) {
                return Err(serde::de::Error::custom("repeated field"));
            }
            map.next_value::<Self>()?;
        }
        Ok(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self, A::Error> {
        while seq.next_element::<Self>()?.is_some() {}
        Ok(self)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(self)
    }
}

fn answer(stdout: &[u8], stderr: &[u8], code: Option<i32>) -> Result<Status, Failure> {
    // Even a failing command can tell us that Tailscale is off.
    let text = stdout.trim_ascii();
    if !text.is_empty() && text != b"{" && serde_json::from_slice::<UniqueKeys>(stdout).is_err() {
        return Err(Failure::Stop);
    }
    if let Ok(status) = serde_json::from_slice(stdout) {
        return Ok(status);
    }
    // Do not try another client after a refusal, including a diagnostic in another language.
    if !stderr.trim_ascii().is_empty() {
        return Err(Failure::Stop);
    }
    // Only a silent success or generic failure counts as an empty reply.
    if text.is_empty() && matches!(code, Some(0 | 1)) {
        return Err(Failure::Retry);
    }
    if code != Some(0) {
        return Err(Failure::Stop);
    }
    // A map would keep only the last occurrence of a repeated field.
    // Accept only empty shapes. A fragment can already contain a refusal.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct EmptyStatus<'a> {
        #[serde(rename = "BackendState", default = "running")]
        state: &'a str,
        #[serde(rename = "Peer", default)]
        _peers: [(); 0],
    }
    fn running() -> &'static str {
        "Running"
    }
    let damaged = matches!(text, b"{" | b"null")
        || serde_json::from_slice::<[(); 0]>(text).is_ok()
        || text.starts_with(b"{")
            && serde_json::from_slice::<EmptyStatus>(text)
                .is_ok_and(|reply| reply.state == "Running");
    Err(if damaged {
        Failure::Retry
    } else {
        Failure::Stop
    })
}

fn read(status: Option<Status>, host: IpAddr) -> Way {
    let Some(status) = status else {
        return Way::default();
    };
    if status.state != "Running" {
        return Way::default();
    }
    let peers = status.peers.unwrap_or_default();
    let has_it = |peer: &&Entry| peer.addresses.iter().flatten().any(|ip| *ip == host);
    let Some(found) = peers.values().find(has_it) else {
        return Way {
            peer: Peer::Missing,
            kind: None,
        };
    };
    Way {
        peer: match found.online {
            Some(true) => Peer::Online,
            Some(false) => Peer::Offline,
            None => Peer::Unknown,
        },
        // Without traffic, the last way says nothing about the next one.
        kind: match found {
            found if !found.active => None,
            found if !found.peer_relay.is_empty() => Some(Kind::Relay),
            found if !found.cur_addr.is_empty() => Some(Kind::Direct),
            found if !found.relay.is_empty() => Some(Kind::Relay),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_second_command_shares_the_deadline_only_after_a_retryable_failure() {
        use std::cell::Cell;

        for limit in [LIMIT, LIMIT_ONCE] {
            for (retry, has_app) in [(true, true), (false, true), (true, false)] {
                let calls = Cell::new(0);
                let start = Instant::now();
                let app = has_app.then(|| PathBuf::from("app"));
                let run = async |path: &Path, end: Instant| {
                    calls.set(calls.get() + 1);
                    if path == Path::new("tailscale") {
                        assert_eq!(end - start, if has_app { limit / 2 } else { limit });
                        tokio::time::sleep_until(end).await;
                        return Err(if retry { Failure::Retry } else { Failure::Stop });
                    }
                    assert_eq!(path, Path::new("app"));
                    assert_eq!(end - start, limit);
                    answer(br#"{"BackendState":"Stopped"}"#, b"", Some(1))
                };
                let found = lookup(start, limit, app, run).await;
                assert_eq!(found.is_ok(), retry && has_app);
                assert_eq!(calls.get(), if retry && has_app { 2 } else { 1 });
            }
        }
    }

    #[test]
    fn keeps_the_first_status_even_when_the_command_fails() {
        for state in ["Running", "Stopped", "NeedsLogin", "Starting"] {
            let said = json!({"BackendState":state,"Peer":null}).to_string();
            assert!(answer(said.as_bytes(), b"warning", Some(1)).is_ok_and(|s| s.state == state));
        }
    }

    #[test]
    fn does_not_retry_a_refusal_or_a_partial_identity() {
        for text in [
            "access denied",
            r#"{"Error":"denied""#,
            r#"{"BackendState":"Stopped","#,
            r#"{"Error":"denied"}"#,
            r#"{"BackendState":"NeedsLogin","Peer":[]}"#,
            r#"{"Self":{"UserID":2},"Peer":[]}"#,
            r#"{"Peer":{"other":{"Online":false}}}"#,
        ] {
            assert!(matches!(
                answer(text.as_bytes(), b"", Some(0)),
                Err(Failure::Stop)
            ));
        }
        assert!(matches!(
            answer(b"", b"denied", Some(1)),
            Err(Failure::Stop)
        ));
        assert!(matches!(answer(b"", b"", Some(5)), Err(Failure::Stop)));
        assert!(matches!(answer(b"{", b"", Some(1)), Err(Failure::Stop)));
    }

    #[test]
    fn duplicate_fields_never_replace_a_state_or_a_device() {
        for (key, first, last) in [
            ("BackendState", r#""Stopped""#, r#""Running""#),
            ("BackendState", r#""NeedsLogin""#, r#""Running""#),
            ("Peer", r#"{"other":{"UserID":2,"Online":false}}"#, "[]"),
        ] {
            for (a, b) in [(first, last), (last, first)] {
                let extra = if key == "Peer" {
                    r#""BackendState":"Running""#
                } else {
                    r#""Peer":[]"#
                };
                let text = format!(r#"{{"{key}":{a},"{key}":{b},{extra}}}"#);
                assert!(matches!(
                    answer(text.as_bytes(), b"", Some(0)),
                    Err(Failure::Stop)
                ));
            }
        }
    }

    #[tokio::test]
    async fn repeated_peer_keys_cannot_select_a_device_or_another_client() {
        use std::cell::Cell;

        for key in ["x", r"\u0078"] {
            for (one, two) in [(1, 2), (2, 1)] {
                let text = format!(
                    r#"{{"BackendState":"Running","Peer":{{"x":{{"UserID":{one}}},"{key}":{{"UserID":{two}}}}}}}"#
                );
                for secondary in [false, true] {
                    let calls = Cell::new(0);
                    let run = async |_: &Path, _: Instant| {
                        calls.set(calls.get() + 1);
                        if secondary && calls.get() == 1 {
                            return answer(b"{}", b"", Some(0));
                        }
                        answer(text.as_bytes(), b"", Some(0))
                    };
                    let result = lookup(Instant::now(), LIMIT, Some("app".into()), run).await;
                    assert!(matches!(result, Err(Failure::Stop)));
                    assert_eq!(calls.get(), if secondary { 2 } else { 1 });
                }
            }
        }
    }

    #[test]
    fn status_fields_are_unique_in_each_object() {
        for fields in [
            r#""Peer":{"x":{"DNSName":"a","DNS\u004eame":"b"}}"#,
            r#""Peer":{"x":{"Online":true,"Online":false}}"#,
            r#""Self":{"UserID":1,"User\u0049D":2}"#,
            r#""User":{"1":{},"\u0031":{}}"#,
            r#""User":{"1":{"LoginName":"a","LoginName":"b"}}"#,
            r#""CurrentTailnet":{"MagicDNSEnabled":true,"MagicDNSEnabled":false}"#,
            r#""Extra":[{"id":1,"\u0069d":2}]"#,
        ] {
            let text = format!(r#"{{"BackendState":"Running",{fields}}}"#);
            assert!(matches!(
                answer(text.as_bytes(), b"", Some(0)),
                Err(Failure::Stop)
            ));
        }

        let text = br#"{"BackendState":"Running","Self":{"UserID":1},
            "Peer":{"x":{"UserID":1,"Online":true},"\u0079":{"UserID":2,"Online":false}},
            "Extra":[{"id":1},{"id":2},null,1.5,-1]}"#;
        let status = answer(text, b"", Some(0)).ok().unwrap();
        let peers = status.peers.unwrap();
        assert_eq!(peers.len(), 2);
        assert_eq!(peers["x"].owner, Some(1));
        assert_eq!(peers["y"].owner, Some(2));
    }

    #[test]
    fn unquoted_diagnostics_do_not_start_another_command() {
        for text in [
            "{access denied}",
            "{BackendState: NeedsLogin}",
            "{Self: {UserID: 2}}",
            "{unknown",
        ] {
            assert!(matches!(
                answer(text.as_bytes(), b"", Some(0)),
                Err(Failure::Stop)
            ));
        }
    }

    #[test]
    fn retries_empty_and_broken_status_replies() {
        for text in [
            "",
            "  ",
            "{",
            "{}",
            "{  }",
            r#"{"Peer":[]}"#,
            "[]",
            "null",
            r#"{"BackendState":"Running","Peer":[]}"#,
        ] {
            assert!(matches!(
                answer(text.as_bytes(), b"", Some(0)),
                Err(Failure::Retry)
            ));
        }
        assert!(matches!(answer(b"", b"", Some(1)), Err(Failure::Retry)));
    }

    fn way(peer: serde_json::Value) -> Way {
        let said = json!({"BackendState": "Running", "Peer": {"nodekey:x": peer}});
        read(
            serde_json::from_value(said).ok(),
            "100.64.0.1".parse().unwrap(),
        )
    }

    #[test]
    fn tells_a_direct_way_from_a_relay() {
        let peer = |active: bool, direct: &str, near: &str| {
            json!({"TailscaleIPs": ["100.64.0.1", "fd7a:115c:a1e0::1"], "Online": true,
                "Active": active, "CurAddr": direct, "Relay": "tok", "PeerRelay": near})
        };
        let kind = |active, direct, near| way(peer(active, direct, near)).kind;
        assert_eq!(kind(true, "192.0.2.1:41641", ""), Some(Kind::Direct));
        assert_eq!(kind(true, "", ""), Some(Kind::Relay));
        assert_eq!(kind(true, "", "192.0.2.2:1"), Some(Kind::Relay));
        assert_eq!(kind(false, "", ""), None);
        assert_eq!(way(peer(true, "", "")).peer, Peer::Online);
    }

    #[test]
    fn tells_the_owners_iphones_from_others() {
        let peer = |system: &str, owner: u64, end: u8, online: bool| {
            json!({"TailscaleIPs": ["fd7a:115c:a1e0::1", format!("100.64.0.{end}")],
                "DNSName": if end == 1 { "" } else { "my-iphone.example.ts.net." },
                "OS": system, "UserID": owner, "Online": online})
        };
        let said = json!({"BackendState": "Running", "Self": {"UserID": 1, "OS": "macOS"},
            "Peer": {"a": peer("iOS", 1, 2, false), "b": peer("iOS", 1, 1, true),
                "c": peer("iOS", 2, 3, true), "d": peer("linux", 1, 4, true)}});
        let iphone = |end: u8, online, is_own| Iphone {
            name: if end == 1 { "100.64.0.1" } else { "my-iphone" }.into(),
            address: [100, 64, 0, end].into(),
            online,
            is_own,
        };
        assert_eq!(
            read_iphones(serde_json::from_value(said).ok(), None),
            Tailnet::On(vec![
                iphone(1, true, true),
                iphone(2, false, true),
                iphone(3, true, false)
            ])
        );
        assert_eq!(
            read_iphones(serde_json::from_slice(b"{}").ok(), None),
            Tailnet::Unknown
        );
        for state in ["Stopped", "NeedsLogin", "Starting"] {
            let said = json!({"BackendState": state, "Self": null, "Peer": null});
            assert_eq!(
                read_iphones(serde_json::from_value(said).ok(), None),
                Tailnet::Off
            );
        }
    }

    #[test]
    fn a_name_can_only_choose_one_unmodified_entry_with_one_ipv4_address() {
        let read = |short: &str, addresses: serde_json::Value| {
            let said = json!({"BackendState": "Running", "Peer": {
                "a": {"OS": "iOS", "DNSName": format!("{short}.example.ts.net."),
                      "TailscaleIPs": addresses}
            }});
            read_iphones(serde_json::from_value(said).ok(), Some("MINE"))
        };
        let address = json!(["100.64.0.1"]);
        assert!(matches!(read("mine", address.clone()), Tailnet::On(_)));
        assert_eq!(read("mine\u{200b}", address), Tailnet::Unclear);
        assert_eq!(read("mine", json!(["fd7a:115c:a1e0::1"])), Tailnet::Unclear);
        assert_eq!(
            read("mine", json!(["100.64.0.1", "100.64.0.2"])),
            Tailnet::Unclear
        );
        assert_eq!(read("other", json!(null)), Tailnet::On(Vec::new()));
    }

    #[test]
    fn names_devices_and_whom_they_belong_to() {
        let peer = |name: &str, owner: u64, end: u8, tags: serde_json::Value| {
            json!({"TailscaleIPs": [format!("100.64.0.{end}")], "UserID": owner, "Tags": tags,
                "DNSName": format!("{name}.example.ts.net.")})
        };
        let said = json!({"BackendState": "Running",
            "CurrentTailnet": {"MagicDNSEnabled": true},
            "Self": {"UserID": 1, "DNSName": "My-Mac.example.ts.net.", "TailscaleIPs": ["100.64.0.9"]},
            "User": {"1": {"LoginName": "me@example.com"}, "2": {"LoginName": "she@example.com"}},
            "Peer": {"a": peer("laptop", 1, 1, json!(null)), "b": peer("desk", 2, 2, json!(null)),
                "c": peer("build", 1, 3, json!(["tag:ci"])), "d": peer("shared", 3, 4, json!(null))}});
        let status: Status = serde_json::from_value(said.clone()).unwrap();
        let device =
            |end: u8| read_device(&status, [100, 64, 0, end].into()).map(|d| d.to_string());
        assert_eq!(device(9).unwrap(), "this computer or a proxy on it");
        assert_eq!(device(1).unwrap(), "laptop");
        assert_eq!(device(2).unwrap(), "desk, which belongs to she@example.com");
        assert_eq!(device(3).unwrap(), "build, a tagged device");
        assert_eq!(device(4).unwrap(), "shared, which belongs to someone else");
        assert_eq!(device(5), None);
        let mut between = said.clone();
        between["Peer"]["b"]["PrimaryRoutes"] = json!(["192.168.0.0/24"]);
        between["Peer"]["c"]["ExitNodeOption"] = true.into();
        let status_between: Status = serde_json::from_value(between).unwrap();
        for end in [2, 3] {
            let found = read_device(&status_between, [100, 64, 0, end].into()).unwrap();
            assert_eq!(
                found.to_string(),
                format!("{}, or a device behind it", device(end).unwrap())
            );
        }

        // Only the first one may ask to be let in.
        let asks = |end: u8, change: &dyn Fn(&mut serde_json::Value)| {
            let mut said = said.clone();
            said["Peer"]["a"]["OS"] = json!("macOS");
            change(&mut said["Peer"]["a"]);
            let status = serde_json::from_value(said).unwrap();
            read_whose(&status, [100, 64, 0, end].into())
        };
        let laptop = Whose::Own(Computer {
            name: "laptop".into(),
            owner: "me@example.com".into(),
        });
        for system in ["macOS", "windows", "linux"] {
            let asked = asks(1, &|a| a["OS"] = json!(system));
            assert_eq!(asked.as_ref(), Some(&laptop), "{system}");
        }
        for end in [2, 3, 4, 9] {
            assert_eq!(asks(end, &|_| {}), Some(Whose::Other), "{end}");
        }
        assert_eq!(asks(5, &|_| {}), None);
        for (key, value) in [
            ("PrimaryRoutes", json!(["192.168.0.0/24"])),
            ("ExitNodeOption", json!(true)),
            ("OS", json!("iOS")),
            ("OS", json!("android")),
            ("OS", json!("")),
            ("Tags", json!(["tag:ci"])),
            ("DNSName", json!("lap\u{202e}top.example.ts.net.")),
            ("DNSName", json!("랩톱.example.ts.net.")),
            (
                "DNSName",
                json!(format!("{}.example.ts.net.", "a".repeat(64))),
            ),
        ] {
            let asked = asks(1, &|a| a[key] = value.clone());
            assert_eq!(asked, Some(Whose::Other), "{key} {value}");
        }
        let names =
            |said: &serde_json::Value| read_names(serde_json::from_value(said.clone()).ok());
        assert_eq!(names(&said), ["my-mac.example.ts.net", "my-mac"]);
        let mut off = said;
        off["CurrentTailnet"]["MagicDNSEnabled"] = false.into();
        assert!(names(&off).is_empty() && names(&json!({})).is_empty());
    }

    #[test]
    fn a_name_cannot_change_what_the_owner_reads() {
        let bad = "\u{1b}[2Jlap\u{202e}\n\u{200b}top";
        assert_eq!(Device::Own(bad.into()).to_string(), "[2Jlap   top");
        let long = "a".repeat(5000);
        let said = Device::Of(long.clone(), format!("{bad}{long}")).to_string();
        assert!(said.chars().count() < 200 && !said.contains('\n'), "{said}");
        assert_eq!(Device::Own("a".repeat(63)).to_string(), "a".repeat(63));
        let unknown = Device::Unknown([100, 64, 0, 1].into()).to_string();
        assert!(unknown.contains("does not say"), "{unknown}");
    }

    #[test]
    fn a_korean_sentence_names_a_device_in_korean() {
        let bad = "lap\u{202e}\ntop";
        let of = Device::Of(bad.into(), "sam".into());
        let between = Device::Between(Box::new(of.clone()));
        assert_eq!(of.told_in(Language::Korean), "sam의 기기 lap  top");
        assert_eq!(
            between.told_in(Language::Korean),
            "sam의 기기 lap  top 또는 그 뒤에 있는 기기"
        );
        assert_eq!(between.told_in(Language::English), between.to_string());
    }

    #[tokio::test]
    async fn nobody_is_asked_about_other_addresses() {
        let here = [127, 0, 0, 1].into();
        assert_eq!(devices(&[here]).await, [Device::Unknown(here)]);
    }

    #[test]
    fn what_tailscale_does_not_say_stays_unknown() {
        let other = json!({"TailscaleIPs": ["100.64.0.2"], "Online": true});
        assert_eq!(way(other).peer, Peer::Missing);
        assert_eq!(way(json!({"TailscaleIPs": null})).peer, Peer::Missing);
        let off = json!({"TailscaleIPs": ["100.64.0.1"], "Online": false});
        assert_eq!(way(off).peer, Peer::Offline);
        for said in ["", "[]", r#"{"BackendState":"Stopped","Peer":null}"#] {
            let host = "100.64.0.1".parse().unwrap();
            assert_eq!(read(serde_json::from_str(said).ok(), host), Way::default());
        }
    }
}
