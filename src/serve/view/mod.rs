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

mod still;
mod words;

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs, io,
    net::Ipv4Addr,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Extension, Router,
    body::Body,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{Next, from_fn, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncWriteExt, DuplexStream},
    net::TcpListener,
    sync::{Semaphore, broadcast, watch},
    time::{sleep, timeout},
};
use tokio_util::{
    io::ReaderStream,
    sync::{CancellationToken, DropGuard},
};

use super::{
    desk::{Desk, Hidden, Shows},
    handover,
    health::Why,
    live::{Event, Working},
    only,
    state::{Store, hash, same, secret},
};
use crate::{
    aloud::{warn, warn_once},
    cli::{
        rules::Rules,
        screen_state::{Age, ScreenState, Unknown},
        setup::words::{Language, Line, Words},
        why,
    },
    control::{
        Fronts, Heard, Link,
        watching::{Film, Reports, VideoFrame, Viewer},
    },
    phone::{Error, Result},
};

pub(super) const FILE: &str = "view.json";
/// Seconds that a new address waits to be opened.
const CODE_LIFE: u64 = 120;
/// Keep the reason visible briefly after a view ends, e.g. on taking control.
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
const LATE: Duration = Duration::from_secs(2);
/// How many frames may wait until they can be shown, about five seconds.
const HELD_BACK: usize = 300;
/// How long a still picture waits for that.
pub(super) const STILL: Duration = Duration::from_secs(5);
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
    /// On an iPhone the listener closes along with the stream.
    fn keep_reports(&self) -> Option<Reports> {
        None
    }
    /// The last report means nothing once the listener is gone.
    fn heard(&self) -> Option<Heard> {
        let fronts = self.fronts()?;
        let heard = fronts.borrow().clone();
        fronts.has_changed().ok()?;
        heard
    }
    /// There is no picture while the owner uses the iPhone.
    fn is_paused(&self) -> bool {
        false
    }
    /// The size of the screen in pixels, when the video has more than the screen at its right
    /// and lower edges.
    fn size(&self) -> Option<(u32, u32)> {
        None
    }
}

/// Both video and still pictures come from the same stream.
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

    fn keep_reports(&self) -> Option<Reports> {
        Some(Film::keep_reports(self))
    }

    fn is_paused(&self) -> bool {
        Film::is_paused(self)
    }

    fn size(&self) -> Option<(u32, u32)> {
        Film::size(self)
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
        return Err(why::NO_SERVER.error(&[]));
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
        let mut watched = None;
        loop {
            let now = Instant::now();
            if self.watching.load(Ordering::SeqCst) > 0 {
                watched = Some(now);
            } else if watched.is_none_or(|at| at.elapsed() > LINGER) {
                self.seen.send_replace(Seen::NOTHING);
                sleep(LOOK).await;
                continue;
            }
            let heard = screen.heard();
            let result = match screen.is_paused() {
                true => Err(Hidden::Taken),
                false => desk.may_show(heard.as_ref().map(|heard| &heard.front)),
            };
            if result == Err(Hidden::Switcher) {
                forbidden = Some(now);
            }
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
                // Losing the listener cannot lift a lock or leave a picture up.
                Err(Hidden::NoAnswer) => Seen {
                    fine: Fine::None,
                    hidden: Some(Hidden::Unclear),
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

    /// Whether a picture may be shown that was made at that time, as far as its
    /// timestamp tells, and surely before it came. `None` when a later look tells.
    fn allows(self, made: Option<Instant>, came: Instant) -> Option<bool> {
        match (self, made) {
            (Self::All, _) => Some(true),
            (Self::None, _) | (_, None) => Some(false),
            (Self::Between(since, _), Some(made)) if made.min(came) < since => Some(false),
            // A timestamp that is too early must not make it wait less.
            (Self::Between(_, until), Some(_)) => (came <= until).then_some(true),
        }
    }

    /// Whether a picture that is made now can be shown, now or later.
    fn allows_new(self) -> bool {
        let now = Instant::now();
        self.allows(Some(now), now) != Some(false)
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
    /// Bound the work even if pages leave while a decoder is running.
    decoders: Arc<Semaphore>,
    /// The last picture was left out because nobody knows when it was made.
    is_undated: Arc<AtomicBool>,
    /// By the hashes of their tokens.
    tokens: Arc<Mutex<HashMap<String, Opened>>>,
    origin: Arc<str>,
    /// Of this computer.
    language: Language,
    stop: CancellationToken,
}

struct Opened {
    /// In seconds since 1970.
    at: u64,
    /// What [`Door::pages`] was.
    pages: String,
    watching: Option<Arc<Session>>,
}

const SESSION: &str = "x-ohand-view";

/// Only the POST that starts viewing gets this id. It lasts at most as long as
/// that response and belongs to one page and one connection to the iPhone.
struct Session {
    id: String,
    began: Instant,
    takes: u64,
    link: watch::Receiver<Link>,
    video_started: AtomicBool,
    still: tokio::sync::Mutex<()>,
    stop: CancellationToken,
}

impl Session {
    fn active(&self, page: &Page) -> bool {
        if self.stop.is_cancelled() {
            return false;
        }
        let ok = matches!(self.link.has_changed(), Ok(false))
            && page.screen.as_ref().is_some_and(|s| !s.is_paused())
            && page
                .store
                .read()
                .is_ok_and(|s| !s.is_taken() && s.takes() == self.takes);
        if !ok {
            self.stop.cancel();
        }
        ok
    }
}

/// The hash of the token that a request came with.
#[derive(Clone)]
struct Token(String);

pub async fn open(store: Store, desk: Desk, screen: Option<Arc<dyn Screen>>) -> io::Result<View> {
    open_in(Language::of_this_computer(), store, desk, screen).await
}

pub(super) async fn open_in(
    language: Language,
    store: Store,
    desk: Desk,
    screen: Option<Arc<dyn Screen>>,
) -> io::Result<View> {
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
        decoders: Arc::new(Semaphore::new(2)),
        is_undated: Arc::default(),
        tokens: Arc::default(),
        origin: format!("http://127.0.0.1:{port}").into(),
        language,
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
    let told = |kind: &'static str, text: String| {
        get(move || async move { ([(header::CONTENT_TYPE, kind)], text) })
    };
    Router::new()
        .route("/live", get(live).post(live))
        .route("/video", get(video))
        .route("/still", get(still))
        .route("/take", post(take))
        .route("/give", post(give))
        .route_layer(from_fn_with_state(page.clone(), check_token))
        .route("/open", post(trade))
        .route(
            "/",
            told("text/html; charset=utf-8", words::page(page.language)),
        )
        .route(
            "/words.js",
            told(
                "text/javascript; charset=utf-8",
                words::script(page.language),
            ),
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
    tokens.insert(
        hash(&token),
        Opened {
            at: now,
            pages,
            watching: None,
        },
    );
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

async fn still(
    State(page): State<Page>,
    Extension(token): Extension<Token>,
    headers: HeaderMap,
) -> Response {
    let Some(session) = page.watching(&token, &headers) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Ok(_one) = session.still.try_lock() else {
        return StatusCode::CONFLICT.into_response();
    };
    let result = tokio::select! {
        biased;
        () = session.stop.cancelled() => return StatusCode::FORBIDDEN.into_response(),
        result = timeout(STILL, page.still(session.began)) => result,
    };
    if !page.is_open(&token) || !session.active(&page) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match result {
        Ok(Some(picture)) if picture.allowed(&page) => {
            ([(header::CONTENT_TYPE, "image/png")], picture.png).into_response()
        }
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
    /// What agents and commands last saw. Nobody asks the iPhone for the page.
    screen: ScreenState,
    /// Why the iPhone cannot be reached and what to do, without an address.
    cause: Option<Why>,
    has_picture: bool,
    /// Also for a browser that cannot play the video.
    has_stills: bool,
    /// The picture waits for news of another app.
    is_late: bool,
    /// Why the picture is not shown right now.
    hidden: Option<Hidden>,
    /// Names of the apps in the events and on the screen, by bundle ID.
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

    fn start(&self, token: &Token) -> Option<Arc<Session>> {
        let link = self.desk.control()?.current_link();
        if *link.borrow() != Link::Up {
            return None;
        }
        let session = Arc::new(Session {
            id: secret(),
            began: Instant::now(),
            takes: self.store.read().ok()?.takes(),
            link,
            video_started: AtomicBool::new(false),
            still: tokio::sync::Mutex::new(()),
            stop: self.stop.child_token(),
        });
        if !session.active(self) {
            return None;
        }
        let mut tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        let opened = tokens.get_mut(&token.0)?;
        if let Some(before) = opened.watching.replace(session.clone()) {
            before.stop.cancel();
        }
        Some(session)
    }

    fn watching(&self, token: &Token, headers: &HeaderMap) -> Option<Arc<Session>> {
        let id = only(headers, header::HeaderName::from_static(SESSION))?;
        let tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        let session = tokens.get(&token.0)?.watching.clone()?;
        drop(tokens);
        (same(&session.id, id) && session.active(self)).then_some(session)
    }

    fn now(&self) -> Now {
        let state = self.store.read().ok();
        let live = self.desk.live();
        live.want_names();
        let mut events = live.events();
        for event in &mut events {
            let why = event.reason.take();
            event.reason = why.map(|why| words::reason(why, self.language));
        }
        let seen = *self.curtain.seen.borrow();
        let is_undated = self.is_undated.load(Ordering::SeqCst);
        // Read once, so that the two below never contradict each other.
        let taken = state.as_ref().filter(|s| s.is_taken());
        let released = taken.and_then(|s| handover::released(&self.store, s.takes()));
        let given = state.as_ref().filter(|s| !s.is_taken());
        let was_in_doubt = given.is_some_and(|s| handover::was_in_doubt(&self.store, s.takes()));
        let rules = Rules::in_folder(self.store.dir().to_owned());
        let screen = self.desk.screen(&rules);
        // During an input it is there as well, and that is no doubt. So it only counts
        // when nothing was going on before and after the look at it.
        let is_idle = || live.working().is_none();
        let was_idle = is_idle();
        let may_be_held = handover::may_be_held(self.store.dir());
        let is_doubt = released == Some(false) || was_in_doubt || was_idle && is_idle();
        Now {
            control: state
                .as_ref()
                .map(|s| if s.is_taken() { "owner" } else { "agent" }),
            // Whoever has control, and also when the owner never took it.
            held: may_be_held && is_doubt,
            released,
            working: live.working(),
            waiting: self.desk.waiting(),
            connected: live.is_connected(),
            cause: live.cause().map(|cause| words::cause(cause, self.language)),
            has_picture: self.screen.is_some(),
            has_stills: self.screen.is_some(),
            is_late: matches!(seen.fine, Fine::Between(..)),
            hidden: seen.hidden.or(is_undated.then_some(Hidden::Undated)),
            names: live.names(&events, screen.names()),
            screen,
            events,
        }
    }

    /// Answers with whatever `write` sends, for as long as the page is open.
    fn stream<F>(
        &self,
        token: Token,
        session: Option<Arc<Session>>,
        write: impl FnOnce(DuplexStream) -> F,
    ) -> Response
    where
        F: Future<Output = io::Result<()>> + Send + 'static,
    {
        let (tx, rx) = tokio::io::duplex(BUFFER);
        let stop = session
            .as_ref()
            .map_or_else(|| self.stop.child_token(), |s| s.stop.clone());
        let page = self.clone();
        let valid =
            move || page.is_open(&token) && session.as_ref().is_none_or(|s| s.active(&page));
        let check = valid.clone();
        let write = write(tx);
        let closed = stop.clone();
        tokio::spawn(async move {
            let is_closed = async {
                while check() {
                    sleep(STILL_OPEN).await;
                }
            };
            tokio::select! {
                biased;
                () = closed.cancelled() => {}
                () = is_closed => {}
                _ = write => {}
            }
            closed.cancel();
        });
        // Dropping either response stops both producers. Check again at the
        // HTTP boundary so bytes waiting in the duplex buffer cannot follow.
        let guard = stop.clone().drop_guard();
        let data = ReaderStream::with_capacity(rx, BUFFER).take_while(move |_| {
            let _keep = &guard;
            std::future::ready(!stop.is_cancelled() && valid())
        });
        Body::from_stream(data).into_response()
    }
}

async fn send(to: &mut DuplexStream, data: &[u8]) -> io::Result<()> {
    timeout(STUCK, to.write_all(data)).await?
}

/// One JSON object per line, whenever something changed. An empty line is a sign
/// of life.
async fn live(
    State(page): State<Page>,
    Extension(token): Extension<Token>,
    method: Method,
) -> Response {
    let session = if method == Method::POST {
        let Some(session) = page.start(&token) else {
            return StatusCode::CONFLICT.into_response();
        };
        Some(session)
    } else {
        None
    };
    let shown = page.clone();
    // A still can be on its way, or already on display, indefinitely after
    // its handler finishes. Follow privacy changes until the viewing POST
    // ends. An activity-only GET needs neither the curtain nor a viewer.
    let watching = session.as_ref().map(|_| {
        let reports = page.screen.as_ref().and_then(|s| s.keep_reports());
        (page.curtain.watch(), reports)
    });
    let mut response = page.stream(token, session.clone(), |mut to| async move {
        let _watching = watching;
        let mut last = Vec::new();
        let mut sent = Instant::now();
        loop {
            let mut now = shown.now();
            let line = [serde_json::to_vec(&now)?, b"\n".into()].concat();
            // The page counts the seconds itself.
            now.screen.age_ms = Age::Unknown(Unknown::Unknown);
            let news = serde_json::to_vec(&now)?;
            if news != last {
                send(&mut to, &line).await?;
                (last, sent) = (news, Instant::now());
            } else if sent.elapsed() > SIGN_OF_LIFE {
                send(&mut to, b"\n").await?;
                sent = Instant::now();
            }
            sleep(REFRESH).await;
        }
    });
    if let Some(session) = session {
        response
            .headers_mut()
            .insert(SESSION, HeaderValue::from_str(&session.id).unwrap());
    }
    response
}

/// Every frame comes after a byte that says if it is a key frame, and its length
/// in four bytes. A length of zero is a sign of life. After the byte 2 comes the size of the
/// screen, which counts for all frames after it.
async fn video(
    State(page): State<Page>,
    Extension(token): Extension<Token>,
    headers: HeaderMap,
) -> Response {
    let Some(session) = page.watching(&token, &headers) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    // A reconnect can arrive before the server learns that the old stream ended.
    if session.video_started.swap(true, Ordering::SeqCst) {
        return StatusCode::CONFLICT.into_response();
    }
    let began = session.began;
    let Some(screen) = page.screen.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let logins = page.desk.logins().clone();
    let is_undated = page.is_undated.clone();
    let mut viewer = screen.watch();
    let mut seen = page.curtain.seen.subscribe();
    page.stream(token, Some(session), |mut to| async move {
        let mut needs_key = true;
        // Until a look says that they may be shown.
        let mut held = VecDeque::<VideoFrame>::new();
        let mut asked: Option<Instant> = None;
        let mut sent = Instant::now();
        let mut size = None;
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
            if let Some(now) = screen.size().filter(|now| size != Some(*now)) {
                let numbers = [now.0.to_be_bytes(), now.1.to_be_bytes()].concat();
                send(&mut to, &[&[2, 0, 0, 0, 8], &*numbers].concat()).await?;
                size = Some(now);
            }
            let fine = seen.borrow().fine;
            while let Some(next) = held.front()
                && let made = next.made.map(tokio::time::Instant::into_std)
                && let came = next.came.into_std()
                && let Some(is_fine) = fine.allows(made, came)
                && let Some(frame) = held.pop_front()
            {
                // Asked right before it goes out, because the curtain can be a moment late.
                let is_fine = is_fine
                    && made.unwrap_or(came).min(came) >= began
                    && logins.may_show(made, came);
                is_undated.store(made.is_none() && logins.needs_times(), Ordering::SeqCst);
                if !is_fine || needs_key && !frame.is_key {
                    needs_key = true;
                    continue;
                }
                // The look may be from before the owner took the iPhone back. Nothing may
                // wait between this and the first byte.
                if screen.is_paused() {
                    held.clear();
                    needs_key = true;
                    break;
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
            let now = Instant::now();
            let is_due = fine.allows_new() && logins.may_show(Some(now), now);
            if !has_key && is_due && asked.is_none_or(|at| at.elapsed() > ASK_KEY) {
                screen.wants_key();
                asked = Some(Instant::now());
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Front, iphone::Reel, watching::Film};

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
        let made = at(made).into_std();
        fine.allows(Some(made), made)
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
        for made in [6000, 7000, 9000, 10_999] {
            assert_eq!(allows(fine, made), Some(false), "{made}");
        }
        assert_eq!(allows(fine, 11_000), Some(true));
        // The app switcher may have been open until then.
        let fine = self::fine(0, 20_000, None, Some(12_000));
        assert_eq!(allows(fine, 13_999), Some(false));
        assert_eq!(allows(fine, 14_000), Some(true));
    }

    #[test]
    fn a_picture_that_nobody_knows_the_time_of_is_only_shown_without_protected_apps() {
        let came = at(5000).into_std();
        let fine = fine(0, 10_000, None, None);
        assert_eq!(fine.allows(None, came), Some(false));
        assert_eq!(Fine::None.allows(None, came), Some(false));
        assert_eq!(Fine::All.allows(None, came), Some(true));
    }

    #[test]
    fn a_picture_that_says_it_is_old_waits_as_long_as_any_other() {
        let fine = fine(0, 10_000, None, None);
        let allows = |made: u64, came: u64| {
            let [made, came] = [made, came].map(|ms| at(ms).into_std());
            fine.allows(Some(made), came)
        };
        assert_eq!(allows(5000, 8001), None);
        assert_eq!(allows(5000, 8000), Some(true));
        assert_eq!(allows(999, 8000), Some(false));
    }

    /// The timestamps of the iPhone from a moment on, in milliseconds.
    #[derive(Debug, Clone, Copy)]
    enum Off {
        Never,
        /// They go back by this much, and the reports with them or not.
        Back(u64, bool),
        /// They stand still for this long, and go on where they are.
        Stops(u64),
        /// One picture is ahead.
        Ahead(u64),
        /// They are ahead for good, and the reports with them or not.
        Jumps(u64, bool),
        /// They run at this speed, in percent, and the reports with them or not.
        Speed(u64, bool),
    }

    impl Off {
        /// What a picture and a report say that are made `ms` after the beginning.
        fn says(self, from: u64, ms: u64) -> (u64, u64) {
            let Some(after) = ms.checked_sub(from) else {
                return (ms, ms);
            };
            let both = |said, with_reports| (said, if with_reports { said } else { ms });
            match self {
                Self::Never => (ms, ms),
                Self::Back(by, with_reports) => both(ms - by, with_reports),
                Self::Stops(long) => (ms - after.min(long), ms),
                Self::Ahead(by) if after < 16 => (ms + by, ms),
                Self::Ahead(_) => (ms, ms),
                Self::Jumps(by, with_reports) => both(ms + by, with_reports),
                Self::Speed(percent, with_reports) => {
                    both(from + after * percent / 100, with_reports)
                }
            }
        }
    }

    /// A protected app is on the screen for three seconds, and pictures come over the
    /// network, sometimes late. Gives how many of it get out, and how many others.
    fn goes_out(off: Off, from: u64, news_late: u64, stall: Option<(u64, u64)>) -> (usize, usize) {
        const CAME: u64 = 20_000;
        const GONE: u64 = 23_000;
        const END: u64 = 32_000;
        const PICTURE: u8 = 20 << 1;
        let film = Film::default();
        let mut reel = Reel::new(film.clone(), 1);
        let mut viewer = film.watch();
        // All in the order in which it comes: when, and the packet.
        let mut packets = Vec::new();
        let mut number = 0_u16;
        for n in 0..END * 60 / 1000 {
            let ms = n * 1000 / 60;
            let (says, reported) = off.says(from, ms);
            let is_secret = (CAME..GONE).contains(&ms);
            let come = match stall {
                Some((begins, long)) if (begins..begins + long).contains(&ms) => begins + long,
                _ => ms,
            } + 60;
            let mut send = |head: &[u8], says: u64, body: &[u8]| {
                let mut packet = head.to_vec();
                packet.extend(((says * 24) as u32).to_be_bytes());
                packet.extend(9_u32.to_be_bytes());
                packet.extend(body);
                packets.push((come, packet));
            };
            if n % 60 == 0 {
                let time = (3_900_000_000 << 32) + (ms << 32) / 1000;
                let mut head = vec![0x80, 200, 0, 6];
                head.extend(9_u32.to_be_bytes());
                head.extend(time.to_be_bytes());
                // What `send` adds after the timestamp stands for the counts.
                send(&head, reported, &[0; 4]);
            }
            // Every picture stands alone, so that each could be shown.
            for unit in [
                &[32 << 1, 1][..],
                &[33 << 1, 1],
                &[34 << 1, 1],
                &[20 << 1, 1, u8::from(is_secret)],
            ] {
                let [high, low] = number.to_be_bytes();
                send(&[0x80, 100, high, low], says, unit);
                number = number.wrapping_add(1);
            }
        }
        let mut packets = packets.into_iter().peekable();
        let mut held = VecDeque::new();
        let (mut secret, mut others) = (0, 0);
        for now in (0..END + 5000).step_by(10) {
            while let Some((come, packet)) = packets.next_if(|(come, _)| *come <= now) {
                reel.take(&packet, at(come), true);
                held.extend(std::iter::from_fn(|| viewer.frames.try_recv().ok()));
            }
            // As `follow` does it.
            if now % 100 != 0 {
                continue;
            }
            let fine = if (CAME + news_late..GONE + news_late).contains(&now) {
                Fine::None
            } else {
                let since = if now < CAME + news_late {
                    0
                } else {
                    GONE + news_late
                };
                self::fine(since, now, None, None)
            };
            while let Some(next) = held.front()
                && let made = next.made.map(tokio::time::Instant::into_std)
                && let Some(is_fine) = fine.allows(made, next.came.into_std())
                && let Some(frame) = held.pop_front()
            {
                if !is_fine {
                    continue;
                }
                // There can be several in one.
                for unit in frame.data.windows(7) {
                    match unit {
                        [0, 0, 0, 1, PICTURE, 1, 1] => secret += 1,
                        [0, 0, 0, 1, PICTURE, 1, _] => others += 1,
                        _ => {}
                    }
                }
            }
        }
        (secret, others)
    }

    #[test]
    fn no_picture_of_a_protected_app_goes_out_whatever_the_timestamps_say() {
        let mut offs = vec![Off::Never, Off::Ahead(2500)];
        offs.extend([1200, 8200, 8500, 10_000].map(Off::Stops));
        for with_reports in [true, false] {
            offs.extend([500, 1000, 2000].map(|by| Off::Back(by, with_reports)));
            offs.extend([200, 1000, 2500].map(|by| Off::Jumps(by, with_reports)));
            offs.extend([26, 97, 103, 150, 375].map(|speed| Off::Speed(speed, with_reports)));
        }
        // This only computes, which takes one processor half a minute.
        std::thread::scope(|at_once| {
            for offs in offs.chunks(offs.len().div_ceil(3)) {
                at_once.spawn(move || {
                    for &off in offs {
                        for from in [12_000, 19_000, 19_500, 20_500, 22_900] {
                            for news_late in [300, 1000, 1900] {
                                for stall in [
                                    None,
                                    Some((18_500, 5000)),
                                    Some((21_500, 1700)),
                                    Some((22_000, 4500)),
                                ] {
                                    let (secret, _) = goes_out(off, from, news_late, stall);
                                    assert_eq!(secret, 0, "{off:?} {from} {news_late} {stall:?}");
                                }
                            }
                        }
                    }
                });
            }
        });
    }

    #[test]
    fn the_others_go_out_again_soon_after_the_timestamps_were_off() {
        let (_, all) = goes_out(Off::Never, 0, 1000, None);
        assert!(all > 60 * 22, "{all}");
        for off in [
            Off::Ahead(2500),
            Off::Back(500, true),
            Off::Back(500, false),
        ] {
            let (_, others) = goes_out(off, 10_000, 1000, None);
            assert!(others > all - 60 * 5, "{off:?}: {others} of {all}");
        }
    }
}
