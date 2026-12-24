//! Lets a shortcut on the iPhone take control, and nothing else.
//!
//! It has a key of its own, which opens nothing for agents and cannot return
//! control. Agents that read or change the shortcut could keep the owner from
//! stopping them, so the key exists only while the Shortcuts app is protected.
//!
//! The iPhone does not trust the certificate that ohand makes. So there is a door
//! of its own with plain HTTP, only for this and only for the address of the
//! iPhone. Tailscale encrypts the way there, and no other device can use that
//! address. When another program has this place, it would get a key that can only
//! take control, and could answer whatever it likes. So the owner is told when the
//! server has no door.

use std::{
    fs, io,
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use axum::{
    Extension, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use serde::Serialize;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use super::{
    connections::{self, Claim},
    handover::{self, LetGo},
    invite, journal,
    login::Site,
    only, only_at,
    state::{Store, hash, same, secret},
    tailnet::{TailnetOnly, allow},
    welcome::{self, ask},
};
use crate::phone::{Error, Result};

pub const PATH: &str = "/take";
pub const APP: &str = "com.apple.shortcuts";
/// The hash of the key.
pub const FILE: &str = "shortcut.key";
/// Someone is waiting with the iPhone in hand. Stopping goes on after this.
const PATIENCE: Duration = Duration::from_secs(10);
/// Its name in the activity log.
const NAME: &str = "shortcut";

/// Makes a key, which replaces the one before.
pub fn turn_on(store: &Store) -> Result<String> {
    let key = secret();
    // Nobody can stop protecting the app in between.
    store.update(|state| {
        if !state.is_protected(APP) {
            return Err(Error::Invalid(format!(
                "agents could read or change the shortcut. Protect the Shortcuts app first: \
                 ohand protected add {APP}"
            )));
        }
        store
            .replace(FILE, hash(&key).as_bytes())
            .map_err(|e| Error::Invalid(format!("cannot save the key: {e}")))
    })??;
    Ok(key)
}

/// `false` when there was no key.
pub fn turn_off(store: &Store) -> Result<bool> {
    let _lock = store.lock(true)?;
    match fs::remove_file(store.dir().join(FILE)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::Invalid(format!("cannot remove the key: {e}"))),
    }
}

/// Whether there is a key. When in doubt, there is.
pub fn is_on(store: &Store) -> bool {
    !fs::exists(store.dir().join(FILE)).is_ok_and(|there| !there)
}

fn is_key(store: &Store, given: &str) -> bool {
    fs::read_to_string(store.dir().join(FILE)).is_ok_and(|key| same(&key, &hash(given)))
}

/// What the owner has to know when there is no [`Door`].
pub fn closed(why: &str) -> String {
    format!(
        "the shortcut on the iPhone cannot take control now, and must not be used, even if it says \
         something else: {why}"
    )
}

/// Whether the shortcut can take control. `None` when it is off.
#[derive(Debug, Serialize)]
pub struct Works {
    pub works: bool,
    pub why_not: Option<String>,
}

impl Works {
    pub fn look(store: &Store) -> Option<Self> {
        if !is_on(store) {
            return None;
        }
        let why_not = match invite::look(store) {
            Ok(serving) => serving.shortcut.err(),
            Err(why) => Some(why.into()),
        };
        Some(Self {
            works: why_not.is_none(),
            why_not,
        })
    }
}

/// Where the shortcut takes control, and where the iPhone finds the page that lets
/// an agent in, see [`welcome`].
pub struct Door {
    pub(super) listener: TailnetOnly,
    /// The address, and then the names of this computer.
    sites: Vec<Site>,
    iphone: IpAddr,
    /// Where other computers of the owner ask to be let in, with its addresses.
    asks: Option<(TailnetOnly, Vec<Site>)>,
    pub(super) look: ask::Look,
}

impl Door {
    /// At the port after the one for agents. The server also works without it, so
    /// this says why there is none. `names` also lead here.
    pub async fn open(
        agents: SocketAddr,
        iphone: IpAddr,
        names: &[String],
    ) -> std::result::Result<Self, String> {
        if agents.is_ipv4() != iphone.is_ipv4() {
            return Err("`ohand serve` needs --address with an IPv4 address for it".into());
        }
        let port = agents.port().checked_add(1);
        let port = port.ok_or("there is no port after 65535. Give `ohand serve` a lower --port")?;
        let opened = Self::at(SocketAddr::new(agents.ip(), port), iphone, names).await;
        opened.map_err(|e| {
            format!(
                "`ohand serve` could not use port {port}, maybe because another program has it: {e}"
            )
        })
    }

    pub(super) async fn at(
        address: SocketAddr,
        iphone: IpAddr,
        names: &[String],
    ) -> io::Result<Self> {
        let sites = |address: SocketAddr| {
            let port = address.port();
            let hosts = std::iter::once(address.to_string());
            let names = names.iter().map(move |name| format!("{name}:{port}"));
            let sites = hosts.chain(names);
            sites
                .map(|host| Site(format!("http://{host}")))
                .collect::<Vec<_>>()
        };
        let listener = TcpListener::bind(address).await?;
        let own = sites(listener.local_addr()?);
        // Nothing else depends on it. 0 is any free port.
        let next = match address.port() {
            0 => Some(0),
            port => port.checked_add(1),
        };
        let asks = match next {
            Some(port) => TcpListener::bind(SocketAddr::new(address.ip(), port)).await,
            None => Err(io::ErrorKind::AddrNotAvailable.into()),
        };
        let asks = asks.ok().and_then(|listener| {
            let sites = sites(listener.local_addr().ok()?);
            let only = None;
            Some((
                TailnetOnly {
                    listener,
                    allow,
                    only,
                },
                sites,
            ))
        });
        Ok(Self {
            sites: own,
            iphone,
            asks,
            look: ask::look,
            listener: TailnetOnly {
                listener,
                allow,
                only: Some(iphone),
            },
        })
    }

    pub fn address(&self) -> String {
        format!("{}{PATH}", self.sites[0].0)
    }

    /// Where another computer of the owner can ask to be let in.
    #[cfg(test)]
    pub fn asking(&self) -> String {
        self.asks.as_ref().unwrap().1[0].0.clone()
    }

    /// Where the page is.
    pub fn pages(&self) -> Vec<String> {
        self.sites.iter().map(|site| site.0.clone()).collect()
    }

    pub async fn serve(self, store: Store, stop: CancellationToken) {
        // Not at the address for agents, where other devices could ask for the page.
        let place = self.asks.as_ref().and_then(|(_, sites)| sites.last());
        let place = place.map(|site| site.0.clone());
        let app = routes(store.clone()).merge(welcome::routes(store.clone(), place));
        let app = only_at(self.sites, app);
        let asks = async {
            if let Some((listener, sites)) = self.asks {
                let app = only_at(sites, ask::routes(store.clone(), self.iphone, self.look));
                connections::serve(listener, None, app, stop.clone()).await;
            }
        };
        let both = async {
            tokio::join!(
                connections::serve(self.listener, None, app, stop.clone()),
                asks
            )
        };
        tokio::select! {
            _ = both => {}
            () = welcome::end_in_time(&store) => {}
        }
    }
}

pub fn routes(store: Store) -> Router {
    Router::new().route(PATH, post(take)).with_state(store)
}

/// Always answers with one line, because the shortcut shows whatever comes.
async fn take(
    State(store): State<Store>,
    Extension(claim): Extension<Claim>,
    headers: HeaderMap,
) -> Response {
    let key = only(&headers, header::AUTHORIZATION).and_then(|v| v.strip_prefix("Bearer "));
    if !key.is_some_and(|key| is_key(&store, key.trim())) {
        // Repeated ones are counted, and push out nothing important.
        let kind = journal::Kind::Other;
        journal::write(&store, kind, "-", NAME, "control.taken", "wrong_key");
        let why = "You do NOT have control: the key of this shortcut is wrong.";
        return (StatusCode::UNAUTHORIZED, why).into_response();
    }
    // Even on a connection that is being closed, taking control comes first.
    claim.hold();
    let dir = store.dir().to_owned();
    let taken = tokio::task::spawn_blocking(move || {
        let take = handover::take_from(&store, NAME)?;
        Ok::<_, Error>(handover::wait(&store, &take, PATIENCE))
    });
    match taken.await {
        Ok(Ok(LetGo::Released)) => {
            "You have control. Nothing is held down. The last action may have arrived."
                .into_response()
        }
        Ok(Ok(LetGo::NotConfirmed)) => {
            "You have control, but a finger or key may still be held down. Check the screen."
                .into_response()
        }
        Ok(Ok(LetGo::NoAnswer | LetGo::NoServer | LetGo::NoAnswerFromCommands)) => {
            "You have control, but the last action may not have stopped yet. Check the screen."
                .into_response()
        }
        Ok(Err(_)) | Err(_) => {
            let why = if handover::is_blocked(&dir) {
                "You do NOT have control yet, but agents can send no input now: ohand cannot read \
                 its settings. Check the computer."
            } else {
                "You may NOT have control: ohand could not save it. Check the computer."
            };
            (StatusCode::INTERNAL_SERVER_ERROR, why).into_response()
        }
    }
}
