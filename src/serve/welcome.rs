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

use std::{future::Future, io::Write, pin::Pin, process::Stdio, time::Duration};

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
    invite::{self, look},
    login::Site,
    only,
    state::{Keys, Plea, Rights, Step, Store, Welcome},
};
use crate::{
    cli::{
        cause::Cause,
        saved::Address,
        setup::{
            sentence,
            words::{Language, Line, Words as Said},
        },
        terminal::{Terminal, letter},
        way::{self, Device},
    },
    control::{Control, Front, Limits},
    ending::asked_to_end,
    identity::Pairing,
    native::Native,
    pair::spread,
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
/// Between two looks whether the iPhone is still locked.
const LOCKED: Duration = Duration::from_secs(3);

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
    let going_on = store.read().ok().and_then(|state| {
        let going_on = state.welcomed().filter(|w| w.is_going_on());
        going_on.map(|w| (w.rights, w.starts))
    });
    let (rights, starts) = going_on.unwrap_or((Rights::ALL, false));
    let is_korean = prefers_korean(only(&headers, header::ACCEPT_LANGUAGE).unwrap_or_default());
    let words = if is_korean { KOREAN } else { ENGLISH };
    let may = match rights {
        Rights { control: false, .. } => words.may_see,
        Rights { read: false, .. } => words.may_control,
        _ => words.may_both,
    };
    let mut page = include_str!("welcome/page.html").to_owned();
    let by_asking = asks.map_or(String::new(), |site| words.by_asking.replace("SITE", &site));
    let (starts, try_it) = match starts {
        true => (format!("<p>{}</p>", words.starts), words.started),
        false => (String::new(), words.try_it),
    };
    for (name, value) in [
        ("lang", words.lang),
        ("rights", may),
        ("starts", &starts),
        ("try_it", try_it),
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
    /// For an invitation that lets the agent do something at once.
    starts: &'static str,
    started: &'static str,
    try_it: &'static str,
    /// With SITE where the address goes.
    by_asking: &'static str,
    rest: &'static [(&'static str, &'static str)],
}

const ENGLISH: Words = Words {
    lang: "en",
    may_see: "It can see this iPhone’s screen.",
    may_control: "It can control this iPhone.",
    may_both: "It can see this iPhone’s screen and control it.",
    starts: "After you paste the invitation or allow it, your agent is asked to open Calculator \
             and press 7 once only at zero with no calculation in progress.",
    started: "You can close this page. Your agent now opens Calculator. If it already shows 7, \
              your agent should leave it alone.",
    try_it: "You can close this page. Try asking your agent to open the Calculator.",
    by_asking: "An agent on another computer of yours can ask by itself. Keep this page open and \
                tell the agent to open SITE.",
    rest: &[
        ("title", "Let an agent use this iPhone"),
        ("invite", "Invite an agent"),
        ("code", "Six digits from the computer"),
        (
            "wrong",
            "Those digits are not right, or their time is over.",
        ),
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
        ("over", "This invitation is over"),
        (
            "again",
            "To make a new one, do what the computer says, or run “ohand invite” there.",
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
            "If your agent does not connect, press Control-C on the computer, run the same \
             command again, and let the agent ask again.",
        ),
    ],
};

const KOREAN: Words = Words {
    lang: "ko",
    may_see: "에이전트가 이 아이폰의 화면을 볼 수 있게 됩니다.",
    may_control: "에이전트가 이 아이폰을 조작할 수 있게 됩니다.",
    may_both: "에이전트가 이 아이폰의 화면을 보고 조작할 수 있게 됩니다.",
    starts: "초대를 붙여 넣거나 허용하면 에이전트가 계산기를 엽니다. 진행 중인 계산 없이 표시가 0일 때만 7을 한 번 누르도록 요청합니다.",
    started: "이 페이지는 닫아도 됩니다. 계산기에 이미 7이 표시되면 에이전트는 그대로 두어야 합니다.",
    try_it: "이 페이지는 닫아도 됩니다. 에이전트에게 계산기를 열어 달라고 해 보세요.",
    by_asking: "내 다른 컴퓨터에 있는 에이전트는 스스로 물어볼 수 있습니다. 이 페이지를 열어 둔 채 \
                에이전트에게 이 주소를 열라고 하세요. SITE",
    rest: &[
        ("title", "이 아이폰을 쓸 에이전트"),
        ("invite", "에이전트 초대하기"),
        ("code", "컴퓨터에 나온 숫자 여섯 개"),
        ("wrong", "숫자가 맞지 않거나 시간이 지났습니다."),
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
        ("over", "이 초대는 끝났습니다"),
        (
            "again",
            "새로 초대하려면 컴퓨터에 나온 안내를 따르거나, 컴퓨터에서 ohand invite를 실행하세요.",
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
            "에이전트가 연결되지 않으면 컴퓨터에서 Control-C를 누르고 같은 명령을 다시 실행한 뒤, \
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
    let serving = look(store).map_err(Error::Invalid)?;
    let starts = store.read()?.welcomed().is_some_and(|w| w.starts);
    let (message, code) = invite::write(store, &serving, rights, starts)?;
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
    /// The agent tries the iPhone as soon as it is connected, if it may see and control it.
    pub starts: bool,
}

/// Why the page is not on the iPhone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NotOpen {
    /// It opens once the owner unlocked the iPhone.
    Locked,
    Because(String),
}

impl From<Error> for NotOpen {
    fn from(e: Error) -> Self {
        let why = e.to_string();
        match Cause::of(&why) {
            Cause::Locked => Self::Locked,
            _ => Self::Because(why),
        }
    }
}

type Opened = std::result::Result<(), NotOpen>;

/// What this needs from outside. The tests put a pretend owner in its place.
pub(super) trait Owner {
    fn say(&self, words: &Said);
    /// What nobody wants to hear, as it is.
    fn show(&self, text: &str);
    /// The next line that the owner types. `None` when there will be none.
    fn line(&self) -> impl Future<Output = Option<String>>;
    /// Opens this address on the iPhone.
    fn open(&self, url: &str) -> impl Future<Output = Opened>;
    /// `false` when this computer has no clipboard.
    fn copy(&self, text: &str) -> bool;
}

/// Lets one agent in, with the owner at this terminal and at the iPhone. `ohand serve`
/// has to run. Returns the hash of the invitation when an agent used it. Ends the
/// invitation when it is dropped.
pub async fn let_in(store: &Store, invite: Invite, terminal: &Terminal) -> Result<Option<String>> {
    let_in_with(store, invite, &Real { store, terminal }).await
}

/// [`let_in`] as a command of its own, until Ctrl-C.
pub async fn let_in_until_stopped(store: &Store, invite: Invite) -> Result<bool> {
    let terminal = Terminal::new();
    let done = tokio::select! {
        done = let_in(store, invite, &terminal) => Some(done?.is_some()),
        () = asked_to_end() => None,
    };
    if done.is_none() {
        // The agent may have come at the last moment.
        let welcomed = store
            .read()
            .ok()
            .and_then(|state| Some(state.welcomed()?.step));
        terminal.say(&match welcomed {
            Some(Step::Connected) => Line::AgentStays.into(),
            _ => Line::InviteStopped.into(),
        });
    }
    if done == Some(false) {
        terminal.say(&Line::InviteLater.into());
    }
    Ok(done.unwrap_or(false))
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
                self.owner.say(&Line::StillKeptOut.into());
            }
            // As with Ctrl-C while this still waits for it.
            Ok(state) if !self.has_stopped && !state.is_taken() => {
                self.owner.say(&Line::MayNotHaveStopped.into())
            }
            Ok(_) => {}
        }
    }
}

pub(super) async fn let_in_with(
    store: &Store,
    invite: Invite,
    owner: &impl Owner,
) -> Result<Option<String>> {
    let serving = look(store).map_err(Error::Invalid)?;
    let has_others = !store.read()?.connections.is_empty();
    let (iphone, name) = (&serving.iphone, invite.name.clone());
    let mut going = Going {
        store,
        owner,
        inviting: handover::take_to_invite(store, iphone, name, invite.rights, invite.starts)?,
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
    owner.say(&may(invite.rights).into());
    if invite.starts && invite.rights == Rights::ALL {
        owner.say(&Line::WillTry.into());
    }
    if has_others {
        owner.say(&Line::OthersWait.into());
    }
    let talk = Talk {
        store,
        owner,
        take: take.count,
        keys,
        page: serving.page,
        rights: invite.rights,
    };
    let invitation = talk.follow().await?;
    // This returns control, unless it was the owner's before or is by now.
    drop(going);
    if store.read()?.is_taken() {
        owner.say(&Line::YouHaveControl.into());
    }
    Ok(invitation)
}

fn may(rights: Rights) -> Line {
    match rights {
        Rights { control: false, .. } => Line::MaySee,
        Rights { read: false, .. } => Line::MayControl,
        _ => Line::MayBoth,
    }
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

fn invited(welcome: &Welcome) -> Line {
    match welcome.is_answer() {
        true => Line::Allowed,
        false => Line::Invited,
    }
}

type Opening<'a> = Pin<Box<dyn Future<Output = Opened> + 'a>>;

/// What the owner hears and types while one invitation goes on.
struct Talk<'a, O> {
    store: &'a Store,
    owner: &'a O,
    /// Which invitation this is about.
    take: u64,
    keys: &'a Keys,
    /// The addresses of the page, the shortest one last.
    page: std::result::Result<Vec<String>, String>,
    rights: Rights,
}

impl<O: Owner> Talk<'_, O> {
    fn url(&self) -> Option<String> {
        let page = self.page.as_ref().ok()?;
        Some(format!("{}/#{}", page.first()?, self.keys.link))
    }

    fn say(&self, line: Line) {
        self.owner.say(&line.into());
    }

    fn say_ways(&self) {
        match &self.page {
            Ok(_) => {
                self.say(Line::PressReturn);
                self.say(Line::OtherWays);
            }
            Err(why) => self.owner.say(&Said::with(Line::NoPage, sentence(why))),
        }
    }

    /// Until an agent is connected or it is over.
    async fn follow(&self) -> Result<Option<String>> {
        self.say(Line::MustReach);
        self.say_ways();
        let url = self.url();
        let mut opening: Option<Opening> = None;
        // Safari was told, but the page did not say anything yet.
        let mut until: Option<Instant> = None;
        let mut listens = true;
        let mut is_locked = false;
        let mut before = (Step::Waiting, false);
        // Which other computer asks, as the page shows it.
        let mut asks: Option<String> = None;
        loop {
            let line = tokio::select! {
                line = self.owner.line(), if listens => {
                    listens = line.is_some();
                    line
                }
                opened = async { opening.as_mut().expect("there is one").await }, if opening.is_some() => {
                    opening = None;
                    match opened {
                        Ok(()) => until = Some(Instant::now() + OPENING),
                        Err(NotOpen::Locked) => {
                            if !std::mem::replace(&mut is_locked, true) {
                                self.say(Line::PageLocked);
                            }
                            // It asks everything again, and not after the code ended.
                            opening = url.as_deref().map(|url| self.open_later(url));
                        }
                        Err(NotOpen::Because(why)) => self.say_not_open(&why),
                    }
                    None
                }
                () = sleep(POLL) => None,
            };
            let state = self.store.read()?;
            // There may be a newer one, which another terminal began.
            let Some(welcome) = state.welcomed().filter(|w| w.take() == self.take) else {
                self.say(Line::NobodyCameIn);
                return Ok(None);
            };
            if welcome.is_going_on() && !handover::is_served(self.store) {
                self.say(Line::ServerEnded);
                return Ok(None);
            }
            // Whether it is open only matters until the button is pressed.
            let is_open = welcome.is_open && welcome.step == Step::Waiting;
            let now = (welcome.step, is_open);
            if now != before {
                until = None;
                opening = None;
                match welcome.step {
                    Step::Waiting => self.say(Line::IsOpen),
                    Step::Invited => self.say(invited(welcome)),
                    Step::Connected => {
                        self.owner.say(&connected(&state, welcome).await);
                        return Ok(Some(welcome.invitation.clone().unwrap_or_default()));
                    }
                    Step::Over => {
                        self.say(match welcome.is_guessed_out() {
                            true => Line::GuessedOut,
                            false => Line::NobodyCameIn,
                        });
                        return Ok(None);
                    }
                }
                before = now;
            }
            let waits = welcome.step == Step::Waiting && !welcome.is_answer();
            let plea = welcome.plea(self.store.now()).filter(|_| waits);
            if plea.map(|plea| &plea.id) != asks.as_ref() {
                match plea {
                    Some(plea) => self.say_who_asks(plea),
                    None if waits => self.say(Line::AsksNoMore),
                    None => {}
                }
                asks = plea.map(|plea| plea.id.clone());
            }
            if until.is_some_and(|until| until < Instant::now()) {
                until = None;
                self.say_not_open("the iPhone did not load it");
            }
            let Some(line) = line else { continue };
            match (letter(&line).as_str(), &url) {
                ("c", _) => {
                    if self.copy()? {
                        opening = None;
                        before = (Step::Invited, false);
                    }
                }
                ("h", Some(_)) => self.say(Line::MoreWays),
                ("a", Some(_)) => self.say_address(),
                ("s", Some(_)) => {
                    let spelled = |language| spell(self.shortest(), language);
                    self.owner.say(&Said::of(Line::Spelled, spelled));
                }
                ("q", Some(url)) => match qr::lines(url) {
                    Some(lines) => {
                        self.say(Line::QrBelow);
                        lines.iter().for_each(|line| self.owner.show(line));
                    }
                    None => self.say_address(),
                },
                ("", Some(url)) if before == (Step::Waiting, false) => {
                    // Pressing it again tries at once.
                    if until.is_none() && (opening.is_none() || is_locked) {
                        if !is_locked {
                            self.say(Line::Opening);
                        }
                        opening = Some(Box::pin(self.owner.open(url)));
                    }
                }
                ("", _) if before.0 == Step::Invited => self.say(invited(welcome)),
                ("", _) if before.1 => match plea {
                    Some(plea) => self.say_who_asks(plea),
                    None => self.say(Line::IsOpen),
                },
                _ => self.say_ways(),
            }
        }
    }

    /// For an owner who does not look at the iPhone.
    fn say_who_asks(&self, plea: &Plea) {
        let name = plea.computer.name.chars().filter(|c| !c.is_control());
        let name: String = name.collect();
        self.owner.say(&Said::with(Line::Asks, name));
        let number = spread(&plea.number, ", ");
        self.owner.say(&Said::with(Line::AsksWith, number));
    }

    fn open_later<'b>(&'b self, url: &'b str) -> Opening<'b> {
        Box::pin(async move {
            sleep(LOCKED).await;
            self.owner.open(url).await
        })
    }

    fn say_not_open(&self, why: &str) {
        self.owner.say(&Said::with(Line::NotOpen, sentence(why)));
    }

    fn shortest(&self) -> &str {
        let last = self.page.as_ref().ok().and_then(|page| page.last());
        last.map_or("", String::as_str)
    }

    fn say_address(&self) {
        // Safari adds it by itself.
        let short = self.shortest().trim_start_matches("http://");
        self.owner.say(&Said::with(Line::ShortAddress, short));
        let digits = spread(&self.keys.code, ", ");
        self.owner.say(&Said::with(Line::PageDigits, digits));
    }

    /// Whether this made the invitation.
    fn copy(&self) -> Result<bool> {
        let Some(text) = write(self.store, self.rights)? else {
            self.say(Line::OnlyOnce);
            return Ok(false);
        };
        if self.owner.copy(&text) {
            self.say(Line::Copied);
        } else {
            self.say(Line::GiveText);
            self.owner.show(&text);
            self.say(Line::TextEnds);
        }
        Ok(true)
    }
}

/// For whoever writes an address down by ear.
fn spell(address: &str, language: Language) -> String {
    let address = address.trim_start_matches("http://");
    let letters = address.chars().map(|c| {
        let (english, korean) = match c {
            '-' => ("hyphen", "하이픈"),
            '.' => ("dot", "점"),
            ':' => ("colon", "콜론"),
            '/' => ("slash", "빗금"),
            c => return c.to_string(),
        };
        match language {
            Language::English => english.to_owned(),
            Language::Korean => korean.to_owned(),
        }
    });
    letters.collect::<Vec<_>>().join(", ")
}

async fn connected(state: &super::state::State, welcome: &Welcome) -> Said {
    let came = |c: &&super::state::Connection| {
        c.invitation.is_some() && c.invitation == welcome.invitation
    };
    let device = state.connections.values().find(came).and_then(|c| c.device);
    // An app that opened a login page is still on its way.
    let Some(ip) = device else {
        return Line::AgentConnected.into();
    };
    let device = way::devices(&[ip]).await.into_iter().next();
    let device = device.unwrap_or(Device::Unknown(ip));
    Said::of(Line::AgentConnectedFrom, |language| {
        match (&device, language) {
            // The owner has just given it the text, and a proxy would only confuse.
            (Device::This, Language::English) => "this computer".into(),
            (Device::This, Language::Korean) => "이 컴퓨터".into(),
            (device, language) => device.told_in(language),
        }
    })
}

struct Real<'a> {
    store: &'a Store,
    terminal: &'a Terminal,
}

impl Owner for Real<'_> {
    fn say(&self, words: &Said) {
        self.terminal.say(words);
    }

    fn show(&self, text: &str) {
        self.terminal.show(text);
    }

    async fn line(&self) -> Option<String> {
        self.terminal.line().await
    }

    async fn open(&self, url: &str) -> Opened {
        let failed = |why: &str| NotOpen::Because(why.into());
        let serving = look(self.store).map_err(NotOpen::Because)?;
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
        copy(text)
    }
}

/// Opens a page in Safari, after the same questions as before every input. The
/// server let go of the iPhone and does nothing with it, because the owner has
/// control.
async fn open(store: &Store, iphone: &Address, url: &str) -> Opened {
    let failed = |why: &str| Err(NotOpen::Because(why.into()));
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
        Ok(Front::Locked) => return Err(NotOpen::Locked),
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
    Ok(native.open_page(SAFARI, url).await?)
}

/// Puts it where the owner can paste it.
pub fn copy(text: &str) -> bool {
    // The clipboard over there is not the one in front of the owner.
    if std::env::var_os("SSH_CONNECTION").is_some() {
        return false;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_can_be_written_down_by_ear() {
        assert_eq!(
            spell("http://my-mac.x:77", Language::English),
            "m, y, hyphen, m, a, c, dot, x, colon, 7, 7"
        );
        assert_eq!(
            spell("my-mac.x", Language::Korean),
            "m, y, 하이픈, m, a, c, 점, x"
        );
    }
}
