//! Lets an agent in from the iPhone: a page with one button that makes an
//! invitation, and what the owner sees in the terminal meanwhile.
//!
//! There are several ways to that page, and none needs a camera or eyes: `ohand`
//! opens it, or the owner types a short address and a code, or scans both. The
//! owner can also have the text copied on the computer. All of them give one
//! invitation with the usual rules.
//!
//! The iPhone does not trust the certificate that ohand makes, so the page is at the
//! [`Door`](super::shortcut::Door) with plain HTTP, where only the iPhone gets an
//! answer. Tailscale encrypts the way. An agent that controls the iPhone could do
//! there what its owner can. So the owner has control all the time, see [`Welcome`].
//!
//! Other pages in the browser of the iPhone cannot press the button: they get no
//! answer without the right `Origin`, do not know the code, and cannot show the page
//! in a frame. The code is behind a `#`, so it is never sent as part of an address.

use std::{
    future::Future,
    io::{self, IsTerminal, Write},
    pin::Pin,
    process::Stdio,
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{Next, from_fn},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::time::{Instant, sleep};

use super::{
    handover::{self, Inviting, LetGo, Take},
    invite::{self, Serving, look},
    login::Site,
    only,
    state::{Keys, Rights, Step, Store, Welcome},
};
use crate::{
    cli::{saved::Address, way},
    control::{Control, Front, Limits},
    ending::asked_to_end,
    identity::Pairing,
    native::Native,
    phone::{Error, Result},
};

pub(super) mod ask;
mod qr;

const SAFARI: &str = "com.apple.mobilesafari";
/// Agents get at most a picture or an input to its end.
const STOPPING: Duration = Duration::from_secs(40);
const POLL: Duration = Duration::from_millis(200);
/// From when Safari was told until the page is there.
const OPENING: Duration = Duration::from_secs(8);

// --- The page ---

/// `asks` is where another computer of the owner can ask, if there is such a place.
pub(super) fn routes(store: Store, asks: Option<String>) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/step", post(step))
        .route("/invite", post(make))
        .route("/answer", post(answer))
        // Not for other paths, which stay unknown.
        .route_layer(from_fn(guard))
        .layer(Extension(Asks(asks)))
        .with_state(store)
}

#[derive(Clone)]
struct Asks(Option<String>);

/// `check_site` made sure of the `Host`. Here a request that does something also has
/// to say that it comes from this page.
async fn guard(request: Request, next: Next) -> Response {
    let site = request.extensions().get::<Site>().map(|site| &*site.0);
    let is_own = only(request.headers(), header::ORIGIN).is_some_and(|o| Some(o) == site);
    let mut response = if is_own || request.method() == "GET" {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    };
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "same-origin"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    let own = HeaderValue::from_static("same-origin");
    headers.insert("cross-origin-resource-policy", own);
    response
}

const STYLE: &str = include_str!("welcome/page.css");
const SCRIPT: &str = include_str!("welcome/page.js");

/// It says nothing that not every page of ohand says, and uses up nothing.
async fn page(
    State(store): State<Store>,
    Extension(Asks(asks)): Extension<Asks>,
    headers: HeaderMap,
) -> Response {
    let rights = store.read().ok().and_then(|state| {
        let going_on = state.welcomed().filter(|w| w.is_going_on());
        going_on.map(|w| w.rights)
    });
    let is_korean = prefers_korean(only(&headers, header::ACCEPT_LANGUAGE).unwrap_or_default());
    let words = if is_korean { KOREAN } else { ENGLISH };
    let may = match rights.unwrap_or(Rights::ALL) {
        Rights { control: false, .. } => words.may_see,
        Rights { read: false, .. } => words.may_control,
        _ => words.may_both,
    };
    let mut page = include_str!("welcome/page.html").to_owned();
    let by_asking = asks.map_or(String::new(), |site| words.by_asking.replace("SITE", &site));
    for (name, value) in [
        ("lang", words.lang),
        ("rights", may),
        ("by_asking", &by_asking),
    ]
    .into_iter()
    .chain(words.rest.iter().copied())
    // Last, because they have braces of their own.
    .chain([("style", STYLE), ("script", SCRIPT)])
    {
        page = page.replace(&format!("{{{name}}}"), value);
    }
    let hash = |text: &str| BASE64_STANDARD.encode(Sha256::digest(text));
    let policy = format!(
        "default-src 'none'; style-src 'sha256-{}'; script-src 'sha256-{}'; connect-src 'self'; \
         form-action 'none'; frame-ancestors 'none'; base-uri 'none'",
        hash(STYLE),
        hash(SCRIPT)
    );
    ([(header::CONTENT_SECURITY_POLICY, policy)], Html(page)).into_response()
}

/// Whichever of the two comes first.
fn prefers_korean(languages: &str) -> bool {
    let first = languages.split(',').find_map(|language| {
        let language = language.trim().to_ascii_lowercase();
        match language.get(..2)? {
            "ko" => Some(true),
            "en" => Some(false),
            _ => None,
        }
    });
    first.unwrap_or(false)
}

struct Words {
    lang: &'static str,
    may_see: &'static str,
    may_control: &'static str,
    may_both: &'static str,
    /// With SITE where the address goes.
    by_asking: &'static str,
    rest: &'static [(&'static str, &'static str)],
}

const ENGLISH: Words = Words {
    lang: "en",
    may_see: "It can see this iPhone’s screen.",
    may_control: "It can control this iPhone.",
    may_both: "It can see this iPhone’s screen and control it.",
    by_asking: "An agent on another computer of yours can ask by itself. Keep this page open and \
                tell the agent to open SITE.",
    rest: &[
        ("title", "Invite an agent"),
        ("code", "Code from the computer"),
        ("wrong", "That code is not right, or its time is over."),
        ("to_copy", "Copy this for your agent"),
        ("copy", "Copy"),
        ("copy_again", "Copy again"),
        (
            "by_hand",
            "Touch and hold the text, then choose Select All and Copy.",
        ),
        ("text", "Text for your agent"),
        ("to_paste", "Paste it to your agent"),
        (
            "then",
            "This page changes by itself when your agent is connected.",
        ),
        ("elsewhere", "The invitation is made"),
        ("connected", "Your agent is connected"),
        (
            "try_it",
            "You can close this page. Try asking your agent to open the Calculator.",
        ),
        ("over", "This invitation is over"),
        (
            "again",
            "To make a new one, run “ohand invite” on the computer.",
        ),
        (
            "lost",
            "The computer does not answer. This page keeps trying.",
        ),
        (
            "encrypted",
            "Safari says “Not Secure”, but Tailscale encrypts everything between this iPhone and \
             your computer.",
        ),
        ("more", "More"),
        (
            "details",
            "The invitation lets in one agent, once, within 10 minutes. Until then, no other \
             agent can use this iPhone.",
        ),
        ("no_script", "This page needs JavaScript."),
        ("asks", "An agent on your computer asks"),
        ("computer", "Computer:"),
        ("owner", "Belongs to:"),
        ("number", "Number:"),
        (
            "compare",
            "Allow this only if your agent shows the same number.",
        ),
        ("allow", "Allow"),
        ("refuse", "Refuse"),
        ("allowed", "Allowed. The agent is getting its invitation."),
        ("refused", "Refused."),
        ("gone", "That agent is not waiting any more."),
        (
            "not_connected",
            "If your agent does not connect, press Control-C on the computer, run “ohand invite” \
             again, and let the agent ask again.",
        ),
    ],
};

const KOREAN: Words = Words {
    lang: "ko",
    may_see: "에이전트가 이 아이폰의 화면을 볼 수 있게 됩니다.",
    may_control: "에이전트가 이 아이폰을 조작할 수 있게 됩니다.",
    may_both: "에이전트가 이 아이폰의 화면을 보고 조작할 수 있게 됩니다.",
    by_asking: "내 다른 컴퓨터에 있는 에이전트는 스스로 물어볼 수 있습니다. 이 페이지를 열어 둔 채 \
                에이전트에게 SITE 을(를) 열라고 하세요.",
    rest: &[
        ("title", "에이전트 초대하기"),
        ("code", "컴퓨터에 나온 코드"),
        ("wrong", "코드가 맞지 않거나 시간이 지났습니다."),
        ("to_copy", "에이전트에게 줄 글을 복사하세요"),
        ("copy", "복사하기"),
        ("copy_again", "다시 복사하기"),
        (
            "by_hand",
            "글을 길게 누른 다음 전체 선택과 복사를 차례로 고르세요.",
        ),
        ("text", "에이전트에게 줄 글"),
        ("to_paste", "에이전트에게 붙여 넣으세요"),
        ("then", "에이전트가 연결되면 이 페이지가 저절로 바뀝니다."),
        ("elsewhere", "초대를 만들었습니다"),
        ("connected", "에이전트가 연결됐습니다"),
        (
            "try_it",
            "이 페이지는 닫아도 됩니다. 에이전트에게 계산기를 열어 달라고 해 보세요.",
        ),
        ("over", "이 초대는 끝났습니다"),
        (
            "again",
            "새로 초대하려면 컴퓨터에서 ohand invite를 실행하세요.",
        ),
        (
            "lost",
            "컴퓨터가 답하지 않습니다. 이 페이지가 계속 다시 물어봅니다.",
        ),
        (
            "encrypted",
            "사파리에 “보안 안 됨”이라고 나오지만, 이 아이폰과 컴퓨터 사이는 Tailscale이 모두 \
             암호화합니다.",
        ),
        ("more", "자세히"),
        (
            "details",
            "초대는 10분 안에 한 번, 에이전트 하나만 쓸 수 있습니다. 그때까지 다른 에이전트는 이 \
             아이폰을 쓸 수 없습니다.",
        ),
        ("no_script", "이 페이지에는 JavaScript가 필요합니다."),
        ("asks", "내 컴퓨터의 에이전트가 묻습니다"),
        ("computer", "컴퓨터:"),
        ("owner", "주인:"),
        ("number", "숫자:"),
        ("compare", "에이전트가 같은 숫자를 보여 줄 때만 허용하세요."),
        ("allow", "허용하기"),
        ("refuse", "거절하기"),
        ("allowed", "허용했습니다. 에이전트가 초대를 받는 중입니다."),
        ("refused", "거절했습니다."),
        ("gone", "그 에이전트는 더 기다리지 않습니다."),
        (
            "not_connected",
            "에이전트가 연결되지 않으면 컴퓨터에서 Control-C를 누르고 ohand invite를 다시 실행한 뒤, \
             에이전트에게 다시 물어보라고 하세요.",
        ),
    ],
};

/// The page asks this all the time. It says that the page is there.
async fn step(State(store): State<Store>, code: String) -> Response {
    let now = store.now();
    let step = store.update(|s| {
        let welcome = s.welcomed_with(now, &code)?;
        welcome.is_open = true;
        // Once it is allowed there is nothing left to answer.
        let waits = welcome.step == Step::Waiting && !welcome.is_answer();
        let plea = welcome.plea(now).filter(|_| waits);
        let asks =
            plea.map(|plea| json!({ "id": plea.id, "of": plea.computer, "number": plea.number }));
        Some(json!({ "step": welcome.step, "asks": asks, "answered": welcome.is_answer() }))
    });
    match step {
        Ok(Some(step)) => Json(step).into_response(),
        Ok(None) => StatusCode::FORBIDDEN.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

#[derive(serde::Deserialize)]
struct Answer {
    code: String,
    /// Of the one that the page shows.
    id: String,
    allows: bool,
}

/// The buttons for a computer that asks, see [`ask`].
async fn answer(State(store): State<Store>, Json(answer): Json<Answer>) -> Response {
    let now = store.now();
    let done = store.update(|s| {
        s.welcomed_with(now, &answer.code)?;
        Some(s.answer_plea(now, &answer.id, answer.allows))
    });
    match done {
        Ok(Some(is_there)) => Json(json!({ "done": is_there })).into_response(),
        Ok(None) => StatusCode::FORBIDDEN.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

/// The button. The text is only in this answer.
async fn make(State(store): State<Store>, Extension(_): Extension<Site>, code: String) -> Response {
    let now = store.now();
    let Ok(rights) = store.update(|s| s.welcomed_with(now, &code).map(|w| w.rights)) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(rights) = rights else {
        return StatusCode::FORBIDDEN.into_response();
    };
    match write(&store, rights) {
        Ok(Some(text)) => Json(json!({ "step": Step::Invited, "text": text })).into_response(),
        // Someone else was first, or it is over.
        Ok(None) => step(State(store), code).await,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

/// The text of the one invitation. `None` when there was one before, or it is over.
fn write(store: &Store, rights: Rights) -> Result<Option<String>> {
    let serving = look(store).map_err(|why| Error::Invalid(why.into()))?;
    let (message, code) = invite::write(store, &serving, rights)?;
    if !store.update(|s| s.invite_welcomed(store.now(), code))? {
        return Ok(None);
    }
    handover::owner_did(store, "invitation", "made");
    Ok(Some(message.text))
}

/// Ends what the command that began it left behind. Part of the server.
pub(super) async fn end_in_time(store: &Store) {
    loop {
        sleep(Duration::from_secs(1)).await;
        let now = store.now();
        let Ok(state) = store.read() else { continue };
        if state.is_lapsed(now) {
            let _ = store.update(|s| s.lapse(now));
        } else if let Some(welcome) = state.welcomed().filter(|w| w.is_going_on()) {
            // The owner may take control without the settings, which hold this.
            let is_owners = state.takes() != welcome.take();
            if is_owners || !handover::is_inviting(store) {
                let _ = store.update(|s| s.end_welcome_of(welcome.take()));
            }
        }
    }
}

// --- The terminal ---

/// What `ohand invite` was asked for.
pub struct Invite {
    /// What the owner calls the agent.
    pub name: String,
    pub rights: Rights,
    /// Show the QR code too. Screen readers would read every block of it.
    pub qr: bool,
}

/// What this needs from outside. The tests put a pretend owner in its place.
pub(super) trait Owner {
    fn say(&self, line: &str);
    /// The next line that the owner types. `None` when there will be none.
    fn line(&self) -> impl Future<Output = Option<String>>;
    /// Opens this address on the iPhone.
    fn open(&self, url: &str) -> impl Future<Output = Result<()>>;
    /// `false` when this computer has no clipboard.
    fn copy(&self, text: &str) -> bool;
}

/// Lets one agent in, with the owner at this terminal and at the iPhone. For `ohand
/// invite` and the end of `ohand setup`. `ohand serve` has to run. Returns whether
/// an agent is connected.
pub async fn let_in(store: &Store, invite: Invite) -> Result<bool> {
    let real = Real::new(store);
    tokio::select! {
        done = let_in_with(store, invite, &real) => done,
        () = asked_to_end() => {
            real.say("\nStopped. The invitation is worth nothing now.");
            Ok(false)
        }
    }
}

/// Ends it and returns control to the agents, however this command ends.
struct Going<'a, O: Owner> {
    store: &'a Store,
    owner: &'a O,
    inviting: Inviting,
    /// Nothing from before is running or held down.
    has_stopped: bool,
    /// The owner keeps control when this ends.
    keeps: bool,
}

impl<O: Owner> Drop for Going<'_, O> {
    fn drop(&mut self) {
        if self.keeps {
            return;
        }
        let take = self.inviting.take.count;
        let ended = self.store.update(|s| s.end_welcome_of(take));
        // Read again, because a take may be in a mark.
        match ended.and_then(|_| self.store.read()) {
            Err(_) => {
                complain!("warning: agents may still be kept out. `ohand give` lets them in again");
            }
            // As with Ctrl-C while this still waits for it.
            Ok(state) if !self.has_stopped && !state.is_taken() => self.owner.say(
                "\nAgents have control again, but it is not known whether the one that used the \
                 iPhone stopped before.",
            ),
            Ok(_) => {}
        }
    }
}

pub(super) async fn let_in_with(store: &Store, invite: Invite, owner: &impl Owner) -> Result<bool> {
    let serving = look(store).map_err(|why| Error::Invalid(why.into()))?;
    let (iphone, name) = (&serving.iphone, invite.name.clone());
    let mut going = Going {
        store,
        owner,
        inviting: handover::take_to_invite(store, iphone, name, invite.rights)?,
        has_stopped: false,
        keeps: false,
    };
    if !stopped(store, &going.inviting.take).await {
        going.keeps = true;
        handover::keep(store, &going.inviting)?;
        return Err(Error::Invalid(
            "nobody was invited, because the agent that used the iPhone did not surely stop. You \
             have control now. Look at the iPhone, then run `ohand give` and try again"
                .into(),
        ));
    }
    going.has_stopped = true;
    let Inviting { take, keys, .. } = &going.inviting;
    introduce(owner, &invite, &serving, keys);
    let page = serving.page.as_ref().ok();
    let url = page.map(|page| format!("{}/#{}", page[0], keys.link));
    let connected = follow(store, owner, take.count, url.as_deref()).await?;
    // This returns control, unless it was the owner's before or is by now.
    drop(going);
    if store.read()?.is_taken() {
        owner.say("You still have control. `ohand give` returns it to the agents.");
    }
    Ok(connected)
}

/// Whether nothing from before is running or held down.
async fn stopped(store: &Store, take: &Take) -> bool {
    let until = Instant::now() + STOPPING;
    loop {
        match handover::wait(store, take, Duration::ZERO) {
            LetGo::Released => return true,
            LetGo::NoAnswer if Instant::now() < until => sleep(POLL).await,
            _ => return false,
        }
    }
}

const COPY: &str = "Type c and press Return, and ohand copies the text for your agent here.";

const ONCE: &str = "The invitation is made already, and ohand gives its text only once. To start \
                    again, press Control-C here and run the command again.";

/// The ways, in words first.
fn introduce(owner: &impl Owner, invite: &Invite, serving: &Serving, keys: &Keys) {
    owner.say(&format!("Invite an agent. It may {}.", invite.rights));
    owner.say("Until it is connected, no other agent can use the iPhone.\n");
    let page = match &serving.page {
        Ok(page) => page,
        Err(why) => {
            owner.say(COPY);
            return owner.say(&format!("The iPhone cannot open the page: {why}."));
        }
    };
    owner.say("Unlock the iPhone and press Return here. ohand opens a page on it.\n");
    owner.say("Other ways:");
    owner.say(COPY);
    let shortest = page.last().unwrap_or(&page[0]);
    // With spaces, screen readers say one digit at a time.
    let digits: Vec<String> = keys.code.chars().map(String::from).collect();
    owner.say(&format!(
        "On the iPhone, open {shortest} in Safari and enter the code {}.",
        digits.join(" ")
    ));
    if invite.qr
        && let Some(lines) = qr::lines(&format!("{}/#{}", page[0], keys.link))
    {
        owner.say("Point the camera of the iPhone at this:\n");
        lines.iter().for_each(|line| owner.say(line));
    }
    owner.say("");
}

type Opening<'a> = Pin<Box<dyn Future<Output = Result<()>> + 'a>>;

/// Until an agent is connected or it is over.
async fn follow(store: &Store, owner: &impl Owner, take: u64, url: Option<&str>) -> Result<bool> {
    let mut opening: Option<Opening> = None;
    // Safari was told, but the page did not say anything yet.
    let mut until: Option<Instant> = None;
    let mut listens = true;
    let mut before = (Step::Waiting, false);
    loop {
        let line = tokio::select! {
            line = owner.line(), if listens => Some(line),
            opened = async { opening.as_mut().expect("there is one").await }, if opening.is_some() => {
                opening = None;
                match opened {
                    Ok(()) => until = Some(Instant::now() + OPENING),
                    Err(why) => owner.say(&not_open(&why.to_string())),
                }
                None
            }
            () = sleep(POLL) => None,
        };
        let state = store.read()?;
        // There may be a newer one, which another terminal began.
        let Some(welcome) = state.welcomed().filter(|w| w.take() == take) else {
            return Ok(over(owner, false));
        };
        if welcome.is_going_on() && !handover::is_served(store) {
            owner
                .say("`ohand serve` ended, so the invitation is over. Start it, and invite again.");
            return Ok(false);
        }
        // Whether it is open only matters until the button is pressed.
        let is_open = welcome.is_open && welcome.step == Step::Waiting;
        let now = (welcome.step, is_open);
        if now != before {
            match now {
                (Step::Waiting, _) => {
                    until = None;
                    owner.say("The page is open on the iPhone. Press “Invite an agent” there.");
                }
                (Step::Invited, _) => {
                    until = None;
                    owner.say(if welcome.is_answer() {
                        "You allowed it. The agent on your other computer gets the invitation. If \
                         it does not connect, press Control-C here and run the command again."
                    } else {
                        "The invitation is made. Paste the text to your agent."
                    });
                }
                (Step::Connected, _) => {
                    owner.say(&connected(&state, welcome).await);
                    return Ok(true);
                }
                (Step::Over, _) => return Ok(over(owner, welcome.is_guessed_out())),
            }
            before = now;
        }
        if until.is_some_and(|until| until < Instant::now()) {
            until = None;
            owner.say(&not_open("the iPhone did not load it"));
        }
        match line {
            None => {}
            Some(None) => listens = false,
            Some(Some(line)) => match (line.trim(), url) {
                ("c" | "C", _) => match write(store, welcome.rights)? {
                    Some(text) if owner.copy(&text) => {
                        before = (Step::Invited, false);
                        owner.say("Copied. Paste the text to your agent.");
                    }
                    Some(text) => {
                        before = (Step::Invited, false);
                        owner.say("Give this text to your agent:\n");
                        owner.say(&text);
                    }
                    None => owner.say(ONCE),
                },
                ("", Some(url)) if opening.is_none() && until.is_none() => {
                    owner.say("Opening the page on the iPhone.");
                    opening = Some(Box::pin(owner.open(url)));
                }
                _ => owner.say(COPY),
            },
        }
    }
}

fn not_open(why: &str) -> String {
    format!("The page did not open: {why}. Press Return to try again. Or: {COPY}")
}

fn over(owner: &impl Owner, is_guessed_out: bool) -> bool {
    owner.say(if is_guessed_out {
        "The invitation is over, because a wrong code was entered on the iPhone five times. Run \
         `ohand invite` for a new one."
    } else {
        "The invitation is over, and nobody used it. Run `ohand invite` for a new one."
    });
    false
}

async fn connected(state: &super::state::State, welcome: &Welcome) -> String {
    let came = |c: &&super::state::Connection| {
        c.invitation.is_some() && c.invitation == welcome.invitation
    };
    let device = state.connections.values().find(came).and_then(|c| c.device);
    let from = match device {
        Some(ip) => format!(" from {}", way::devices(&[ip]).await[0]),
        // An app that opened a login page is still on its way.
        None => String::new(),
    };
    format!("Your agent is connected{from}. Try asking it to open the Calculator.")
}

struct Real<'a> {
    store: &'a Store,
    lines: tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<String>>,
}

impl<'a> Real<'a> {
    fn new(store: &'a Store) -> Self {
        let (typed, lines) = tokio::sync::mpsc::unbounded_channel();
        // Waiting for a line cannot be stopped, so it gets a thread of its own.
        std::thread::spawn(move || {
            for line in io::stdin().lines().map_while(io::Result::ok) {
                if typed.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            store,
            lines: tokio::sync::Mutex::new(lines),
        }
    }
}

impl Owner for Real<'_> {
    fn say(&self, line: &str) {
        say!("{line}");
    }

    async fn line(&self) -> Option<String> {
        self.lines.lock().await.recv().await
    }

    async fn open(&self, url: &str) -> Result<()> {
        let failed = |why: &str| Error::Invalid(why.into());
        let serving = look(self.store).map_err(failed)?;
        if serving.iphone == super::PRETEND {
            return Err(failed(&format!(
                "this is a pretend iPhone. Open {url} in a browser on this computer"
            )));
        }
        let iphone = Address::load(self.store.dir())?
            .filter(|saved| {
                let pairing = Pairing::read(&saved.pairing_file);
                pairing.is_ok_and(|pairing| pairing.iphone() == serving.iphone)
            })
            .ok_or_else(|| failed("`ohand serve` runs for another iPhone than the saved one"))?;
        open(self.store, &iphone, url).await
    }

    fn copy(&self, text: &str) -> bool {
        // The clipboard over there is not the one in front of the owner.
        std::env::var_os("SSH_CONNECTION").is_none() && copy(text)
    }
}

/// Opens a page in Safari, after the same questions as before every input. The
/// server let go of the iPhone and does nothing with it, because the owner has
/// control.
async fn open(store: &Store, iphone: &Address, url: &str) -> Result<()> {
    let failed = |why: &str| Err(Error::Invalid(why.into()));
    let Address {
        host,
        port,
        pairing_file,
        proxy,
    } = iphone;
    // Both at once, because each takes many trips to the iPhone and back.
    let control = Control::start(super::begin::tailscale(iphone.clone()), Limits::default());
    let (front, native) = tokio::join!(
        control.front(),
        Native::over_network(*host, *port, pairing_file, *proxy)
    );
    control.close().await;
    let mut native = native?;
    let state = store.read()?;
    match front {
        Ok(Front::Locked) => return failed("the iPhone is locked. Unlock it first"),
        Ok(Front::App(app)) if state.is_protected(&app) => {
            return failed("a protected app is open on the iPhone. Leave it first");
        }
        Ok(Front::App(_) | Front::Home) => {}
        _ => return failed("the iPhone does not say what is open on it"),
    }
    if state.is_protected(SAFARI) {
        return failed("Safari is a protected app");
    }
    if !state.welcomed().is_some_and(|w| w.step == Step::Waiting) {
        return failed("it is not needed any more");
    }
    native.open_page(SAFARI, url).await
}

/// Puts it where the owner can paste it.
fn copy(text: &str) -> bool {
    let programs: &[&[&str]] = if cfg!(target_os = "macos") {
        &[&["/usr/bin/pbcopy"]]
    } else if cfg!(windows) {
        &[&["clip.exe"]]
    } else {
        &[&["wl-copy"], &["xclip", "-selection", "clipboard"]]
    };
    programs.iter().any(|program| {
        let child = std::process::Command::new(program[0])
            .args(&program[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        child.is_ok_and(|mut child| {
            let given = child
                .stdin
                .take()
                .map(|mut to| to.write_all(text.as_bytes()));
            matches!(given, Some(Ok(()))) && child.wait().is_ok_and(|status| status.success())
        })
    })
}

/// Whether the owner can answer here.
pub fn is_at_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// Whether a QR code would be more than noise here.
pub fn shows_pictures() -> bool {
    std::env::var_os("TERM").is_none_or(|kind| kind != "dumb")
}
