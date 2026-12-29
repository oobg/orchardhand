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
    path::Path,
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
    voice::{self, Voice},
    welcome::{self, ask},
};
use crate::{
    cli::why,
    phone::{Error, Result},
};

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
    make_key(store, FILE)
}

/// `false` when there was no key.
pub fn turn_off(store: &Store) -> Result<bool> {
    remove_key(store, FILE)
}

/// Whether there is a key. When in doubt, there is.
pub fn is_on(store: &Store) -> bool {
    has_key(store.dir(), FILE)
}

/// Whether a shortcut has a key, so that the Shortcuts app has to stay protected.
pub fn needs_protection(dir: &Path) -> bool {
    has_key(dir, FILE) || has_key(dir, voice::FILE)
}

/// Saves only the hash, in `file`.
pub(super) fn make_key(store: &Store, file: &str) -> Result<String> {
    let key = secret();
    let lock = store.lock(true)?;
    save_key(store, &lock, file, &key)?;
    Ok(key)
}

/// The protection check, cancelling a pending setup and installing the key
/// all happen under the same lock, including when Safari finishes the setup.
pub(super) fn save_key(store: &Store, lock: &fs::File, file: &str, key: &str) -> Result<()> {
    if !store.load_locked(lock)?.is_protected(APP) {
        return Err(why::SHORTCUTS_OPEN.error(&[APP]));
    }
    if file == voice::FILE {
        welcome::shortcut::cancel(store)?;
    }
    store
        .replace(file, hash(key).as_bytes())
        .map_err(|e| Error::Invalid(format!("cannot save the key: {e}")))
}

pub(super) fn remove_key(store: &Store, file: &str) -> Result<bool> {
    let _lock = store.lock(true)?;
    if file == voice::FILE {
        welcome::shortcut::cancel(store)?;
    }
    match fs::remove_file(store.dir().join(file)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::Invalid(format!("cannot remove the key: {e}"))),
    }
}

pub(super) fn has_key(dir: &Path, file: &str) -> bool {
    !fs::exists(dir.join(file)).is_ok_and(|there| !there)
}

pub(super) fn is_key(store: &Store, file: &str, given: &str) -> bool {
    fs::read_to_string(store.dir().join(file)).is_ok_and(|key| same(&key, &hash(given)))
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
        is_on(store).then(|| Self::at_the_door(store))
    }

    /// Whether the iPhone can reach the server for any shortcut.
    pub fn at_the_door(store: &Store) -> Self {
        let why_not = match invite::look(store) {
            Ok(serving) => serving.shortcut.err(),
            Err(why) => Some(why),
        };
        Self {
            works: why_not.is_none(),
            why_not,
        }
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
    /// Hears what the owner asks for.
    pub(super) voice: Option<Voice>,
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
            voice: None,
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
        // Only here, where nobody but the iPhone gets in.
        let app = match self.voice {
            Some(voice) => app
                .merge(voice::routes(voice))
                .merge(welcome::shortcut::routes(store.clone())),
            None => app,
        };
        let app = only_at(self.sites, app);
        let asks = async {
            if let Some((listener, sites)) = self.asks {
                let app = only_at(sites, ask::routes(store.clone(), self.iphone, self.look));
                connections::serve(listener, None, app, stop.clone()).await;
            }
        };
        let page = connections::serve(self.listener, None, app, stop.clone());
        tokio::join!(page, asks);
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
    if !key.is_some_and(|key| is_key(&store, FILE, key.trim())) {
        // Repeated ones are counted, and push out nothing important.
        let kind = journal::Kind::Other;
        journal::write(&store, kind, "-", NAME, "control.taken", "wrong_key");
        let why = "You do NOT have control: the key of this shortcut is wrong.";
        return (StatusCode::UNAUTHORIZED, why).into_response();
    }
    // Even on a connection that is being closed, taking control comes first.
    claim.hold();
    let taken = tokio::task::spawn_blocking(move || {
        match handover::take_from(&store, NAME) {
            Ok(take) => Ok(handover::wait(&store, &take, PATIENCE)),
            // Reads the settings several times, so not outside of here.
            Err(_) => Err(handover::is_blocked(store.dir())),
        }
    });
    let taken = taken.await;
    match taken {
        Ok(Ok(LetGo::Released)) => {
            "You have control. Nothing is held down. The last action may have arrived."
                .into_response()
        }
        Ok(Ok(LetGo::NotConfirmed)) => {
            "You have control, but a finger or key may still be held down. Check the screen."
                .into_response()
        }
        Ok(Ok(
            LetGo::NoAnswer | LetGo::NoServer | LetGo::NoAnswerFromCommands | LetGo::Unknown,
        )) => "You have control, but the last action may not have stopped yet. Check the screen."
            .into_response(),
        Ok(Err(_)) | Err(_) => {
            let why = if matches!(taken, Ok(Err(true))) {
                "You do NOT have control yet, but agents can send no input now: ohand cannot read \
                 its settings. Check the computer."
            } else {
                "You may NOT have control: ohand could not save it. Check the computer."
            };
            (StatusCode::INTERNAL_SERVER_ERROR, why).into_response()
        }
    }
}
