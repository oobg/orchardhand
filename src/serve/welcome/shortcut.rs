//! The owner runs `ask on --iphone`. Only a short-lived, single-use code goes
//! to Safari in a fragment. The page needs the new address before the tap, as
//! copying on HTTP must be synchronous. Activate it only after the copy succeeds
//! and we have checked again that the owner still has control.

use std::{fs, io};

use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    middleware::from_fn,
    response::Response,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use super::{NotOpen, SAFARI, STYLE, guard, open, prefers_korean, protected_page, saved_iphone};
use crate::{
    cli::why,
    phone::{Error, Result},
    serve::{
        connections::read_body,
        handover, invite, only,
        shortcut::{APP, save_key},
        state::{self, Store, hash, same, secret},
        voice,
    },
};

const FILE: &str = "ask-setup.json";
const PATH: &str = "/ask-setup";
const LIFE: u64 = 120;

#[derive(Serialize, Deserialize)]
struct Setup {
    take: u64,
    generation: u64,
    until: u64,
    /// Only hashes go on disk. Each works for just one transition.
    proof: Proof,
}

#[derive(Serialize, Deserialize)]
enum Proof {
    Link(String),
    Prepared(String),
}

impl Setup {
    fn current(&self, store: &Store, state: &state::State) -> bool {
        state.is_taken()
            && state.takes() == self.take
            && state.generation() == self.generation
            && !state.welcomed().is_some_and(|w| w.is_going_on())
            && state.is_protected(APP)
            && !state.is_protected(SAFARI)
            && store.now() < self.until
            && handover::released(store, self.take) == Some(true)
    }

    fn save(&self, store: &Store) -> Result<()> {
        let data = serde_json::to_vec(self).map_err(io::Error::from);
        data.and_then(|data| store.replace(FILE, &data))
            .map_err(|_| Error::Invalid("could not save the shortcut setup".into()))
    }
}

/// Under the same lock as a key change. An older page must never undo `ask off`.
pub(in crate::serve) fn cancel(store: &Store) -> Result<()> {
    match fs::remove_file(store.dir().join(FILE)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(Error::Invalid("could not end the shortcut setup".into()))
        }
        _ => Ok(()),
    }
}

fn begin(store: &Store, iphone: &str, site: &str) -> Result<(Setup, String)> {
    let lock = store.lock(true)?;
    let state = store.load_locked(&lock)?;
    if !state.is_for(iphone) {
        return Err(invite::another_server());
    }
    if !state.is_protected(APP) {
        return Err(why::SHORTCUTS_OPEN.error(&[APP]));
    }
    if state.is_protected(SAFARI) {
        return Err(Error::Invalid("Safari is a protected app".into()));
    }
    let code = secret();
    let setup = Setup {
        take: state.takes(),
        generation: state.generation(),
        until: store.now() + LIFE,
        proof: Proof::Link(hash(&code)),
    };
    if !setup.current(store, &state) {
        return Err(Error::Invalid(
            "run `ohand take` first and wait until all input has stopped".into(),
        ));
    }
    setup.save(store)?;
    Ok((setup, format!("{site}{PATH}#{code}")))
}

#[cfg(test)]
pub(in crate::serve) fn link(store: &Store, iphone: &str, site: &str) -> Result<String> {
    begin(store, iphone, site).map(|(_, url)| url)
}

pub async fn open_on_iphone(store: &Store) -> Result<()> {
    let serving = invite::look(store).map_err(Error::Invalid)?;
    let take = serving
        .shortcut
        .map_err(|why| why::ASKING_CLOSED.error(&[&why]))?;
    let site = take
        .strip_suffix(crate::serve::shortcut::PATH)
        .ok_or_else(invite::another_server)?;
    let iphone = saved_iphone(store, &serving.iphone)?;
    let (setup, url) = begin(store, &serving.iphone, site)?;
    // An error from the phone may quote the entire address.
    open(store, &iphone, &url, |state| setup.current(store, state))
        .await
        .map_err(|why| Error::Invalid(match why {
            NotOpen::Locked => "unlock the iPhone and run `ohand ask on --iphone` again",
            NotOpen::Because(_) => "could not open Safari. Leave any protected app, check the connection and run `ohand ask on --iphone` again",
        }.into()))
}

/// On the iPhone-only listener with the same Host, Origin and page rules as invitations.
pub(in crate::serve) fn routes(store: Store) -> Router {
    Router::new()
        .route(PATH, get(page))
        .route("/ask-setup/prepare", post(prepare))
        .route("/ask-setup/enable", post(enable))
        .route_layer(from_fn(guard))
        .with_state(store)
}

fn pending(store: &Store, lock: &fs::File) -> Option<Setup> {
    let setup: Setup = serde_json::from_slice(&store.whole_locked(lock, FILE).ok()?).ok()?;
    setup
        .current(store, &store.load_locked(lock).ok()?)
        .then_some(setup)
}

/// Neither a bad request nor an error message can quote the credential.
async fn credential(body: Body) -> std::result::Result<String, StatusCode> {
    let bytes = read_body(body, 43).await?;
    String::from_utf8(bytes.to_vec()).map_err(|_| StatusCode::FORBIDDEN)
}

async fn prepare(
    State(store): State<Store>,
    body: Body,
) -> std::result::Result<String, StatusCode> {
    let code = credential(body).await?;
    let denied = StatusCode::FORBIDDEN;
    let lock = store.lock(true).map_err(|_| denied)?;
    let mut setup = pending(&store, &lock).ok_or(denied)?;
    if !matches!(&setup.proof, Proof::Link(want) if same(want, &hash(&code))) {
        return Err(denied);
    }
    let key = secret();
    setup.proof = Proof::Prepared(hash(&key));
    setup.save(&store).map_err(|_| denied)?;
    Ok(key)
}

async fn enable(
    State(store): State<Store>,
    body: Body,
) -> std::result::Result<StatusCode, StatusCode> {
    let key = credential(body).await?;
    let denied = StatusCode::FORBIDDEN;
    {
        let lock = store.lock(true).map_err(|_| denied)?;
        let setup = pending(&store, &lock).ok_or(denied)?;
        let given = hash(&key);
        if !matches!(setup.proof, Proof::Prepared(want) if same(&want, &given)) {
            return Err(denied);
        }
        save_key(&store, &lock, voice::FILE, &key).map_err(|_| denied)?;
    }
    handover::owner_did(&store, "ask", "on");
    Ok(StatusCode::NO_CONTENT)
}

const SCRIPT: &str = include_str!("shortcut.js");

async fn page(headers: HeaderMap) -> Response {
    let korean = prefers_korean(only(&headers, header::ACCEPT_LANGUAGE).unwrap_or_default());
    let mut page = include_str!("shortcut.html").to_owned();
    for (name, english, korean_text) in [
        ("lang", "en", "ko"),
        ("title", "Ask by voice", "말로 부탁하기"),
        ("copy", "Copy shortcut address", "단축어 주소 복사하기"),
        (
            "hint",
            "This replaces the old address. Keep the address and shortcut private.",
            "새 주소로 바뀌면 이전 주소는 쓸 수 없어요. 주소와 단축어를 공유하지 마세요.",
        ),
        ("ready", "Ready to copy.", "복사할 수 있어요."),
        (
            "working",
            "Setting up the shortcut…",
            "단축어를 설정하고 있어요.",
        ),
        (
            "done",
            "Address copied. Paste it into Get Contents of URL. Then copy something else before giving control back.",
            "주소를 복사했어요. URL 콘텐츠 가져오기에 붙여 넣으세요. 다른 글을 복사한 뒤 아이폰을 다시 맡기세요.",
        ),
        (
            "retry",
            "Could not copy. Choose Copy shortcut address again.",
            "복사하지 못했어요. 단축어 주소 복사하기를 다시 선택하세요.",
        ),
        (
            "failed",
            "Setup not confirmed. Do not paste. Run ohand ask on --iphone again on the computer.",
            "설정을 확인할 수 없어요. 붙여 넣지 말고 컴퓨터에서 ohand ask on --iphone을 다시 실행하세요.",
        ),
        (
            "no_script",
            "This page needs JavaScript.",
            "이 페이지에는 자바스크립트가 필요해요.",
        ),
    ] {
        page = page.replace(
            &format!("{{{name}}}"),
            if korean { korean_text } else { english },
        );
    }
    protected_page(
        page.replace("{style}", STYLE).replace("{script}", SCRIPT),
        SCRIPT,
    )
}
