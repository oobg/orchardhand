//! The owner's page: the iPhone's screen, who controls it, and a button to take
//! control. It is on this computer only and on a port of its own, and nothing on
//! the tailnet reaches it.
//!
//! Being able to write the settings folder makes someone the owner. `ohand view`
//! proves that by leaving the hash of a code there. The page trades the code for
//! a token once and sends that in a header with every request. There is no
//! cookie, because a browser would send it to every other server on 127.0.0.1.
//!
//! The picture goes from the iPhone to the page and is not kept.

use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    net::Ipv4Addr,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    Router,
    body::Body,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{Next, from_fn, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncWriteExt, DuplexStream},
    net::TcpListener,
    sync::broadcast,
    time::{sleep, timeout},
};
use tokio_util::{
    io::ReaderStream,
    sync::{CancellationToken, DropGuard},
};

use super::{
    desk::Desk,
    handover,
    live::{Event, Working},
    only,
    state::{Store, hash, same, secret},
};
use crate::phone::{Error, Result};

const FILE: &str = "view.json";
/// Seconds that a new address waits to be opened.
const CODE_LIFE: u64 = 120;
const PAGE_LIFE: Duration = Duration::from_secs(12 * 60 * 60);
const MAX_PAGES: usize = 8;
/// How often the page is told what changed.
const REFRESH: Duration = Duration::from_millis(100);
/// So that both sides notice when the other one is gone.
const SIGN_OF_LIFE: Duration = Duration::from_secs(3);
/// A page that takes no data for this long is closed.
const STUCK: Duration = Duration::from_secs(20);
const BUFFER: usize = 256 * 1024;

/// One picture of the video, HEVC with start codes (Annex B).
#[derive(Clone)]
pub struct Frame {
    /// It can be shown without the frames before it, and brings its own
    /// parameter sets.
    pub is_key: bool,
    pub data: Arc<[u8]>,
}

/// The screen of one iPhone. Looking at it must not disturb the agents.
pub trait Screen: Send + Sync + 'static {
    /// Everything until the first key frame is skipped, so one has to come soon.
    /// Browsers show a frame only once the next one or two are there.
    fn watch(&self) -> broadcast::Receiver<Frame>;
    /// A PNG, for browsers that cannot show the video.
    fn still(&self) -> Option<Vec<u8>>;
}

/// How `ohand view` and the server find each other.
#[derive(Default, Serialize, Deserialize)]
struct Door {
    port: u16,
    /// Hashes of codes, and until when they are good.
    codes: Vec<(String, u64)>,
}

fn read_door(store: &Store) -> io::Result<Door> {
    let data = fs::read(store.dir().join(FILE))?;
    Ok(serde_json::from_slice(&data)?)
}

fn change_door<T>(store: &Store, change: impl FnOnce(&mut Door) -> T) -> io::Result<T> {
    let _lock = store.lock(true).map_err(io::Error::other)?;
    let mut door = read_door(store).unwrap_or_default();
    door.codes.retain(|(_, until)| *until > store.now());
    let result = change(&mut door);
    store.replace(FILE, &serde_json::to_vec(&door)?)?;
    Ok(result)
}

/// A new address of the page, for the owner. It works once.
pub fn address(store: &Store) -> Result<String> {
    if !handover::is_served(store) {
        return Err(Error::Invalid(
            "`ohand serve` is not running. Start it first".into(),
        ));
    }
    let code = secret();
    let until = store.now() + CODE_LIFE;
    let port = change_door(store, |door| {
        door.codes.push((hash(&code), until));
        door.port
    })
    .map_err(|e| Error::Invalid(format!("cannot make an address: {e}")))?;
    if port == 0 {
        return Err(Error::Invalid("the server has no page to show".into()));
    }
    // What is after # stays in the browser.
    Ok(format!("http://127.0.0.1:{port}/#{code}"))
}

/// The page of one iPhone, until this is dropped.
pub struct View {
    _stop: DropGuard,
}

#[derive(Clone)]
struct Page {
    store: Store,
    desk: Desk,
    screen: Option<Arc<dyn Screen>>,
    /// Hashes of the tokens, and since when they are good.
    tokens: Arc<Mutex<HashMap<String, Instant>>>,
    origin: Arc<str>,
    stop: CancellationToken,
}

pub async fn open(store: Store, desk: Desk, screen: Option<Arc<dyn Screen>>) -> io::Result<View> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let port = listener.local_addr()?.port();
    change_door(&store, |door| {
        *door = Door {
            port,
            codes: Vec::new(),
        };
    })?;
    let stop = CancellationToken::new();
    let page = Page {
        store,
        desk,
        screen,
        tokens: Arc::default(),
        origin: format!("http://127.0.0.1:{port}").into(),
        stop: stop.clone(),
    };
    let closed = stop.clone();
    tokio::spawn(async move {
        tokio::select! {
            () = closed.cancelled() => {}
            result = axum::serve(listener, router(page)) => {
                if let Err(e) = result {
                    eprintln!("warning: `ohand view` stopped working: {e}");
                }
            }
        }
    });
    Ok(View {
        _stop: stop.drop_guard(),
    })
}

fn router(page: Page) -> Router {
    let file = |kind: &'static str, data: &'static [u8]| {
        get(move || async move { ([(header::CONTENT_TYPE, kind)], data) })
    };
    Router::new()
        .route("/live", get(live))
        .route("/video", get(video))
        .route("/still", get(still))
        .route("/take", post(take))
        .route("/give", post(give))
        .route_layer(from_fn_with_state(page.clone(), check_token))
        .route("/open", post(trade))
        .route(
            "/",
            file("text/html; charset=utf-8", include_bytes!("page.html")),
        )
        .route("/page.css", file("text/css", include_bytes!("page.css")))
        .route(
            "/page.js",
            file("text/javascript", include_bytes!("page.js")),
        )
        .route("/logo.png", file("image/png", include_bytes!("logo.png")))
        .layer(DefaultBodyLimit::max(1024))
        .layer(from_fn_with_state(page.clone(), check_origin))
        .layer(from_fn(protect))
        .with_state(page)
}

/// Another web page can neither show this one in a frame nor read from it.
async fn protect(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; \
             connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    response
}

/// Only its own address, against DNS rebinding and requests from other pages.
async fn check_origin(State(page): State<Page>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = page.origin.trim_start_matches("http://");
    if only(headers, header::HOST) != Some(host) {
        return (StatusCode::FORBIDDEN, "wrong Host").into_response();
    }
    let is_own = only(headers, header::ORIGIN) == Some(&*page.origin);
    // Browsers leave it out only where nothing changes.
    if !is_own && (request.method() != "GET" || headers.contains_key(header::ORIGIN)) {
        return (StatusCode::FORBIDDEN, "wrong Origin").into_response();
    }
    next.run(request).await
}

async fn check_token(State(page): State<Page>, request: Request, next: Next) -> Response {
    let token = only(request.headers(), header::AUTHORIZATION)
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(hash);
    let known = token.is_some_and(|token| {
        let tokens = page.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        tokens
            .iter()
            .any(|(known, since)| same(known, &token) && since.elapsed() < PAGE_LIFE)
    });
    if !known {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(request).await
}

/// Trades the code of an address for a token.
async fn trade(State(page): State<Page>, code: String) -> Response {
    let code = hash(&code);
    let found = change_door(&page.store, |door| {
        let before = door.codes.len();
        door.codes.retain(|(known, _)| !same(known, &code));
        door.codes.len() < before
    });
    if !found.unwrap_or(false) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let token = secret();
    let mut tokens = page.tokens.lock().unwrap_or_else(PoisonError::into_inner);
    tokens.retain(|_, since| since.elapsed() < PAGE_LIFE);
    if tokens.len() >= MAX_PAGES
        && let Some(oldest) = tokens.iter().min_by_key(|(_, since)| **since)
    {
        let oldest = oldest.0.clone();
        tokens.remove(&oldest);
    }
    tokens.insert(hash(&token), Instant::now());
    token.into_response()
}

async fn take(State(page): State<Page>) -> Response {
    done(handover::take(&page.store))
}

async fn give(State(page): State<Page>) -> Response {
    done(handover::give(&page.store))
}

fn done<T>(result: Result<T>) -> Response {
    match result {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => {
            eprintln!("warning: the page could not change who has control: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn still(State(page): State<Page>) -> Response {
    match page.screen.as_ref().and_then(|screen| screen.still()) {
        Some(png) => ([(header::CONTENT_TYPE, "image/png")], png).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Everything that the page shows besides the picture.
#[derive(Serialize)]
struct Now {
    /// Who has control. `None` when the settings cannot be read, and then every
    /// request is refused.
    control: Option<&'static str>,
    /// After taking control: whether the iPhone confirmed that nothing is held
    /// down. `None` while things are still stopping.
    released: Option<bool>,
    working: Option<Working>,
    waiting: usize,
    connected: Option<bool>,
    has_picture: bool,
    /// Names of the apps in the events, by bundle ID.
    names: BTreeMap<String, String>,
    events: Vec<Event>,
}

impl Page {
    fn now(&self) -> Now {
        let state = self.store.read().ok();
        let live = self.desk.live();
        live.want_names();
        let events = live.events();
        Now {
            control: state
                .as_ref()
                .map(|s| if s.is_taken() { "owner" } else { "agent" }),
            released: state
                .filter(|s| s.is_taken())
                .and_then(|s| handover::released(&self.store, s.takes())),
            working: live.working(),
            waiting: self.desk.waiting(),
            connected: live.is_connected(),
            has_picture: self.screen.is_some(),
            names: live.names(&events),
            events,
        }
    }

    /// Answers with whatever `write` sends, for as long as the page is open.
    fn stream<F>(&self, write: impl FnOnce(DuplexStream) -> F) -> Response
    where
        F: Future<Output = io::Result<()>> + Send + 'static,
    {
        let (tx, rx) = tokio::io::duplex(BUFFER);
        let (stop, write) = (self.stop.clone(), write(tx));
        tokio::spawn(async move {
            tokio::select! {
                () = stop.cancelled() => {}
                _ = write => {}
            }
        });
        Body::from_stream(ReaderStream::new(rx)).into_response()
    }
}

async fn send(to: &mut DuplexStream, data: &[u8]) -> io::Result<()> {
    timeout(STUCK, to.write_all(data)).await?
}

/// One JSON object per line, whenever something changed. An empty line is a sign
/// of life.
async fn live(State(page): State<Page>) -> Response {
    let shown = page.clone();
    page.stream(|mut to| async move {
        let mut last = Vec::new();
        let mut sent = Instant::now();
        loop {
            let mut line = serde_json::to_vec(&shown.now())?;
            line.push(b'\n');
            if line != last {
                send(&mut to, &line).await?;
                (last, sent) = (line, Instant::now());
            } else if sent.elapsed() > SIGN_OF_LIFE {
                send(&mut to, b"\n").await?;
                sent = Instant::now();
            }
            sleep(REFRESH).await;
        }
    })
}

/// Every frame comes after a byte that says if it is a key frame, and its length
/// in four bytes. A length of zero is a sign of life.
async fn video(State(page): State<Page>) -> Response {
    let Some(screen) = &page.screen else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut frames = screen.watch();
    page.stream(|mut to| async move {
        let mut needs_key = true;
        loop {
            let next = timeout(SIGN_OF_LIFE, frames.recv()).await;
            if let Ok(Ok(frame)) = next {
                if needs_key && !frame.is_key {
                    continue;
                }
                needs_key = false;
                let length = u32::try_from(frame.data.len()).map_err(io::Error::other)?;
                send(&mut to, &[u8::from(frame.is_key)]).await?;
                send(&mut to, &length.to_be_bytes()).await?;
                send(&mut to, &frame.data).await?;
                continue;
            }
            match next {
                // This page is too slow. What comes next needs the lost frames.
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => needs_key = true,
                Ok(Err(broadcast::error::RecvError::Closed)) => return Ok(()),
                _ => send(&mut to, &[0; 5]).await?,
            }
        }
    })
}
