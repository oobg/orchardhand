//! Lets a shortcut on the iPhone take control, and nothing else.
//!
//! It has a key of its own, which opens nothing for agents and cannot return
//! control. Agents that read or change the shortcut could keep the owner from
//! stopping them, so the key exists only while the Shortcuts app is protected.

use std::{fs, io, time::Duration};

use axum::{
    Extension, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};

use super::{
    connections::Claim,
    handover::{self, LetGo},
    journal, only,
    state::{Store, hash, same, secret},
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
