//! How this computer reaches the iPhone, as Tailscale on this computer tells it.
//! That is only a look at this computer, and nothing is sent to the iPhone.

use std::{
    collections::HashMap,
    fmt,
    net::IpAddr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use rmcp::schemars::{self, JsonSchema};
use serde::{Deserialize, Serialize};
use tokio::{process::Command, time::timeout};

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
pub const THROUGH_RELAY: &str = "The iPhone is reached through a Tailscale relay, so this can be \
    slow. It may be faster with the iPhone on the same Wi-Fi as this computer, or when the \
    firewall lets UDP of Tailscale through.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
    let said = timeout(LIMIT, ask_any()).await.ok().flatten();
    said.map_or_else(Way::default, |said| read(&said, host))
}

async fn ask_any() -> Option<Vec<u8>> {
    for program in programs() {
        if let Some(said) = ask(&program).await {
            return Some(said);
        }
    }
    None
}

/// What Tailscale on this computer says about all iPhones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tailnet {
    /// There is no Tailscale command here, or it says something else than expected.
    Unknown,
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
    /// Not of someone else in the same tailnet.
    pub is_own: bool,
}

pub async fn tailnet() -> Tailnet {
    let said = timeout(LIMIT_ONCE, ask_any()).await.ok().flatten();
    said.map_or(Tailnet::Unknown, |said| read_iphones(&said))
}

fn read_iphones(said: &[u8]) -> Tailnet {
    let Ok(status) = serde_json::from_slice::<Status>(said) else {
        return Tailnet::Unknown;
    };
    if status.state != "Running" {
        return Tailnet::Off;
    }
    let owner = status.this.and_then(|this| this.owner);
    let peers = status.peers.unwrap_or_default();
    let mut iphones: Vec<Iphone> = peers
        .into_values()
        .filter(|peer| peer.system == "iOS")
        .filter_map(|peer| {
            let address = peer.addresses.into_iter().flatten().find(IpAddr::is_ipv4)?;
            let name = peer.name.split('.').next().unwrap_or_default();
            let name = shown(name);
            Some(Iphone {
                name: if name.is_empty() {
                    address.to_string()
                } else {
                    name
                },
                address,
                online: peer.online != Some(false),
                is_own: owner.is_none() || peer.owner == owner,
            })
        })
        .collect();
    iphones.sort_by_key(|iphone| iphone.address);
    Tailnet::On(iphones)
}

/// The names of this computer that other devices in the tailnet can use, the short
/// one last. None when Tailscale does not say.
pub async fn own_names() -> Vec<String> {
    let said = timeout(LIMIT, ask_any()).await.ok().flatten();
    said.map_or(Vec::new(), |said| read_names(&said))
}

fn read_names(said: &[u8]) -> Vec<String> {
    let Ok(status) = serde_json::from_slice::<Status>(said) else {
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
    let said = match addresses.iter().any(|ip| tailnet::in_range(*ip)) {
        false => None,
        true => timeout(LIMIT, ask_any()).await.ok().flatten(),
    };
    let status = said.and_then(|said| serde_json::from_slice(&said).ok());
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
    let said = timeout(LIMIT, ask_any()).await.ok().flatten();
    let status = said.and_then(|said| serde_json::from_slice(&said).ok());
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

/// The command, and where the app of macOS or Windows keeps it.
fn programs() -> impl Iterator<Item = PathBuf> {
    let app = if cfg!(target_os = "macos") {
        Some("/Applications/Tailscale.app/Contents/MacOS/Tailscale".into())
    } else if cfg!(windows) {
        std::env::var_os("ProgramFiles")
            .map(|folder| Path::new(&folder).join("Tailscale").join("tailscale.exe"))
    } else {
        None
    };
    std::iter::once("tailscale".into()).chain(app)
}

async fn ask(program: &Path) -> Option<Vec<u8>> {
    let mut command = Command::new(program);
    command
        .args(["status", "--json"])
        // The app of macOS is its own command line, and must not open a window.
        .env("TAILSCALE_BE_CLI", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = command.output().await.ok()?;
    // It also fails when it is turned off, and still says so.
    (!output.stdout.is_empty()).then_some(output.stdout)
}

fn read(said: &[u8], host: IpAddr) -> Way {
    let Ok(status) = serde_json::from_slice::<Status>(said) else {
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

    fn way(peer: serde_json::Value) -> Way {
        let said = json!({"BackendState": "Running", "Peer": {"nodekey:x": peer}});
        read(said.to_string().as_bytes(), "100.64.0.1".parse().unwrap())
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
            read_iphones(said.to_string().as_bytes()),
            Tailnet::On(vec![
                iphone(1, true, true),
                iphone(2, false, true),
                iphone(3, true, false)
            ])
        );
        assert_eq!(read_iphones(b"{}"), Tailnet::Unknown);
        for state in ["Stopped", "NeedsLogin", "Starting"] {
            let said = json!({"BackendState": state, "Self": null, "Peer": null});
            assert_eq!(read_iphones(said.to_string().as_bytes()), Tailnet::Off);
        }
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
        let names = |said: &serde_json::Value| read_names(said.to_string().as_bytes());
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
            assert_eq!(read(said.as_bytes(), host), Way::default());
        }
    }
}
