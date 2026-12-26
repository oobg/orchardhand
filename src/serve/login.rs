//! The OAuth 2.1 authorization server for this one MCP server.
//!
//! `/authorize` shows who is asking, and a number. The owner approves that number
//! with `ohand approve`, which only a user of this computer can run. The number
//! is no secret: the login continues only on the page that showed it.
//!
//! An invitation from `ohand invite` takes the place of that approval, on the page
//! or directly at `/token`. It is a secret, and works once.

use std::{
    collections::HashMap,
    io::IsTerminal,
    net::IpAddr,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use axum::{
    Extension, Form, Json, Router,
    extract::{
        Query, Request, State,
        rejection::{FormRejection, JsonRejection, QueryRejection},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{Next, from_fn},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::time::timeout;
use url::Url;

use super::{
    PATH,
    clients::{self, Client, Metadata, RegistrationError},
    connections::Peer,
    journal::{self, Kind},
    state::{
        ACCESS_TOKEN_LIFE, APPROVAL_LIFE, Accepted, Asking, RefreshError, Registered, Rights,
        Store, Tokens, TooMany, Uninvited, hash, same, secret,
    },
};
use crate::{
    aloud::warn,
    cli::{
        setup::words::{Language, Line, Words},
        way,
    },
    notices::{Feed, Kind as Notable},
};

/// How long an app has to pick up its tokens.
pub(crate) const CODE_LIFE: u64 = 60;
/// How long a used code is remembered, to notice that it was stolen.
const MEMORY: u64 = 10 * 60;
/// How long one request may take, with its body and the app's document.
const REQUEST: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 20 });
/// Documents that are being read, for one device and for all of them.
const READING_FOR_ONE_DEVICE: usize = 2;
const READING: usize = 8;
/// Seconds until the page looks again whether the owner answered.
const LOOK_AGAIN: u8 = 3;

/// The grant for an invitation, from OpenID for Verifiable Credential Issuance.
pub const INVITATION: &str = "urn:ietf:params:oauth:grant-type:pre-authorized_code";
/// What an agent without a registration calls itself.
pub const INVITED: &str = "ohand-invited";
const MAX_CLIENT_ID: usize = 200;

/// This server as one agent addresses it, such as `http://100.64.0.1:7717`.
/// Always one of the configured names, never just what a request said.
#[derive(Debug, Clone, PartialEq)]
pub struct Site(pub String);

impl Site {
    pub fn resource(&self) -> String {
        format!("{}{PATH}", self.0)
    }

    /// The `WWW-Authenticate` header that starts or extends a login.
    pub fn challenge(&self, error: Option<&str>, rights: Rights) -> HeaderValue {
        let error = error.map_or(String::new(), |e| format!("error=\"{e}\", "));
        let value = format!(
            "Bearer {error}scope=\"{}\", resource_metadata=\"{}{RESOURCE_METADATA}{PATH}\"",
            rights.scope(),
            self.0
        );
        HeaderValue::from_str(&value).expect("made of printable characters")
    }
}

const RESOURCE_METADATA: &str = "/.well-known/oauth-protected-resource";

/// What the owner is asked to approve.
#[derive(Clone)]
struct Page {
    /// What the owner gives to `ohand approve`.
    number: String,
    client: Client,
    redirect: Url,
    redirect_uri: String,
    state: Option<String>,
    challenge: String,
    rights: Rights,
    site: Site,
    until: u64,
    /// What let it in, if not the owner's approval.
    invited: Option<Accepted>,
}

/// An authorization code, by its hash.
struct Issued {
    page: Page,
    /// See [`State::generation`](super::state::State).
    generation: u64,
    until: u64,
    /// The connection it was exchanged for.
    used: Option<String>,
}

#[derive(Default)]
struct Open {
    pages: HashMap<String, Page>,
    codes: HashMap<String, Issued>,
}

pub struct Login {
    store: Store,
    /// Tells the owner's hooks.
    feed: Feed,
    /// Lost on restart, which only means to start the login again.
    open: Mutex<Open>,
    reading: Mutex<Vec<IpAddr>>,
}

type Shared = std::sync::Arc<Login>;

pub fn routes(store: Store, feed: Feed) -> Router {
    let login = Login {
        store,
        feed,
        open: Mutex::default(),
        reading: Mutex::default(),
    };
    Router::new()
        .route(RESOURCE_METADATA, get(resource_metadata))
        .route(
            &format!("{RESOURCE_METADATA}{PATH}"),
            get(resource_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(server_metadata),
        )
        .route("/register", post(register))
        .route("/authorize", get(authorize).post(cancel))
        .route("/authorize/wait", get(wait))
        .route("/authorize/invitation", get(ask_invitation).post(invited))
        .route("/token", post(token))
        .route_layer(from_fn(in_time))
        .with_state(std::sync::Arc::new(login))
}

/// Nobody has logged in here, so nobody may keep a request open for long.
async fn in_time(request: Request, next: Next) -> Response {
    timeout(REQUEST, next.run(request))
        .await
        .unwrap_or_else(|_| StatusCode::REQUEST_TIMEOUT.into_response())
}

async fn resource_metadata(Extension(site): Extension<Site>) -> impl IntoResponse {
    Json(json!({
        "resource": site.resource(),
        "resource_name": "orchardhand",
        "authorization_servers": [site.0],
        "scopes_supported": [Rights::READ, Rights::CONTROL],
        "bearer_methods_supported": ["header"],
    }))
}

async fn server_metadata(Extension(site): Extension<Site>) -> impl IntoResponse {
    let Site(site) = site;
    Json(json!({
        "issuer": site,
        "authorization_endpoint": format!("{site}/authorize"),
        "token_endpoint": format!("{site}/token"),
        "registration_endpoint": format!("{site}/register"),
        "scopes_supported": [Rights::READ, Rights::CONTROL],
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token", INVITATION],
        "token_endpoint_auth_methods_supported": ["none"],
        "code_challenge_methods_supported": ["S256"],
        "authorization_response_iss_parameter_supported": true,
        "client_id_metadata_document_supported": true,
    }))
}

// --- Registration (RFC 7591), for clients without a metadata document --------

async fn register(
    State(login): State<Shared>,
    Extension(Peer(device)): Extension<Peer>,
    metadata: Result<Json<Metadata>, JsonRejection>,
) -> Response {
    let Ok(Json(metadata)) = metadata else {
        return oauth_error("invalid_client_metadata", "send JSON");
    };
    let (name, redirect_uris) = match metadata.into_registration() {
        Ok(registration) => registration,
        Err(RegistrationError::Redirect(why)) => return oauth_error("invalid_redirect_uri", &why),
        Err(RegistrationError::Metadata(why)) => {
            return oauth_error("invalid_client_metadata", &why);
        }
    };
    let client = Registered {
        name,
        redirect_uris,
        created: login.store.now(),
        device,
    };
    let saved = login
        .store
        .update(|s| s.register(client.created, client.clone()));
    let id = match saved {
        Ok(Ok(id)) => id,
        Ok(Err(TooMany)) => {
            let body = json!({ "error": "temporarily_unavailable", "error_description": BUSY });
            return no_store((StatusCode::TOO_MANY_REQUESTS, Json(body)));
        }
        Err(_) => return unavailable(),
    };
    let body = json!({
        "client_id": id,
        "client_id_issued_at": client.created,
        "client_name": client.name,
        "redirect_uris": client.redirect_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    no_store((StatusCode::CREATED, Json(body)))
}

// --- The approval page -------------------------------------------------------

/// Sending a parameter twice is an error, as OAuth demands.
#[derive(Deserialize)]
struct Ask {
    client_id: Option<String>,
    redirect_uri: Option<String>,
    response_type: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    scope: Option<String>,
    resource: Option<String>,
}

const BUSY: &str = "Too many apps are connecting. Wait 10 minutes and try again.";

/// Only a page that someone sees may ask, not an image or a frame in another
/// page. Browsers leave these headers out over HTTP, except to this computer.
fn is_page_visit(headers: &HeaderMap) -> bool {
    let is = |name: &str, wanted: &[u8]| headers.get(name).is_none_or(|v| v.as_bytes() == wanted);
    is("Sec-Fetch-Mode", b"navigate") && is("Sec-Fetch-Dest", b"document")
}

async fn authorize(
    State(login): State<Shared>,
    Extension(site): Extension<Site>,
    Extension(Peer(device)): Extension<Peer>,
    headers: HeaderMap,
    ask: Result<Query<Ask>, QueryRejection>,
) -> Response {
    if !is_page_visit(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let now = login.store.now();
    match login.store.read().map(|s| s.may_ask(now, device)) {
        Ok(Ok(())) => {}
        Ok(Err(TooMany)) => return busy(),
        Err(_) => return unavailable(),
    }
    let Ok(Query(ask)) = ask else {
        return problem("The app sent a request that cannot be read.");
    };
    // Until the app and its address are known, nobody is sent anywhere.
    let Some(client_id) = &ask.client_id else {
        return problem("The app did not say who it is.");
    };
    let client = match login.client(client_id, device).await {
        Ok(client) => client,
        Err(why) => return problem(&format!("The app is not accepted: {why}.")),
    };
    let requested = ask.redirect_uri.as_deref().unwrap_or_default();
    let Some(redirect) = client.redirect(requested) else {
        return problem("The app asked to be sent to an address that it did not register.");
    };
    let (rights, challenge) = match check(&ask, &site) {
        Ok(checked) => checked,
        Err((error, why)) => {
            let to = answer(requested, &site, &ask.state, &[("error", error)]);
            // Anyone can register an address on the web. Do not send the owner
            // there without asking.
            return if clients::is_loopback(&redirect) {
                see_other(&to)
            } else {
                problem(&format!("The app sent a wrong request: {why}."))
            };
        }
    };
    let (id, now) = (secret(), login.store.now());
    let until = now + APPROVAL_LIFE;
    let asking = Asking {
        page: hash(&id),
        name: client.name.clone(),
        client_id: client.id.clone(),
        returns_to: requested.to_owned(),
        rights,
        device,
        until,
        given: None,
    };
    let number = match login.store.update(|s| s.ask(now, asking)) {
        Ok(Ok(number)) => number,
        Ok(Err(TooMany)) => return busy(),
        Err(_) => return unavailable(),
    };
    let page = Page {
        number,
        client,
        redirect_uri: requested.to_owned(),
        redirect,
        state: ask.state,
        challenge,
        rights,
        site,
        until,
        invited: None,
    };
    let shown = show(&page, &id);
    let mut open = login.open();
    open.pages.retain(|_, p| p.until > now);
    open.pages.insert(id, page);
    shown
}

type Refusal = (&'static str, &'static str);

fn check(ask: &Ask, site: &Site) -> Result<(Rights, String), Refusal> {
    if ask.response_type.as_deref() != Some("code") {
        return Err(("unsupported_response_type", "response_type must be code"));
    }
    // A missing method means "plain".
    if ask.code_challenge_method.as_deref() != Some("S256") {
        return Err(("invalid_request", "PKCE with S256 is required"));
    }
    let challenge = ask.code_challenge.as_deref().unwrap_or_default();
    if challenge.len() != 43 || !challenge.bytes().all(is_base64url) {
        return Err(("invalid_request", "PKCE with S256 is required"));
    }
    check_resource(ask.resource.as_deref(), site)?;
    let rights = match ask.scope.as_deref() {
        None | Some("") => Rights::ALL,
        Some(scope) => Rights::parse(scope).ok_or(("invalid_scope", "unknown scope"))?,
    };
    Ok((rights, challenge.to_owned()))
}

/// Older clients leave the resource out. There is only one, so they mean it.
fn check_resource(resource: Option<&str>, site: &Site) -> Result<(), Refusal> {
    let is_ours = |resource: &str| {
        let resource = resource.strip_suffix('/').unwrap_or(resource);
        resource.eq_ignore_ascii_case(&site.0)
            || resource
                .strip_suffix(PATH)
                .is_some_and(|base| base.eq_ignore_ascii_case(&site.0))
    };
    match resource {
        Some(resource) if !is_ours(resource) => {
            Err(("invalid_target", "the token is for another server"))
        }
        _ => Ok(()),
    }
}

const GONE: &str = "This page is no longer valid. Go back to the app and connect again.";

#[derive(Deserialize)]
struct Shown {
    page: String,
}

/// The page looks here again and again until the owner has answered.
async fn wait(
    State(login): State<Shared>,
    shown: Result<Query<Shown>, QueryRejection>,
) -> Response {
    let Ok(Query(Shown { page: id })) = shown else {
        return problem(GONE);
    };
    let now = login.store.now();
    let mut open = login.open();
    let Some(page) = open.pages.get(&id).filter(|p| p.until > now).cloned() else {
        return problem(GONE);
    };
    let own = hash(&id);
    let answered = match login.store.read() {
        Ok(state) => state
            .asking(now, &page.number)
            .filter(|asking| asking.page == own)
            .map(|asking| asking.given.is_some()),
        Err(_) => return unavailable(),
    };
    if answered == Some(false) {
        return show(&page, &id);
    }
    let given = login.store.update(|s| s.collect(now, &page.number, &own));
    let Ok(given) = given else {
        return unavailable();
    };
    open.pages.remove(&id);
    let Some((rights, generation)) = given else {
        return problem(GONE); // everyone was disconnected in the meantime
    };
    if rights == Rights::default() {
        return denied(&page);
    }
    let code = secret();
    let answer = answer(
        &page.redirect_uri,
        &page.site,
        &page.state,
        &[("code", &code)],
    );
    let issued = Issued {
        page: Page { rights, ..page },
        generation,
        until: now + CODE_LIFE,
        used: None,
    };
    open.codes.retain(|_, c| c.until + MEMORY > now);
    open.codes.insert(hash(&code), issued);
    see_other(&answer)
}

async fn cancel(
    State(login): State<Shared>,
    shown: Result<Form<Shown>, FormRejection>,
) -> Response {
    let Ok(Form(Shown { page: id })) = shown else {
        return problem(GONE);
    };
    let now = login.store.now();
    let page = login.open().pages.remove(&id);
    let Some(page) = page.filter(|p| p.until > now) else {
        return problem(GONE);
    };
    let ended = login
        .store
        .update(|s| s.collect(now, &page.number, &hash(&id)));
    if ended.is_err() {
        return unavailable();
    }
    denied(&page)
}

/// A page of its own, because the other one loads again every few seconds.
async fn ask_invitation(
    State(login): State<Shared>,
    shown: Result<Query<Shown>, QueryRejection>,
) -> Response {
    let Ok(Query(Shown { page: id })) = shown else {
        return problem(GONE);
    };
    match login.page(&id) {
        Some(page) => show_invitation(&page, &id, None),
        None => problem(GONE),
    }
}

#[derive(Deserialize)]
struct Invited {
    page: String,
    invitation: String,
}

async fn invited(
    State(login): State<Shared>,
    Extension(Peer(device)): Extension<Peer>,
    given: Result<Form<Invited>, FormRejection>,
) -> Response {
    let Ok(Form(Invited {
        page: id,
        invitation,
    })) = given
    else {
        return problem(GONE);
    };
    let (now, own) = (login.store.now(), hash(&id));
    // Held until the end, so that the page does not go on in between.
    let mut open = login.open();
    let Some(page) = open.pages.get_mut(&id).filter(|p| p.until > now) else {
        return problem(GONE);
    };
    let code = invitation.trim();
    let answered = login
        .store
        .update(|s| s.answer_invited(now, &page.number, &own, code, device));
    match answered {
        Err(_) => unavailable(),
        Ok(None) => problem(GONE),
        Ok(Some(Ok(accepted))) => {
            let (kind, name) = (Kind::Login, &accepted.name);
            journal::write(&login.store, kind, "-", name, "invitation", "used");
            login.tell_used(name, &accepted.invitation, device);
            page.invited = Some(accepted);
            see_other(&format!("/authorize/wait?page={id}"))
        }
        Ok(Some(Err(why))) => show_invitation(page, &id, Some(login.uninvited(why))),
    }
}

fn denied(page: &Page) -> Response {
    let denied = [("error", "access_denied")];
    let answer = answer(&page.redirect_uri, &page.site, &page.state, &denied);
    see_other(&answer)
}

// --- Tokens ------------------------------------------------------------------

#[derive(Deserialize)]
struct Exchange {
    grant_type: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    code: Option<String>,
    #[serde(rename = "pre-authorized_code")]
    invitation: Option<String>,
    code_verifier: Option<String>,
    redirect_uri: Option<String>,
    refresh_token: Option<String>,
    scope: Option<String>,
    resource: Option<String>,
}

async fn token(
    State(login): State<Shared>,
    Extension(site): Extension<Site>,
    Extension(Peer(device)): Extension<Peer>,
    headers: HeaderMap,
    exchange: Result<Form<Exchange>, FormRejection>,
) -> Response {
    let Ok(Form(exchange)) = exchange else {
        return oauth_error("invalid_request", "send each form field once");
    };
    if headers.contains_key(header::AUTHORIZATION) || exchange.client_secret.is_some() {
        let mut response = oauth_error("invalid_client", "clients have no secret here");
        *response.status_mut() = StatusCode::UNAUTHORIZED;
        let challenge = HeaderValue::from_static("Basic realm=\"none\"");
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, challenge);
        return response;
    }
    let Some(client_id) = exchange.client_id.as_deref() else {
        return oauth_error("invalid_request", "client_id is missing");
    };
    if let Err((error, why)) = check_resource(exchange.resource.as_deref(), &site) {
        return oauth_error(error, why);
    }
    let result = match exchange.grant_type.as_deref() {
        Some("authorization_code") => login.exchange_code(&exchange, client_id, &site, device),
        Some("refresh_token") => login.refresh(&exchange, client_id, &site),
        Some(INVITATION) => login.accept(&exchange, client_id, &site, device),
        _ => return oauth_error("unsupported_grant_type", "use code or refresh_token"),
    };
    match result {
        Ok(tokens) => no_store(Json(json!({
            "access_token": tokens.access,
            "token_type": "Bearer",
            "expires_in": ACCESS_TOKEN_LIFE,
            "refresh_token": tokens.refresh,
            "scope": tokens.rights.scope(),
        }))),
        Err(response) => *response,
    }
}

type Exchanged = Result<Tokens, Box<Response>>;

impl Login {
    fn open(&self) -> MutexGuard<'_, Open> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The page with this secret name, while it is open.
    fn page(&self, id: &str) -> Option<Page> {
        let now = self.store.now();
        let open = self.open();
        open.pages.get(id).filter(|p| p.until > now).cloned()
    }

    /// The owner did not see it happen.
    fn tell_used(&self, name: &str, invitation: &str, device: IpAddr) {
        // The setup follows the one that it made itself.
        let is_followed = crate::aloud::is_quiet()
            && self.store.read().is_ok_and(|state| {
                let welcome = state.welcomed();
                welcome.is_some_and(|w| w.invitation.as_deref() == Some(invitation))
            });
        if !is_followed {
            let name = name.to_owned();
            let tell = move |from: String, words: Words| {
                warn(words, || {
                    say!(
                        "The invitation for {name:?} was used from {from}. If that was not your \
                         agent, run `ohand connections` and `ohand disconnect <number>`."
                    );
                });
            };
            // Names of devices and people stay out of the log of a server without a
            // terminal. The agent does not wait for the name.
            if crate::aloud::is_quiet() || std::io::stdout().is_terminal() {
                tokio::spawn(async move {
                    let from = way::devices(&[device]).await.remove(0);
                    let words = Words::of(Line::InvitationUsed, |language| from.told_in(language));
                    tell(from.to_string(), words);
                });
            } else {
                let from = device.to_string();
                tell(from.clone(), Words::with(Line::InvitationUsed, from));
            }
        }
        self.feed.tell(Notable::Invited);
    }

    /// What someone with this invitation is told.
    fn uninvited(&self, why: Uninvited) -> &'static str {
        match why {
            Uninvited::Unknown => {
                "the invitation is wrong or its 10 minutes are over. Ask the owner for a new one"
            }
            Uninvited::Used { name, is_news } => {
                // Whoever has it could send it again and again.
                if is_news {
                    let kind = Kind::Login;
                    journal::write(&self.store, kind, "-", &name, "invitation", "disconnected");
                    warn(Words::with(Line::Reused, &name), || {
                        say!(
                            "The invitation for {name:?} came a second time, so its agent is \
                             disconnected. If the agent did not do that itself, someone else has \
                             the text."
                        );
                    });
                    self.feed.tell(Notable::Reused);
                } else {
                    let kind = Kind::Other;
                    journal::write(&self.store, kind, "-", &name, "invitation", "came_again");
                }
                "the invitation was used before, so whoever used it is disconnected now. Ask the \
                 owner for a new one"
            }
            Uninvited::Elsewhere => {
                let kind = Kind::Other;
                journal::write(&self.store, kind, "-", "-", "invitation", "other_device");
                "this page was opened on another device. Open it yourself, on the device where \
                 you use the invitation"
            }
            Uninvited::Nothing => "the invitation does not allow what the app asks for",
        }
    }

    /// Lets in whoever has an invitation, without a page.
    fn accept(
        &self,
        exchange: &Exchange,
        client_id: &str,
        site: &Site,
        device: IpAddr,
    ) -> Exchanged {
        let refuse = |error: &str, why: &str| Err(Box::new(oauth_error(error, why)));
        if client_id.is_empty()
            || client_id.len() > MAX_CLIENT_ID
            || !client_id.bytes().all(|b| b.is_ascii_graphic())
        {
            return refuse(
                "invalid_request",
                "client_id is empty, too long or not text",
            );
        }
        let wanted = match exchange.scope.as_deref() {
            None | Some("") => Rights::ALL,
            Some(scope) => match Rights::parse(scope) {
                Some(rights) => rights,
                None => return refuse("invalid_scope", "unknown scope"),
            },
        };
        let code = exchange.invitation.as_deref().unwrap_or_default().trim();
        let now = self.store.now();
        let accepted = self.store.update(|s| {
            let Accepted {
                name,
                rights,
                invitation,
            } = s.accept(now, code, wanted)?;
            let client_id = client_id.to_owned();
            let connected = s.connect(now, name.clone(), client_id, rights, site.resource());
            s.came(&connected.0, device, Some(invitation.clone()));
            Ok((name, invitation, connected))
        });
        match accepted {
            Ok(Ok((name, invitation, (id, tokens)))) => {
                let kind = Kind::Login;
                journal::write(&self.store, kind, &id, &name, "invitation", "connected");
                self.tell_used(&name, &invitation, device);
                Ok(tokens)
            }
            Ok(Err(why)) => refuse("invalid_grant", self.uninvited(why)),
            Err(_) => Err(Box::new(unavailable())),
        }
    }

    async fn client(&self, id: &str, device: IpAddr) -> Result<Client, String> {
        if clients::is_document_url(id) {
            let _reading = self
                .start_reading(device)
                .ok_or("too many apps are connecting, try again")?;
            return clients::fetch(id).await;
        }
        let state = self.store.read().map_err(|_| "ohand has a problem")?;
        let client = state.clients.get(id).ok_or("it is not registered")?;
        Ok(Client {
            id: id.into(),
            name: client.name.clone(),
            redirect_uris: client.redirect_uris.clone(),
        })
    }

    fn start_reading(&self, device: IpAddr) -> Option<Reading<'_>> {
        let mut reading = self.reading.lock().unwrap_or_else(|e| e.into_inner());
        let own = reading.iter().filter(|d| **d == device).count();
        if own >= READING_FOR_ONE_DEVICE || reading.len() >= READING {
            return None;
        }
        reading.push(device);
        Some(Reading {
            all: &self.reading,
            device,
        })
    }

    fn exchange_code(
        &self,
        exchange: &Exchange,
        client_id: &str,
        site: &Site,
        device: IpAddr,
    ) -> Exchanged {
        let invalid = || {
            let why = "the code is wrong, used, expired or for another client";
            Err(Box::new(oauth_error("invalid_grant", why)))
        };
        let now = self.store.now();
        // Held until the end, so that a code cannot be used twice at once.
        let mut open = self.open();
        let code = hash(exchange.code.as_deref().unwrap_or_default());
        let Some(issued) = open.codes.get_mut(&code) else {
            return invalid();
        };
        let page = &issued.page;
        let redirect = exchange.redirect_uri.as_ref();
        if page.client.id != client_id
            || page.site != *site
            || redirect.is_some_and(|uri| *uri != page.redirect_uri)
            || !verify(exchange.code_verifier.as_deref(), &page.challenge)
        {
            return invalid();
        }
        if let Some(connection) = &issued.used {
            // Two parties had the code. End what the first one got.
            let ended = self.store.update(|s| s.connections.remove(connection));
            if let Ok(Some(ended)) = ended {
                journal::write(
                    &self.store,
                    Kind::Login,
                    connection,
                    &ended.name,
                    "code_reused",
                    "disconnected",
                );
            }
            return invalid();
        }
        if issued.until <= now {
            return invalid();
        }
        let page = page.clone();
        let invited = page.invited;
        // The owner knows it by the name of the invitation.
        let name = invited
            .as_ref()
            .map_or(page.client.name, |i| i.name.clone());
        let how = if invited.is_some() {
            "invitation"
        } else {
            "connect"
        };
        let generation = issued.generation;
        let connected = self.store.update(|s| {
            let invitation = invited.map(|i| i.invitation);
            if invitation.as_ref().is_some_and(|i| !s.is_invited(i)) {
                return None;
            }
            let client = (name.clone(), page.client.id);
            let connected =
                s.connect_approved(generation, now, client, page.rights, site.resource())?;
            s.came(&connected.0, device, invitation);
            Some(connected)
        });
        let (id, tokens) = match connected {
            Ok(Some(connected)) => connected,
            Ok(None) => return invalid(),
            Err(_) => return Err(Box::new(unavailable())),
        };
        journal::write(&self.store, Kind::Login, &id, &name, how, "connected");
        issued.used = Some(id);
        Ok(tokens)
    }

    fn refresh(&self, exchange: &Exchange, client_id: &str, site: &Site) -> Exchanged {
        let token = exchange.refresh_token.as_deref().unwrap_or_default();
        let now = self.store.now();
        let wanted = match exchange.scope.as_deref() {
            None | Some("") => None,
            Some(scope) => match Rights::parse(scope) {
                Some(rights) => Some(rights),
                None => return Err(Box::new(oauth_error("invalid_scope", "unknown scope"))),
            },
        };
        let resource = site.resource();
        let result = self.store.update(|s| {
            // Checked before the token is used up. A longer scope needs the owner.
            let id = token.split('.').next().unwrap_or_default();
            let granted = s.connections.get(id).map(|c| c.rights);
            if let (Some(wanted), Some(granted)) = (wanted, granted)
                && !wanted.within(granted)
            {
                return None;
            }
            Some(s.refresh(now, token, client_id, &resource))
        });
        let why = "the refresh token is wrong, used or expired";
        match result {
            Ok(Some(Ok(tokens))) => Ok(tokens),
            Ok(Some(Err(reason))) => {
                if let RefreshError::Reused { id, name } = reason {
                    journal::write(
                        &self.store,
                        Kind::Login,
                        &id,
                        &name,
                        "token_reused",
                        "disconnected",
                    );
                }
                Err(Box::new(oauth_error("invalid_grant", why)))
            }
            Ok(None) => Err(Box::new(oauth_error(
                "invalid_scope",
                "connect again to get more permissions",
            ))),
            Err(_) => Err(Box::new(unavailable())),
        }
    }
}

/// One document that is being read, until it is dropped.
struct Reading<'a> {
    all: &'a Mutex<Vec<IpAddr>>,
    device: IpAddr,
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        let mut all = self.all.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(own) = all.iter().position(|d| *d == self.device) {
            all.swap_remove(own);
        }
    }
}

fn is_base64url(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')
}

/// RFC 7636, S256 only.
fn verify(verifier: Option<&str>, challenge: &str) -> bool {
    let verifier = verifier.unwrap_or_default();
    (43..=128).contains(&verifier.len())
        && verifier
            .bytes()
            .all(|b| is_base64url(b) || matches!(b, b'.' | b'~'))
        && same(&hash(verifier), challenge)
}

// --- Answers -----------------------------------------------------------------

/// The app's address with the result added (RFC 9207 adds `iss`).
fn answer(uri: &str, site: &Site, state: &Option<String>, result: &[(&str, &str)]) -> String {
    let mut fields = result.to_vec();
    fields.push(("iss", &site.0));
    if let Some(state) = state {
        fields.push(("state", state));
    }
    let fields = serde_urlencoded::to_string(fields).unwrap_or_default();
    let separator = if uri.contains('?') { '&' } else { '?' };
    format!("{uri}{separator}{fields}")
}

fn see_other(to: &str) -> Response {
    no_store(Redirect::to(to))
}

fn oauth_error(error: &str, why: &str) -> Response {
    let body = json!({ "error": error, "error_description": why });
    no_store((StatusCode::BAD_REQUEST, Json(body)))
}

fn unavailable() -> Response {
    let body = json!({ "error": "server_error", "error_description": "ohand has a problem" });
    no_store((StatusCode::SERVICE_UNAVAILABLE, Json(body)))
}

fn no_store(response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // Codes are in addresses. Not "no-referrer": it hides the Origin of the form.
    let policy = HeaderValue::from_static("same-origin");
    headers.insert(header::REFERRER_POLICY, policy);
    response
}

const STYLE: &str = "body{font:16px/1.5 system-ui,sans-serif;max-width:32rem;margin:3rem auto;\
padding:0 1rem;color:#1c1c1e;background:#fff}h1{font-size:1.4rem}dt{color:#5b5b60;font-size:.9rem}\
dd{margin:0 0 .8rem;overflow-wrap:anywhere}.note{background:#fff4d6;padding:.6rem .8rem}\
.run{font-size:1.3rem}code{font-family:ui-monospace,monospace}button{font:inherit;padding:.5rem 1.2rem;margin:1rem .5rem 0 0}\
@media(prefers-color-scheme:dark){body{color:#f2f2f7;background:#1c1c1e}dt{color:#aeaeb2}\
.note{background:#4a3b10}}";

fn escape(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '"' => safe.push_str("&quot;"),
            '\'' => safe.push_str("&#39;"),
            c => safe.push(c),
        }
    }
    safe
}

/// `head` goes into the head of the page. `form_action` is where the form may
/// lead: here, and from here to the app.
fn html(status: StatusCode, head: &str, body: &str, form_action: &str) -> Response {
    let page = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">{head}\
         <meta name=\"viewport\" content=\"width=device-width\">\
         <title>Connect to iPhone</title><style>{STYLE}</style>{body}</html>"
    );
    let style = BASE64_STANDARD.encode(Sha256::digest(STYLE));
    let policy = format!(
        "default-src 'none'; style-src 'sha256-{style}'; form-action {form_action}; \
         frame-ancestors 'none'; base-uri 'none'"
    );
    let mut response = no_store((status, Html(page)));
    let headers = response.headers_mut();
    if let Ok(policy) = HeaderValue::from_str(&policy) {
        headers.insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    let nosniff = HeaderValue::from_static("nosniff");
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, nosniff);
    response
}

fn problem(what: &str) -> Response {
    refusal(StatusCode::BAD_REQUEST, what)
}

fn busy() -> Response {
    refusal(StatusCode::TOO_MANY_REQUESTS, BUSY)
}

fn refusal(status: StatusCode, what: &str) -> Response {
    let body = format!("<h1>Cannot connect</h1><p>{}</p>", escape(what));
    html(status, "", &body, "'none'")
}

/// `id` is the secret name of the page.
fn show(page: &Page, id: &str) -> Response {
    let host = page.redirect.host_str().unwrap_or_default();
    let warnings: String = clients::warnings(&page.client.id, &page.redirect)
        .iter()
        .map(|warning| {
            format!(
                "<p class=\"note\">{}</p>",
                escape(&warning.told_in(Language::English))
            )
        })
        .collect();
    let id = escape(id);
    let body = format!(
        "<h1>Let “{name}” use your iPhone?</h1>\
         <p>To allow or refuse it, run this on the computer that runs ohand:</p>\
         <p class=\"run\"><code>ohand approve {number}</code></p>\
         <p>Then this page continues by itself. The number is valid for {minutes} minutes.</p>\
         {warnings}\
         <dl><dt>App</dt><dd>{name}</dd><dt>App ID</dt><dd>{client}</dd>\
         <dt>Returns to</dt><dd><strong>{host}</strong><br>{uri}</dd>\
         <dt>Asks to</dt><dd>{rights}</dd></dl>\
         <form method=\"post\" action=\"/authorize\">\
         <input type=\"hidden\" name=\"page\" value=\"{id}\"><button>Cancel</button></form>\
         <p><a href=\"/authorize/wait?page={id}\">Continue now</a></p>\
         <p><a href=\"/authorize/invitation?page={id}\">I have an invitation</a></p>",
        name = escape(&page.client.name),
        number = page.number,
        minutes = APPROVAL_LIFE / 60,
        client = escape(&page.client.id),
        host = escape(host),
        uri = escape(&page.redirect_uri),
        rights = page.rights,
    );
    let again = format!(
        "<meta http-equiv=\"refresh\" content=\"{LOOK_AGAIN};url=/authorize/wait?page={id}\">"
    );
    html(StatusCode::OK, &again, &body, &leads_to(page))
}

/// Browsers apply the policy to the redirect that follows a form too. An IPv6
/// address cannot be written in a policy.
fn leads_to(page: &Page) -> String {
    let host = page.redirect.host_str().unwrap_or_default();
    if host.starts_with('[') {
        "'self' http:".into()
    } else {
        format!("'self' {}", page.redirect.origin().ascii_serialization())
    }
}

/// `id` is the secret name of the page, and `why` what was wrong with the last try.
fn show_invitation(page: &Page, id: &str, why: Option<&str>) -> Response {
    let why = why.map_or(String::new(), |why| {
        format!(
            "<p class=\"note\" role=\"alert\">Not accepted: {}.</p>",
            escape(why)
        )
    });
    let warnings: String = clients::warnings(&page.client.id, &page.redirect)
        .iter()
        .map(|warning| {
            format!(
                "<p class=\"note\">{}</p>",
                escape(&warning.told_in(Language::English))
            )
        })
        .collect();
    let body = format!(
        "<h1>Use an invitation for “{name}”</h1>{why}\
         <p>The owner makes one with <code>ohand invite</code>. It works once.</p>\
         <p class=\"note\"><strong>Continue only if you opened this page yourself, on this \
         device.</strong> The invitation lets in the app below.</p>{warnings}\
         <dl><dt>App</dt><dd>{name}</dd><dt>App ID</dt><dd>{client}</dd>\
         <dt>Returns to</dt><dd><strong>{host}</strong><br>{uri}</dd>\
         <dt>Asks to</dt><dd>{rights}</dd></dl>\
         <form method=\"post\" action=\"/authorize/invitation\" autocomplete=\"off\">\
         <input type=\"hidden\" name=\"page\" value=\"{id}\">\
         <p><label>Invitation <input type=\"password\" name=\"invitation\" required></label></p>\
         <button>Connect</button></form>\
         <p><a href=\"/authorize/wait?page={id}\">Back</a></p>",
        name = escape(&page.client.name),
        client = escape(&page.client.id),
        host = escape(page.redirect.host_str().unwrap_or_default()),
        uri = escape(&page.redirect_uri),
        rights = page.rights,
        id = escape(id),
    );
    let status = if why.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    html(status, "", &body, &leads_to(page))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7636, appendix B.
    #[test]
    fn pkce_matches_the_standard() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(verify(Some(verifier), challenge));
        for wrong in [None, Some(""), Some(challenge), Some(&verifier[1..])] {
            assert!(!verify(wrong, challenge));
        }
        assert!(!verify(Some(verifier), verifier), "plain");
    }

    #[test]
    fn only_a_visible_page_may_ask() {
        let visit = |headers: &[(&'static str, &'static str)]| {
            let headers = headers.iter().map(|(name, value)| {
                let name = header::HeaderName::from_bytes(name.as_bytes()).unwrap();
                (name, HeaderValue::from_static(value))
            });
            is_page_visit(&headers.collect())
        };
        let (mode, dest) = ("Sec-Fetch-Mode", "Sec-Fetch-Dest");
        assert!(visit(&[]));
        assert!(visit(&[
            (mode, "navigate"),
            (dest, "document"),
            ("Sec-Fetch-Site", "cross-site")
        ]));
        assert!(!visit(&[(mode, "no-cors"), (dest, "image")]));
        assert!(!visit(&[(mode, "navigate"), (dest, "iframe")]));
        assert!(!visit(&[(mode, "cors"), (dest, "empty")]));
    }

    #[test]
    fn one_device_cannot_use_up_reading_documents() {
        let store = crate::serve::state::temporary();
        let feed = Feed::new(store.dir(), tokio_util::sync::CancellationToken::new());
        let login = Login {
            store,
            feed,
            open: Mutex::default(),
            reading: Mutex::default(),
        };
        let start = |n: u8| login.start_reading(IpAddr::from([100, 64, 0, n]));
        let (first, second) = (start(1), start(1));
        assert!(first.is_some() && second.is_some() && start(1).is_none());
        assert!(start(2).is_some());
        drop(first);
        assert!(start(1).is_some());
        let all: Vec<_> = (2..20).filter_map(start).collect();
        assert_eq!(all.len(), READING - 1);
    }

    #[test]
    fn only_this_server_is_a_valid_resource() {
        let site = Site("http://100.64.0.1:7717".into());
        for ok in [
            None,
            Some("http://100.64.0.1:7717"),
            Some("http://100.64.0.1:7717/mcp"),
            Some("HTTP://100.64.0.1:7717/mcp/"),
        ] {
            assert!(check_resource(ok, &site).is_ok(), "{ok:?}");
        }
        for wrong in [
            "",
            "http://100.64.0.1/mcp",
            "https://100.64.0.1:7717/mcp",
            "http://100.64.0.1:7717/mcp/other",
            "http://100.64.0.1:7717/mcp?x=1",
            "http://100.64.0.2:7717/mcp",
        ] {
            assert!(check_resource(Some(wrong), &site).is_err(), "{wrong}");
        }
    }
}
