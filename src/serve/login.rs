//! The OAuth 2.1 authorization server for this one MCP server.
//!
//! `/authorize` shows the owner who is asking. The owner approves with a code
//! from `ohand connect`, which only a user of this computer can run.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
};

use axum::{
    Extension, Form, Json, Router,
    extract::{
        Query, State,
        rejection::{FormRejection, JsonRejection, QueryRejection},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use url::Url;

use super::{
    PATH,
    clients::{self, Client, Metadata, RegistrationError},
    journal,
    state::{
        ACCESS_TOKEN_LIFE, CodeError, RefreshError, Registered, Rights, Store, Tokens, hash, same,
        secret,
    },
};

/// How long the approval page stays usable.
const PAGE_LIFE: u64 = 10 * 60;
/// How long an app has to pick up its tokens.
const CODE_LIFE: u64 = 60;
/// How long a used code is remembered, to notice that it was stolen.
const MEMORY: u64 = 10 * 60;
const MAX_PAGES: usize = 100;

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
    client: Client,
    redirect: Url,
    redirect_uri: String,
    state: Option<String>,
    challenge: String,
    rights: Rights,
    site: Site,
    until: u64,
}

/// An authorization code, by its hash.
struct Issued {
    page: Page,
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
    /// Lost on restart, which only means to start the login again.
    open: Mutex<Open>,
    fetches: Semaphore,
}

type Shared = std::sync::Arc<Login>;

pub fn routes(store: Store) -> Router {
    let login = Login {
        store,
        open: Mutex::default(),
        fetches: Semaphore::new(4),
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
        .route("/authorize", get(authorize).post(decide))
        .route("/token", post(token))
        .with_state(std::sync::Arc::new(login))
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
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": ["none"],
        "code_challenge_methods_supported": ["S256"],
        "authorization_response_iss_parameter_supported": true,
        "client_id_metadata_document_supported": true,
    }))
}

// --- Registration (RFC 7591), for clients without a metadata document --------

async fn register(
    State(login): State<Shared>,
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
    };
    let saved = login.store.update(|s| (s.register(client.clone()), client));
    let Ok((id, client)) = saved else {
        return unavailable();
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

async fn authorize(
    State(login): State<Shared>,
    Extension(site): Extension<Site>,
    ask: Result<Query<Ask>, QueryRejection>,
) -> Response {
    let Ok(Query(ask)) = ask else {
        return problem("The app sent a request that cannot be read.");
    };
    // Until the app and its address are known, nobody is sent anywhere.
    let Some(client_id) = &ask.client_id else {
        return problem("The app did not say who it is.");
    };
    let client = match login.client(client_id).await {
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
    let page = Page {
        client,
        redirect_uri: requested.to_owned(),
        redirect,
        state: ask.state,
        challenge,
        rights,
        site,
        until: login.store.now() + PAGE_LIFE,
    };
    let id = secret();
    let shown = show(&page, &id, page.rights, None);
    login.open().add_page(id, page, login.store.now());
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

#[derive(Deserialize)]
struct Decision {
    page: String,
    action: String,
    #[serde(default)]
    code: String,
    read: Option<String>,
    control: Option<String>,
}

async fn decide(
    State(login): State<Shared>,
    decision: Result<Form<Decision>, FormRejection>,
) -> Response {
    const GONE: &str = "This page is no longer valid. Go back to the app and connect again.";
    let Ok(Form(decision)) = decision else {
        return problem(GONE);
    };
    let now = login.store.now();
    let id = decision.page.as_str();
    let mut open = login.open();
    let Some(page) = open.pages.get(id).filter(|p| p.until > now).cloned() else {
        return problem(GONE);
    };
    if decision.action != "allow" {
        open.pages.remove(id);
        let denied = [("error", "access_denied")];
        return see_other(&answer(
            &page.redirect_uri,
            &page.site,
            &page.state,
            &denied,
        ));
    }
    let chosen = Rights {
        read: decision.read.is_some(),
        control: decision.control.is_some(),
    };
    let rights = chosen.and(page.rights);
    if rights == Rights::default() {
        return show(
            &page,
            id,
            page.rights,
            Some("Choose at least one permission."),
        );
    }
    let given: String = decision.code.split_whitespace().collect();
    // The attempt is counted on disk before anyone learns whether it was right.
    let why = match login.store.update(|s| s.use_code(now, &given)) {
        Ok(Ok(())) => {
            open.pages.remove(id);
            let code = secret();
            let page = Page { rights, ..page };
            let answer = answer(
                &page.redirect_uri,
                &page.site,
                &page.state,
                &[("code", &code)],
            );
            let issued = Issued {
                page,
                until: now + CODE_LIFE,
                used: None,
            };
            open.codes.retain(|_, c| c.until + MEMORY > now);
            open.codes.insert(hash(&code), issued);
            return see_other(&answer);
        }
        Ok(Err(CodeError::Wrong)) => "That code is wrong.".to_owned(),
        Ok(Err(CodeError::None)) => {
            "There is no valid code. Run “ohand connect” to get a new one.".to_owned()
        }
        Ok(Err(CodeError::Blocked(seconds))) => format!(
            "Too many wrong codes. Try again in {} minutes.",
            seconds.div_ceil(60)
        ),
        Err(_) => return unavailable(),
    };
    show(&page, id, rights, Some(&why))
}

// --- Tokens ------------------------------------------------------------------

#[derive(Deserialize)]
struct Exchange {
    grant_type: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    code: Option<String>,
    code_verifier: Option<String>,
    redirect_uri: Option<String>,
    refresh_token: Option<String>,
    scope: Option<String>,
    resource: Option<String>,
}

async fn token(
    State(login): State<Shared>,
    Extension(site): Extension<Site>,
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
        Some("authorization_code") => login.exchange_code(&exchange, client_id, &site),
        Some("refresh_token") => login.refresh(&exchange, client_id, &site),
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

    async fn client(&self, id: &str) -> Result<Client, String> {
        if clients::is_document_url(id) {
            let _permit = self
                .fetches
                .try_acquire()
                .map_err(|_| "too many apps are connecting, try again")?;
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

    fn exchange_code(&self, exchange: &Exchange, client_id: &str, site: &Site) -> Exchanged {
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
        let name = page.client.name.clone();
        let connected = self.store.update(|s| {
            s.connect(
                now,
                page.client.name,
                page.client.id,
                page.rights,
                site.resource(),
            )
        });
        let Ok((id, tokens)) = connected else {
            return Err(Box::new(unavailable()));
        };
        journal::write(&self.store, &id, &name, "connect", "connected");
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
                    journal::write(&self.store, &id, &name, "token_reused", "disconnected");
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

impl Open {
    fn add_page(&mut self, id: String, page: Page, now: u64) {
        self.pages.retain(|_, p| p.until > now);
        if self.pages.len() >= MAX_PAGES
            && let Some(oldest) = self.pages.iter().min_by_key(|(_, p)| p.until)
        {
            let oldest = oldest.0.clone();
            self.pages.remove(&oldest);
        }
        self.pages.insert(id, page);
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
.error{background:#fde2e0;padding:.6rem .8rem}label{display:block;margin:.5rem 0}\
input[name=code]{font:1.5rem ui-monospace,monospace;letter-spacing:.2em;width:9rem}\
button{font:inherit;padding:.5rem 1.2rem;margin:1rem .5rem 0 0}\
@media(prefers-color-scheme:dark){body{color:#f2f2f7;background:#1c1c1e}dt{color:#aeaeb2}\
.note{background:#4a3b10}.error{background:#5a1d1a}}";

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

/// `form_action` is where the form may lead: here, and from here to the app.
fn html(status: StatusCode, body: &str, form_action: &str) -> Response {
    let page = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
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
    let body = format!("<h1>Cannot connect</h1><p>{}</p>", escape(what));
    html(StatusCode::BAD_REQUEST, &body, "'none'")
}

/// `chosen` keeps what the owner ticked when the page is shown again.
fn show(page: &Page, id: &str, chosen: Rights, error: Option<&str>) -> Response {
    let host = page.redirect.host_str().unwrap_or_default();
    let source = Url::parse(&page.client.id).ok();
    let source = source.as_ref().and_then(Url::host_str).map_or_else(
        || {
            "<p class=\"note\">Nobody has checked this name. Any app can call itself this.</p>"
                .into()
        },
        |host| format!("<dt>Published by</dt><dd>{}</dd>", escape(host)),
    );
    let warning = if clients::is_loopback(&page.redirect) {
        "<p class=\"note\">This sends access to a program on the device you are using now. \
         Continue only if you just started connecting there.</p>"
    } else {
        ""
    };
    let option = |offered: bool, chosen: bool, name: &str, text: &str| {
        if offered {
            let checked = if chosen { " checked" } else { "" };
            format!("<label><input type=\"checkbox\" name=\"{name}\"{checked}> {text}</label>")
        } else {
            String::new()
        }
    };
    let error = error.map_or(String::new(), |e| {
        format!("<p class=\"error\" role=\"alert\">{}</p>", escape(e))
    });
    let body = format!(
        "<h1>Let “{name}” use your iPhone?</h1>{error}\
         <dl><dt>App</dt><dd>{name}</dd>{source}\
         <dt>Returns to</dt><dd><strong>{host}</strong><br>{uri}</dd></dl>{warning}\
         <form method=\"post\" action=\"/authorize\">\
         <input type=\"hidden\" name=\"page\" value=\"{id}\">\
         <p>It may:</p>{read}{control}\
         <label>Code from <code>ohand connect</code> on the computer that runs ohand:<br>\
         <input name=\"code\" inputmode=\"numeric\" autocomplete=\"off\" maxlength=\"9\" autofocus>\
         </label>\
         <button name=\"action\" value=\"allow\">Allow</button>\
         <button name=\"action\" value=\"deny\">Deny</button></form>",
        name = escape(&page.client.name),
        host = escape(host),
        uri = escape(&page.redirect_uri),
        id = escape(id),
        read = option(page.rights.read, chosen.read, "read", "See the screen"),
        control = option(
            page.rights.control,
            chosen.control,
            "control",
            "Control it: tap, type, open apps, lock"
        ),
    );
    // Browsers apply the policy to the redirect that follows too. An IPv6
    // address cannot be written in a policy.
    let app = if host.starts_with('[') {
        "http:".into()
    } else {
        page.redirect.origin().ascii_serialization()
    };
    html(StatusCode::OK, &body, &format!("'self' {app}"))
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
