//! Another computer of the owner asks to be let in, so that nobody has to carry a
//! text there. That works only while the page on the iPhone waits, and only the
//! owner's button there allows it. Being a device of the owner allows nothing.
//!
//! It has a port of its own, because the one of the page answers only the iPhone.
//! The way is plain HTTP: what comes back goes to a device that Tailscale on this
//! computer knows, and Tailscale encrypts the way there.

use std::{future::Future, net::IpAddr, pin::Pin, sync::Arc, time::Duration};

use axum::{
    Extension, Json, Router,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::json;
use tokio::time::{Instant, sleep};

use super::write;
use crate::{
    cli::way::{self, Computer},
    serve::{
        connections::Peer,
        login::Site,
        state::{NoAsk, Store, Told},
    },
};

/// How long one request waits for the owner. The agent then asks again.
const WAIT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(300);

const USE_INVITATION: &str = "This computer cannot be let in by asking. Ask the owner to run `ohand \
invite` and to give you the text.\n";

/// Which computer of the owner has the first address, if it is one that may ask. The
/// second one is the iPhone's.
pub type Look = fn(IpAddr, IpAddr) -> Looking;
pub type Looking = Pin<Box<dyn Future<Output = Option<Computer>> + Send>>;

pub fn look(ip: IpAddr, iphone: IpAddr) -> Looking {
    Box::pin(async move {
        if ip == iphone {
            return None;
        }
        way::own_computer(ip).await
    })
}

#[derive(Clone)]
struct Asks {
    store: Store,
    iphone: IpAddr,
    look: Look,
    /// Looking starts a program, so only one looks at a time.
    looking: Arc<tokio::sync::Mutex<()>>,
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
         3. Show your user the number that comes back. The iPhone shows the same one.\n\
         4. Wait: curl -sS --data '<key>' {site}/answer\n\
         \x20  Repeat this while it says \"wait\". When the owner allowed it, you get a text. It is a \
         secret: do what it says. If the owner refused, do not ask again.\n"
    )
}

async fn ask(State(asks): State<Asks>, Extension(Peer(device)): Extension<Peer>) -> Response {
    let refuse = |status: StatusCode, why: &'static str| (status, why).into_response();
    let closed = "Nobody waits for you. Ask the owner to run `ohand invite` and to open its page on \
                  the iPhone, then ask again.\n";
    // Before anything else, so that nobody keeps this computer busy.
    match asks.store.read() {
        Ok(state) if state.may_be_asked(asks.store.now()) => {}
        Ok(_) => return refuse(StatusCode::CONFLICT, closed),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
    let busy = "Another request is waiting. Try again in half a minute.\n";
    let Ok(_looking) = asks.looking.try_lock() else {
        return refuse(StatusCode::TOO_MANY_REQUESTS, busy);
    };
    let Some(computer) = (asks.look)(device, asks.iphone).await else {
        return refuse(StatusCode::FORBIDDEN, USE_INVITATION);
    };
    let now = asks.store.now();
    match asks.store.update(|s| s.ask_welcome(now, device, computer)) {
        Ok(Ok((key, number))) => Json(json!({ "number": number, "key": key })).into_response(),
        Ok(Err(NoAsk::Closed)) => refuse(StatusCode::CONFLICT, closed),
        Ok(Err(NoAsk::Busy)) => refuse(StatusCode::TOO_MANY_REQUESTS, busy),
        Ok(Err(NoAsk::Enough)) => refuse(StatusCode::FORBIDDEN, USE_INVITATION),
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
        let told = asks.store.update(|s| s.told(now, device, key.trim()));
        match told {
            Ok(Told::Wait) if Instant::now() < until => sleep(POLL).await,
            Ok(Told::Wait) => return (StatusCode::ACCEPTED, "wait\n").into_response(),
            Ok(Told::Allowed(rights)) => {
                return match write(&asks.store, rights) {
                    Ok(Some(text)) => text.into_response(),
                    Ok(None) => (StatusCode::GONE, "over\n").into_response(),
                    Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                };
            }
            Ok(Told::Over) => return (StatusCode::GONE, "refused or over\n").into_response(),
            Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    }
}
