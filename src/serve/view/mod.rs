//! The owner's page: the iPhone's screen, who controls it, and a button to take
//! control. It is on this computer only and on a port of its own, and nothing on
//! the tailnet reaches it.
//!
//! Being able to write the settings folder makes someone the owner. `ohand view`
//! proves that by leaving the hash of a code there. The page trades the code for
//! a token once and sends that in a header with every request. There is no
//! cookie, because a browser would send it to every other server on 127.0.0.1.
//!
//! The picture goes from the iPhone to the page and is not kept. An agent on this
//! computer could see the page, so protected apps are not on it either.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs, io,
    net::Ipv4Addr,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Extension, Router,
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
    sync::{broadcast, watch},
    time::{sleep, timeout},
};
use tokio_util::{
    io::ReaderStream,
    sync::{CancellationToken, DropGuard},
};

use super::{
    desk::{Desk, Hidden, Shows},
    handover,
    live::{Event, Working},
    only,
    state::{Store, hash, same, secret},
};
use crate::{
    aloud::{warn, warn_once},
    cli::setup::words::{Line, Words},
    control::{
        Fronts, Heard,
        watching::{Film, VideoFrame, Viewer},
    },
    phone::{Error, Result},
};

const FILE: &str = "view.json";
/// Seconds that a new address waits to be opened.
const CODE_LIFE: u64 = 120;
/// A browser without video asks for a picture every 3 seconds. Without this, the
/// reason why there is none would come and go.
const LINGER: Duration = Duration::from_secs(5);
/// Seconds that a page works.
const PAGE_LIFE: u64 = 12 * 60 * 60;
/// How often an open page is checked again.
const STILL_OPEN: Duration = Duration::from_millis(250);
const MAX_PAGES: usize = 8;
/// How often the page is told what changed.
const REFRESH: Duration = Duration::from_millis(100);
/// So that both sides notice when the other one is gone.
const SIGN_OF_LIFE: Duration = Duration::from_secs(3);
/// A page that takes no data for this long is closed.
const STUCK: Duration = Duration::from_secs(20);
const BUFFER: usize = 256 * 1024;
/// How often to look which app is in front while somebody watches.
const LOOK: Duration = Duration::from_millis(100);
/// Even the fastest packet takes a while, so a picture is this much older than it seems.
/// Until then, one could still show a protected app.
const LATE: Duration = Duration::from_secs(1);
/// How many frames may wait until they can be shown, about five seconds.
const HELD_BACK: usize = 300;
/// How long a still picture waits for that.
const STILL: Duration = Duration::from_secs(5);
/// From one request for a key frame to the next.
const ASK_KEY: Duration = Duration::from_secs(1);

/// The screen of one iPhone. Looking at it must not disturb the agents.
pub trait Screen: Send + Sync + 'static {
    /// Everything until the first key frame is skipped, so one has to come soon.
    /// Browsers show a frame only once the next one or two are there.
    fn watch(&self) -> Viewer;
    /// Another key frame is needed, because the last ones could not be shown.
    fn wants_key(&self);
    /// What the iPhone tells on its own about the app in front. `None` while it does not.
    fn fronts(&self) -> Option<Fronts>;
    /// There is no picture while the owner uses the iPhone.
    fn is_paused(&self) -> bool {
        false
    }
    /// A PNG, for browsers that cannot show the video.
    fn still(&self) -> Option<Vec<u8>>;
    fn has_stills(&self) -> bool {
        true
    }
}

/// A real iPhone. It has no still pictures yet.
impl Screen for Film {
    fn watch(&self) -> Viewer {
        Film::watch(self)
    }

    fn wants_key(&self) {
        Film::wants_key(self);
    }

    fn fronts(&self) -> Option<Fronts> {
        Film::fronts(self)
    }

    fn is_paused(&self) -> bool {
        Film::is_paused(self)
    }

    fn still(&self) -> Option<Vec<u8>> {
        None
    }

    fn has_stills(&self) -> bool {
        false
    }
}

/// How `ohand view` and the server find each other.
#[derive(Default, Serialize, Deserialize)]
struct Door {
    port: u16,
    /// Changes when every page has to close. Random.
    #[serde(default)]
    pages: String,
    /// Hashes of codes, and until when they are good.
    codes: Vec<(String, u64)>,
}

fn read_door(store: &Store) -> io::Result<Door> {
    Ok(serde_json::from_slice(&store.whole(FILE)?)?)
}

fn read_door_locked(store: &Store, lock: &fs::File) -> io::Result<Door> {
    Ok(serde_json::from_slice(&store.whole_locked(lock, FILE)?)?)
}

fn change_door<T>(store: &Store, change: impl FnOnce(&mut Door) -> T) -> io::Result<T> {
    let lock = store.lock(true).map_err(io::Error::other)?;
    let mut door = read_door_locked(store, &lock).unwrap_or_default();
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

/// Closes every page and forgets addresses that nobody has opened. `false` when no
/// server runs, and then there is no page.
pub fn close(store: &Store) -> Result<bool> {
    if !handover::is_served(store) {
        return Ok(false);
    }
    change_door(store, |door| {
        door.pages = secret();
        door.codes.clear();
    })
    .map_err(|e| Error::Invalid(format!("cannot close the pages: {e}")))?;
    Ok(true)
}

/// When the screen may be shown. While an app is protected, a picture waits until the
/// iPhone would have told of another app in front at the time it was made. So the video
/// is behind by a little more than [`Desk::late_news`].
#[derive(Clone)]
struct Curtain {
    seen: Arc<watch::Sender<Seen>>,
    watching: Arc<AtomicUsize>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Seen {
    fine: Fine,
    hidden: Option<Hidden>,
}

/// Which pictures may be shown, by the time at which they were made.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fine {
    All,
    None,
    /// From the first time on. Nobody can tell yet about any after the second.
    Between(Instant, Instant),
}

/// Somebody watches, until this is dropped.
struct Watching(Arc<AtomicUsize>);

impl Drop for Watching {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Curtain {
    fn new() -> Self {
        Self {
            seen: Arc::new(watch::Sender::new(Seen::NOTHING)),
            watching: Arc::default(),
        }
    }

    fn watch(&self) -> Watching {
        self.watching.fetch_add(1, Ordering::SeqCst);
        Watching(self.watching.clone())
    }

    /// Follows what the iPhone tells for as long as somebody watches, and a little
    /// longer. It asks the iPhone nothing. Never ends.
    async fn follow(&self, desk: &Desk, screen: &dyn Screen) {
        // When pictures were last forbidden for a reason that the iPhone does not tell.
        let mut forbidden = None;
        let mut watched = Instant::now();
        loop {
            let now = Instant::now();
            if self.watching.load(Ordering::SeqCst) > 0 {
                watched = now;
            } else if watched.elapsed() > LINGER {
                self.seen.send_replace(Seen::NOTHING);
                sleep(LOOK).await;
                continue;
            }
            let heard = screen.fronts().and_then(|fronts| fronts.borrow().clone());
            let result = match screen.is_paused() {
                true => Err(Hidden::Taken),
                false => desk.may_show(heard.as_ref().map(|heard| &heard.front)),
            };
            if result == Err(Hidden::Switcher) {
                forbidden = Some(now);
            }
            let before = self.seen.borrow().hidden;
            self.seen.send_replace(match result {
                Ok(Shows::Everything) => Seen {
                    fine: Fine::All,
                    hidden: None,
                },
                Ok(Shows::ThisApp) => Seen {
                    fine: heard.map_or(Fine::None, |heard| {
                        Fine::so_far(&heard, forbidden, desk.late_news())
                    }),
                    hidden: None,
                },
                // What is on the page already may stay there.
                Err(Hidden::NoAnswer) => Seen {
                    fine: Fine::None,
                    hidden: before,
                },
                Err(hidden) => Seen {
                    fine: Fine::None,
                    hidden: Some(hidden),
                },
            });
            sleep(LOOK).await;
        }
    }
}

impl Fine {
    /// While this is in front, and it may be shown.
    fn so_far(heard: &Heard, forbidden: Option<Instant>, late_news: Duration) -> Self {
        let since = heard.since.into_std();
        let since = forbidden.map_or(since, |at| at.max(since)) + LATE;
        // Something that is coming may already be on the screen.
        let calm = heard
            .moving_since
            .map_or(heard.asked, |at| at.min(heard.asked));
        match calm.into_std().checked_sub(late_news) {
            Some(until) => Self::Between(since, until),
            None => Self::None,
        }
    }

    /// Whether a picture that was made before then may be shown. `None` when a later
    /// look tells.
    fn allows(self, made: Option<tokio::time::Instant>) -> Option<bool> {
        match (self, made.map(tokio::time::Instant::into_std)) {
            (Self::All, _) => Some(true),
            (Self::None, _) | (_, None) => Some(false),
            (Self::Between(since, _), Some(made)) if made < since => Some(false),
            (Self::Between(_, until), Some(made)) => (made <= until).then_some(true),
        }
    }

    /// Whether a picture that is made now can be shown, now or later.
    fn allows_new(self) -> bool {
        self.allows(Some(tokio::time::Instant::now())) != Some(false)
    }
}

impl Seen {
    const NOTHING: Self = Self {
        fine: Fine::None,
        hidden: None,
    };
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
    curtain: Curtain,
    /// By the hashes of their tokens.
    tokens: Arc<Mutex<HashMap<String, Opened>>>,
    origin: Arc<str>,
    stop: CancellationToken,
}

struct Opened {
    /// In seconds since 1970.
    at: u64,
    /// What [`Door::pages`] was.
    pages: String,
}

/// The hash of the token that a request came with.
#[derive(Clone)]
struct Token(String);

pub async fn open(store: Store, desk: Desk, screen: Option<Arc<dyn Screen>>) -> io::Result<View> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let port = listener.local_addr()?.port();
    change_door(&store, |door| {
        *door = Door {
            port,
            pages: secret(),
            codes: Vec::new(),
        };
    })?;
    let stop = CancellationToken::new();
    let page = Page {
        store,
        desk,
        screen,
        curtain: Curtain::new(),
        tokens: Arc::default(),
        origin: format!("http://127.0.0.1:{port}").into(),
        stop: stop.clone(),
    };
    let closed = stop.clone();
    let (curtain, desk) = (page.curtain.clone(), page.desk.clone());
    let screen = page.screen.clone();
    let follow = async move {
        match screen {
            Some(screen) => curtain.follow(&desk, &*screen).await,
            None => std::future::pending().await,
        }
    };
    tokio::spawn(async move {
        tokio::select! {
            () = closed.cancelled() => {}
            () = follow => {}
            result = axum::serve(listener, router(page)) => {
                if let Err(e) = result {
                    warn_once(Words::because(Line::NoView, &e), || {
                        complain!("warning: `ohand view` stopped working: {e}");
                    });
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

async fn check_token(State(page): State<Page>, mut request: Request, next: Next) -> Response {
    let token = only(request.headers(), header::AUTHORIZATION)
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(|token| Token(hash(token)));
    let Some(token) = token.filter(|token| page.is_open(token)) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    request.extensions_mut().insert(token);
    next.run(request).await
}

/// Trades the code of an address for a token.
async fn trade(State(page): State<Page>, code: String) -> Response {
    let code = hash(&code);
    let is_known = |door: &Door| door.codes.iter().any(|(known, _)| same(known, &code));
    // Anyone on this computer can ask, so a wrong code must not lock or write.
    if !read_door(&page.store).is_ok_and(|door| is_known(&door)) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let found = change_door(&page.store, |door| {
        let found = is_known(door);
        door.codes.retain(|(known, _)| !same(known, &code));
        found.then(|| door.pages.clone())
    });
    let Ok(Some(pages)) = found else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let (token, now) = (secret(), page.store.now());
    let mut tokens = page.tokens.lock().unwrap_or_else(PoisonError::into_inner);
    tokens.retain(|_, opened| opened.pages == pages && opened.is_fresh(now));
    if tokens.len() >= MAX_PAGES
        && let Some(oldest) = tokens.iter().min_by_key(|(_, opened)| opened.at)
    {
        let oldest = oldest.0.clone();
        tokens.remove(&oldest);
    }
    tokens.insert(hash(&token), Opened { at: now, pages });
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
            warn(Line::ControlUnchanged, || {
                complain!("warning: the page could not change who has control: {e}");
            });
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn still(State(page): State<Page>) -> Response {
    match timeout(STILL, page.still()).await {
        Ok(Some(png)) => ([(header::CONTENT_TYPE, "image/png")], png).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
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
    /// Something may still be held down, whoever has control.
    held: bool,
    working: Option<Working>,
    waiting: usize,
    connected: Option<bool>,
    has_picture: bool,
    /// Also for a browser that cannot play the video.
    has_stills: bool,
    /// The picture waits for news of another app.
    is_late: bool,
    /// Why the picture is not shown right now.
    hidden: Option<Hidden>,
    /// Names of the apps in the events, by bundle ID.
    names: BTreeMap<String, String>,
    events: Vec<Event>,
}

impl Opened {
    fn is_fresh(&self, now: u64) -> bool {
        (self.at..self.at + PAGE_LIFE).contains(&now)
    }
}

impl Page {
    /// Whether the page with this token may go on. False when nobody can tell.
    fn is_open(&self, Token(token): &Token) -> bool {
        let door = read_door(&self.store);
        let (Ok(door), now) = (door, self.store.now()) else {
            return false;
        };
        let tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        tokens.iter().any(|(known, opened)| {
            same(known, token) && opened.pages == door.pages && opened.is_fresh(now)
        })
    }

    /// The next still picture that may be shown.
    async fn still(&self) -> Option<Vec<u8>> {
        let screen = self.screen.as_ref()?;
        let _watching = self.curtain.watch();
        let mut seen = self.curtain.seen.subscribe();
        seen.wait_for(|seen| seen.fine.allows_new()).await.ok()?;
        let png = screen.still()?;
        let made = Some(tokio::time::Instant::now());
        let is_known = |seen: &Seen| seen.fine.allows(made).is_some();
        let seen = seen.wait_for(is_known).await.ok()?;
        (seen.fine.allows(made) == Some(true)).then_some(png)
    }

    fn now(&self) -> Now {
        let state = self.store.read().ok();
        let live = self.desk.live();
        live.want_names();
        let events = live.events();
        let seen = *self.curtain.seen.borrow();
        // Read once, so that the two below never contradict each other.
        let released = state
            .as_ref()
            .and_then(|s| handover::released(&self.store, s.takes()));
        Now {
            control: state
                .as_ref()
                .map(|s| if s.is_taken() { "owner" } else { "agent" }),
            // Also once the owner has returned control.
            held: released == Some(false) && handover::may_be_held(self.store.dir()),
            released: released.filter(|_| state.is_some_and(|s| s.is_taken())),
            working: live.working(),
            waiting: self.desk.waiting(),
            connected: live.is_connected(),
            has_picture: self.screen.is_some(),
            has_stills: self.screen.as_ref().is_some_and(|s| s.has_stills()),
            hidden: self.curtain.seen.borrow().hidden,
            is_late: matches!(seen.fine, Fine::Between(..)),
            hidden: seen.hidden,
            names: live.names(&events),
            events,
        }
    }

    /// Answers with whatever `write` sends, for as long as the page is open.
    fn stream<F>(&self, token: Token, write: impl FnOnce(DuplexStream) -> F) -> Response
    where
        F: Future<Output = io::Result<()>> + Send + 'static,
    {
        let (tx, rx) = tokio::io::duplex(BUFFER);
        let (page, write) = (self.clone(), write(tx));
        tokio::spawn(async move {
            let is_closed = async {
                while page.is_open(&token) {
                    sleep(STILL_OPEN).await;
                }
            };
            tokio::select! {
                () = page.stop.cancelled() => {}
                () = is_closed => {}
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
async fn live(State(page): State<Page>, Extension(token): Extension<Token>) -> Response {
    let shown = page.clone();
    page.stream(token, |mut to| async move {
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
async fn video(State(page): State<Page>, Extension(token): Extension<Token>) -> Response {
    let Some(screen) = page.screen.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut viewer = screen.watch();
    let watching = page.curtain.watch();
    let mut seen = page.curtain.seen.subscribe();
    page.stream(token, |mut to| async move {
        let _watching = watching;
        let mut needs_key = true;
        // Until a look says that they may be shown.
        let mut held = VecDeque::<VideoFrame>::new();
        let mut asked: Option<Instant> = None;
        let mut sent = Instant::now();
        loop {
            tokio::select! {
                next = viewer.frames.recv() => match next {
                    Ok(_) if held.len() == HELD_BACK => {
                        held.clear();
                        needs_key = true;
                    }
                    Ok(frame) => held.push_back(frame),
                    // This page is too slow. What comes next needs the lost frames.
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        held.clear();
                        needs_key = true;
                    }
                    Err(broadcast::error::RecvError::Closed) => return Ok(()),
                },
                changed = seen.changed() => changed.map_err(io::Error::other)?,
                () = sleep(SIGN_OF_LIFE.saturating_sub(sent.elapsed())) => {
                    send(&mut to, &[0; 5]).await?;
                    sent = Instant::now();
                }
            }
            let fine = seen.borrow().fine;
            while let Some(next) = held.front()
                && let Some(is_fine) = fine.allows(next.made)
                && let Some(frame) = held.pop_front()
            {
                if !is_fine || needs_key && !frame.is_key {
                    needs_key = true;
                    continue;
                }
                needs_key = false;
                let length = u32::try_from(frame.data.len()).map_err(io::Error::other)?;
                send(&mut to, &[u8::from(frame.is_key)]).await?;
                send(&mut to, &length.to_be_bytes()).await?;
                send(&mut to, &frame.data).await?;
                sent = Instant::now();
            }
            // Only once a new one can be shown.
            let has_key = !needs_key || held.iter().any(|frame| frame.is_key);
            if !has_key && fine.allows_new() && asked.is_none_or(|at| at.elapsed() > ASK_KEY) {
                screen.wants_key();
                asked = Some(Instant::now());
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::Front;

    const NEWS: Duration = Duration::from_secs(2);

    /// Everything in milliseconds since the beginning.
    fn at(ms: u64) -> tokio::time::Instant {
        static BEGAN: std::sync::OnceLock<tokio::time::Instant> = std::sync::OnceLock::new();
        *BEGAN.get_or_init(|| tokio::time::Instant::now() + NEWS) + Duration::from_millis(ms)
    }

    fn fine(since: u64, asked: u64, moving: Option<u64>, forbidden: Option<u64>) -> Fine {
        let heard = Heard {
            front: Front::Home,
            since: at(since),
            asked: at(asked),
            moving_since: moving.map(at),
        };
        Fine::so_far(&heard, forbidden.map(|ms| at(ms).into_std()), NEWS)
    }

    fn allows(fine: Fine, made: u64) -> Option<bool> {
        fine.allows(Some(at(made)))
    }

    #[test]
    fn a_picture_waits_until_the_iphone_would_have_told_of_another_app() {
        let fine = fine(0, 10_000, None, None);
        assert_eq!(allows(fine, 8000), Some(true));
        assert_eq!(allows(fine, 8001), None);
        // Something is coming since then.
        let fine = self::fine(0, 10_000, Some(9000), None);
        assert_eq!(allows(fine, 7000), Some(true));
        assert_eq!(allows(fine, 7001), None);
    }

    #[test]
    fn pictures_from_before_this_app_came_are_not_shown() {
        // Another one was there for a moment, and the news of it came late.
        let fine = fine(9000, 20_000, None, None);
        for made in [6000, 7000, 9000, 9999] {
            assert_eq!(allows(fine, made), Some(false), "{made}");
        }
        assert_eq!(allows(fine, 10_000), Some(true));
        // The app switcher may have been open until then.
        let fine = self::fine(0, 20_000, None, Some(12_000));
        assert_eq!(allows(fine, 12_999), Some(false));
        assert_eq!(allows(fine, 13_000), Some(true));
    }

    #[test]
    fn a_picture_that_nobody_knows_the_time_of_is_only_shown_without_protected_apps() {
        assert_eq!(fine(0, 10_000, None, None).allows(None), Some(false));
        assert_eq!(Fine::None.allows(None), Some(false));
        assert_eq!(Fine::All.allows(None), Some(true));
    }
}
