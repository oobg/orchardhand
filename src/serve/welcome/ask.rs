//! Another computer of the owner asks to be let in, so that nobody has to carry a
//! text there. That works only while the page on the iPhone waits, and only the
//! owner's button there allows it. Being a device of the owner allows nothing.
//!
//! It has a port of its own, because the one of the page answers only the iPhone.
//! The way is plain HTTP: what comes back goes to a device that Tailscale on this
//! computer knows, and Tailscale encrypts the way there.

use std::{
    collections::HashMap,
    future::Future,
    net::IpAddr,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::json;
use tokio::time::{Instant, sleep, timeout};

use super::write;
use crate::{
    cli::way::{self, Whose},
    serve::{
        connections::Peer,
        login::Site,
        state::{NoAsk, Store, Told},
    },
};

/// How long one request waits for the owner. The agent then asks again.
const WAIT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(300);
/// How long another one may look first.
const TURN: Duration = Duration::from_secs(8);
/// How long a device that cannot ask hears the same, without looking again.
const REFUSED: Duration = Duration::from_secs(60);
/// The same for one that Tailscale did not know then.
const UNKNOWN: Duration = Duration::from_secs(3);

const USE_INVITATION: &str = "This computer cannot be let in by asking. Ask the owner to run `ohand \
invite` and to give you the text.\n";

const NOT_KNOWN: &str = "Tailscale did not say now which computer this is. Ask again in a few \
seconds.\n";

/// Whose device has the first address. The second one is the iPhone's.
pub type Look = fn(IpAddr, IpAddr) -> Looking;
pub type Looking = Pin<Box<dyn Future<Output = Whose> + Send>>;

pub fn look(ip: IpAddr, iphone: IpAddr) -> Looking {
    Box::pin(async move {
        if ip == iphone {
            return Whose::Other;
        }
        way::whose(ip).await
    })
}

#[derive(Clone)]
struct Asks {
    store: Store,
    iphone: IpAddr,
    look: Look,
    /// Looking starts a program, so only one looks at a time.
    looking: Arc<tokio::sync::Mutex<()>>,
    /// The devices that cannot ask, until when, and what they hear. So none of them can
    /// keep others waiting. Tailscale gives each device only two addresses.
    refused: Arc<Mutex<HashMap<IpAddr, (Instant, Whose)>>>,
}

impl Asks {
    fn known(&self, device: IpAddr) -> Option<Whose> {
        let refused = self.refused.lock().unwrap();
        let (until, whose) = refused.get(&device)?;
        (*until > Instant::now()).then(|| whose.clone())
    }

    /// Looks one at a time. `None` when others take too long.
    async fn whose(&self, device: IpAddr) -> Option<Whose> {
        if let Some(whose) = self.known(device) {
            return Some(whose);
        }
        let looking = self.looking.clone().lock_owned();
        let looking = timeout(TURN, looking).await.ok()?;
        // It may have asked more than once.
        if let Some(whose) = self.known(device) {
            return Some(whose);
        }
        // Goes on when the device hangs up, so that it is remembered.
        let asks = self.clone();
        let look = tokio::spawn(async move {
            let _looking = looking;
            asks.look_at(device).await
        });
        look.await.ok()
    }

    async fn look_at(&self, device: IpAddr) -> Whose {
        let whose = (self.look)(device, self.iphone).await;
        let life = match whose {
            Whose::Own(_) => return whose,
            Whose::Other => REFUSED,
            Whose::Unknown => UNKNOWN,
        };
        let now = Instant::now();
        let mut refused = self.refused.lock().unwrap();
        refused.retain(|_, (until, _)| *until > now);
        refused.insert(device, (now + life, whose.clone()));
        whose
    }
}

pub fn routes(store: Store, iphone: IpAddr, look: Look) -> Router {
    Router::new()
        .route("/", get(help))
        .route("/ask", post(ask))
        .route("/answer", post(answer))
        .route_layer(from_fn(no_browser))
        .with_state(Asks {
            store,
            iphone,
            look,
            looking: Arc::default(),
            refused: Arc::default(),
        })
}

/// Pages in a browser have nothing to ask here, whoever made them.
async fn no_browser(request: Request, next: Next) -> Response {
    if request.headers().contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    let never = header::HeaderValue::from_static("no-store");
    response.headers_mut().insert(header::CACHE_CONTROL, never);
    response
}

/// For the agent. It says nothing about the iPhone or its owner.
async fn help(Extension(site): Extension<Site>) -> String {
    let site = &site.0;
    format!(
        "You may ask here to use the iPhone of the owner of this computer, if you run on another \
         computer of the same owner.\n\n\
         1. The owner has to run `ohand invite` on this computer and open its page on the iPhone.\n\
         2. Ask: curl -sS -X POST {site}/ask\n\
         \x20  If you missed the answer, ask again. That works only a few times.\n\
         3. Show your user the number that comes back. The iPhone shows the same one. Do not wait \
         for an answer from your user, and go on at once.\n\
         4. Wait: curl -sS --data '<key>' {site}/answer\n\
         \x20  Repeat this at once while it says \"wait\". When the owner allowed it, you get a text. It is a \
         secret: do what it says. If the owner refused, do not ask again.\n"
    )
}

async fn ask(State(asks): State<Asks>, Extension(Peer(device)): Extension<Peer>) -> Response {
    let refuse = |status: StatusCode, why: &'static str| (status, why).into_response();
    let closed = "Nobody waits for you. Ask the owner to run `ohand invite` and to open its page on \
                  the iPhone, then ask again.\n";
    let busy = "Another request is waiting. Try again in two minutes.\n";
    let not_now = |why| match why {
        NoAsk::Closed => refuse(StatusCode::CONFLICT, closed),
        NoAsk::Busy => refuse(StatusCode::TOO_MANY_REQUESTS, busy),
        NoAsk::Enough => refuse(StatusCode::FORBIDDEN, USE_INVITATION),
    };
    // Before anything else, so that nobody keeps this computer busy.
    let Ok(state) = asks.store.read() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if let Err(why) = state.may_ask_welcome(asks.store.now(), device) {
        return not_now(why);
    }
    let computer = match asks.whose(device).await {
        Some(Whose::Own(computer)) => computer,
        Some(Whose::Other) => return refuse(StatusCode::FORBIDDEN, USE_INVITATION),
        Some(Whose::Unknown) | None => {
            return refuse(StatusCode::SERVICE_UNAVAILABLE, NOT_KNOWN);
        }
    };
    let now = asks.store.now();
    match asks.store.update(|s| s.ask_welcome(now, device, computer)) {
        Ok(Ok((key, number))) => Json(json!({ "number": number, "key": key })).into_response(),
        Ok(Err(why)) => not_now(why),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

/// The text goes only to the device that asked, and only once.
async fn answer(
    State(asks): State<Asks>,
    Extension(Peer(device)): Extension<Peer>,
    key: String,
) -> Response {
    let until = Instant::now() + WAIT;
    loop {
        let now = asks.store.now();
        let told = asks
            .store
            .update(|s| (s.told(now, device, key.trim()), s.takes()));
        match told {
            Ok((Told::Wait, _)) if Instant::now() < until => sleep(POLL).await,
            Ok((Told::Wait, _)) => return (StatusCode::ACCEPTED, "wait\n").into_response(),
            Ok((Told::Allowed(_), take)) => {
                return match write(&asks.store, take) {
                    Ok(Some(text)) => text.into_response(),
                    Ok(None) => (StatusCode::GONE, "over\n").into_response(),
                    Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                };
            }
            Ok((Told::Over, _)) => return (StatusCode::GONE, "refused or over\n").into_response(),
            Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    }
}
