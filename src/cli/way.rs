//! How this computer reaches the iPhone, as Tailscale on this computer tells it.
//! That is only a look at this computer, and nothing is sent to the iPhone.

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::{process::Command, time::timeout};

/// It answers from memory, so anything longer means that it hangs.
const LIMIT: Duration = Duration::from_secs(2);
/// When nothing works without the answer. A busy computer starts programs slowly.
const LIMIT_ONCE: Duration = Duration::from_secs(10);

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
    peers: Option<std::collections::HashMap<String, Entry>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Entry {
    /// The name in the tailnet, and never the one that the device gives itself.
    #[serde(rename = "DNSName", default)]
    name: String,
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
            let name: String = name.chars().filter(|c| !c.is_control()).collect();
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
