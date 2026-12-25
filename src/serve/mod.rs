//! `ohand serve`: a long-running MCP server (Streamable HTTP) for one iPhone.
//!
//! A request passes these checks, in this order:
//! 1. [`tailnet`]: it arrived on a Tailscale address, from a Tailscale address,
//!    and [`connections`] has room for it.
//! 2. [`check_site`]: the `Host` and `Origin` headers, against DNS rebinding.
//! 3. [`check_token`]: which connection sent it, and whether the user gave that
//!    connection the permission the tool needs.
//! 4. [`desk`]: the owner has not taken control, still connected, and no protected app in front.
//!    These are checked again while the request runs.

pub mod access;
pub mod begin;
pub mod certificate;
pub(crate) mod clients;
mod commands;
mod connections;
pub mod desk;
mod gate;
pub mod handover;
mod health;
pub mod invite;
pub mod journal;
pub mod live;
pub(crate) mod login;
mod names;
mod notes;
pub(crate) mod private;
pub mod shortcut;
pub mod state;
pub mod tailnet;
#[cfg(test)]
pub(crate) mod tests;
mod timing;
mod tls;
mod tools;
pub mod view;
pub mod voice;
pub mod welcome;

use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
};
use tokio::{net::TcpListener, task::JoinSet, time::sleep};
use tokio_util::sync::CancellationToken;

use self::{
    access::Caller,
    connections::{Claim, read_body},
    desk::Desk,
    gate::Gate,
    invite::Trust,
    journal::Kind,
    login::Site,
    state::{Rights, Store},
    tailnet::TailnetOnly,
    tools::Tools,
    voice::Voice,
};
use crate::{
    aloud::{warn, warn_once},
    cli::{
        saved::Address,
        setup::words::{Language, Line, Words},
        way,
        wire::Listener,
    },
    control::{Connect, Limits},
    ending::asked_to_end,
    identity::Pairing,
    notices::Feed,
    phone::{Error, Result},
};

pub const DEFAULT_PORT: u16 = 7717;
const PATH: &str = "/mcp";
/// Stands for the pretend iPhone where others have a key.
const PRETEND: &str = "pretend";
/// For agents. Many give up on an answer after a minute.
const LONGEST_BATCH: Duration = Duration::from_secs(45);
const MAX_BODY: usize = 256 * 1024;
const MAX_LOGIN_BODY: usize = 16 * 1024;
/// How long running requests get to finish when the server stops.
const GOODBYE: Duration = Duration::from_secs(10);
/// How long the last commands get to hear their answers.
const TELLING: Duration = Duration::from_secs(1);

pub struct Options {
    pub port: u16,
    pub address: Option<IpAddr>,
    /// Names besides the address that agents use for this computer.
    pub names: Vec<String>,
    pub security: Security,
    pub store: Store,
    /// Where the owner's page gets its picture from.
    pub screen: Option<Arc<dyn view::Screen>>,
    /// The iPhone, for commands that ask for the same one. `None` for a pretend one,
    /// which they do not use. Otherwise the caller holds the claim to the iPhone.
    pub commands: Option<Address>,
}

/// How agents reach the server.
#[derive(Debug, Clone, PartialEq)]
pub enum Security {
    /// HTTPS with the certificate that ohand makes.
    Own,
    /// HTTPS with a certificate and its key from the owner.
    Files(PathBuf, PathBuf),
    PlainHttp,
}

impl Security {
    fn trust(&self) -> Trust {
        match self {
            Self::Own => Trust::Own,
            Self::Files(..) => Trust::Public,
            Self::PlainHttp => Trust::Nothing,
        }
    }
}

/// Serve until Ctrl-C or a stop signal. The connection that `phone` makes is
/// opened at once, unless the owner has control, and stays open. It gets the iPhone's
/// public key.
pub async fn run<C: Connect>(
    options: Options,
    phone: impl FnOnce(String) -> C + Send + 'static,
) -> Result<()> {
    run_until(options, phone, asked_to_end()).await
}

/// [`run`], and also lets go of everything when `end` is there.
pub async fn run_until<C: Connect>(
    options: Options,
    phone: impl FnOnce(String) -> C + Send + 'static,
    end: impl Future<Output = ()>,
) -> Result<()> {
    let failed =
        |what: &str, e: std::io::Error| Error::Invalid(format!("not started: {what}: {e}"));
    let look = || tailnet::local_addresses().map_err(|e| failed("cannot list networks", e));
    let ip = tailnet::choose(&look()?, options.address)?;
    let address = SocketAddr::new(ip, options.port);
    let trust = options.security.trust();
    let iphone = match &options.commands {
        Some(iphone) => Pairing::read(&iphone.pairing_file)?.iphone(),
        None => PRETEND.to_owned(),
    };
    let sites = sites(address, &options.names, trust)?;
    let tls = match &options.security {
        Security::Own => {
            let names = options.names.iter().map(|name| name.to_ascii_lowercase());
            Some(certificate::config(&options.store, ip, names.collect())?)
        }
        Security::Files(cert, key) => Some(tls::load(cert, key)?),
        Security::PlainHttp => None,
    };
    let listener = TcpListener::bind(address)
        .await
        .map_err(|e| failed(&format!("cannot listen on port {}", options.port), e))?;
    let listener = TailnetOnly {
        listener,
        allow: tailnet::allow,
        only: None,
    };
    // This computer stands for a pretend iPhone.
    let device = options.commands.as_ref().map_or(ip, |iphone| iphone.host);
    let names = way::own_names().await;
    let mut door = shortcut::Door::open(address, device, &names).await;
    let store = options.store;
    let _serving = handover::serve(&store)?;
    // At once, so that nobody is invited to the address of the last server.
    let state::Served { left_out, adopted } = store.update(|s| s.serves(&iphone))?;
    if left_out > 0 {
        say!(
            "This is another iPhone than before. The {left_out} connected with the other one need \
             a new invitation for this one."
        );
    }
    if adopted > 0 {
        // The setup asked before.
        say!(
            "ohand did not note for which iPhone {adopted} connected agents are, so they count for \
             this one. If they are for another one, run `ohand disconnect --all`."
        );
    }
    let page = door.as_ref().map(|d| d.pages()).map_err(Clone::clone);
    let shortcut = match &options.commands {
        Some(_) => door.as_ref().map(|d| d.address()).map_err(Clone::clone),
        None => Err("a pretend iPhone has none".to_owned()),
    };
    invite::note(&store, &sites, trust, &iphone, shortcut.clone(), page)?;
    let limits = Limits {
        batch: LONGEST_BATCH,
        ..Limits::default()
    };
    let stop = CancellationToken::new();
    let _stop_on_return = stop.clone().drop_guard();
    let key = iphone.clone();
    let phone = move || phone(key);
    let gate = Gate::open(
        phone,
        &store,
        limits,
        options.commands.clone(),
        stop.clone(),
    )
    .map_err(|e| failed("cannot start the iPhone thread", e))?;
    let desk = &gate.desk;
    let voice = Voice::new(
        store.clone(),
        options.commands.clone(),
        gate.feed.clone(),
        stop.clone(),
    );
    if let Ok(door) = &mut door {
        door.voice = Some(voice.clone());
    }

    // Their pages ended with the last server.
    store.update(state::State::forget_asking)?;
    say!("Serving MCP on Tailscale only: {}", sites[0].resource());
    if trust == Trust::Own {
        let public = certificate::public(&store)?;
        say!("Certificate (SHA-256): {}", public.fingerprint);
    }
    say!(
        "To let an agent in, run `ohand invite` in another terminal. An agent that has the \
         address and shows a number instead: run `ohand approve <number>`."
    );
    if voice::is_on(&store) && shortcut.is_ok() {
        say!("The shortcut on the iPhone that asks by voice can reach the server.");
    }
    if let (true, Err(why)) = (voice::is_on(&store), &shortcut) {
        complain!("warning: {}", voice::closed(why));
    }
    match &shortcut {
        _ if !shortcut::is_on(&store) => {}
        Ok(address) => say!("The shortcut on the iPhone uses {address}"),
        Err(why) => warn(Words::because(Line::ShortcutClosed, why), || {
            complain!("warning: {}", shortcut::closed(why));
        }),
    }
    // Agents do not need it, so they do not have to wait for it.
    let _view = match view::open(store.clone(), desk.clone(), options.screen).await {
        Ok(view) => {
            say!("To see the iPhone and take control in a browser, run `ohand view`.");
            Some(view)
        }
        Err(e) => {
            warn_once(Words::because(Line::NoView, &e), || {
                complain!("warning: `ohand view` does not work: {e}");
            });
            None
        }
    };
    let state = store.read()?;
    if state.is_taken() {
        say!(
            "You have control, so ohand does not connect to the iPhone yet. `ohand give` returns \
             control to the agents."
        );
    }

    let mut commands = JoinSet::new();
    if let Some(address) = options.commands {
        match Listener::open(store.dir()) {
            Ok(listener) => {
                let (desk, dir, stop) = (desk.clone(), store.dir().to_owned(), stop.clone());
                commands.spawn(async move {
                    commands::serve(listener, desk, &dir, address, stop).await;
                });
            }
            Err(e) => warn(Words::because(Line::NoCommands, &e), || {
                complain!("warning: commands do not work while the server runs: {e}");
            }),
        }
    }
    let (feed, runs) = (gate.feed.clone(), gate.runs.clone());
    let app = app(
        sites,
        desk.clone(),
        store.clone(),
        feed,
        runs,
        voice.clone(),
    );
    let owner = async {
        let door = async {
            if let Ok(door) = door {
                door.serve(store.clone(), stop.clone()).await;
            }
        };
        let ending = stop.run_until_cancelled(welcome::end_in_time(&store));
        tokio::join!(door, ending, voice.tend())
    };
    let server = connections::serve(listener, tls, app, stop.clone());
    let mut server = std::pin::pin!(async { tokio::join!(server, owner) });
    let mut has_ended = false;
    let result = tokio::select! {
        _ = &mut server => {
            has_ended = true;
            Ok(())
        }
        () = end => Ok(()),
        () = desk.stopped() => Err(Error::Invalid("stopped: the iPhone thread failed".into())),
        () = address_lost(ip) => Err(Error::Invalid(
            "stopped: this computer lost its Tailscale address. Turn Tailscale on and start again"
                .into(),
        )),
    };
    stop.cancel();
    if !has_ended {
        let _ = tokio::time::timeout(GOODBYE, server).await;
    }
    let result = close(desk, &store, result).await;
    // They have their answers now, and only have to hear them.
    let _ = tokio::time::timeout(TELLING, commands.join_next()).await;
    result
}

async fn close(desk: &Desk, store: &Store, result: Result<()>) -> Result<()> {
    let released = desk.close().await;
    handover::note_released(store.dir(), store.holder, released);
    journal::finish(store);
    ended(result, released)
}

/// What `ohand serve` ends with. `released`: nothing is held down on the iPhone.
fn ended(result: Result<()>, released: bool) -> Result<()> {
    if released {
        return result;
    }
    let held = "the iPhone did not confirm that the last finger or key was lifted, so it may still \
                be pressed. Check its screen";
    Err(Error::Invalid(match result {
        Ok(()) => format!("stopped, but {held}"),
        Err(e) => format!("{e}. Also, {held}"),
    }))
}

/// What the owner should know before approving this app.
pub fn approval_warnings(asking: &state::Asking, language: Language) -> Vec<String> {
    let warnings = url::Url::parse(&asking.returns_to)
        .map(|redirect| clients::warnings(&asking.client_id, &redirect))
        .unwrap_or_default();
    warnings.iter().map(|w| w.told_in(language)).collect()
}

/// Every address and name of this server. A public certificate is for names only.
fn sites(address: SocketAddr, names: &[String], trust: Trust) -> Result<Vec<Site>> {
    let mut hosts = Vec::new();
    if trust != Trust::Public {
        hosts.push(address.to_string());
    }
    for name in names {
        let valid = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
        if name.is_empty() || !name.chars().all(valid) {
            return Err(Error::Invalid(format!(
                "--allow-host takes a name only, without http:// or a port: {name:?}"
            )));
        }
        let name = name.to_ascii_lowercase();
        hosts.push(format!("{name}:{}", address.port()));
    }
    if hosts.is_empty() {
        return Err(Error::Invalid("--tls-cert needs --allow-host".into()));
    }
    let scheme = if trust == Trust::Nothing {
        "http"
    } else {
        "https"
    };
    Ok(hosts
        .into_iter()
        .map(|host| Site(format!("{scheme}://{host}")))
        .collect())
}

fn app(
    sites: Vec<Site>,
    desk: Desk,
    store: Store,
    feed: Feed,
    runs: PathBuf,
    voice: Voice,
) -> Router {
    let origins: Vec<String> = sites.iter().map(|site| site.0.clone()).collect();
    let hosts = origins
        .iter()
        .map(|o| o.split_once("://").map_or("", |o| o.1));
    let config = StreamableHttpServerConfig::default()
        // Sessions are gone from MCP 2026-07-28, and older clients work without
        // them. Without sessions there is also nothing to steal or to revoke.
        .with_legacy_session_mode(false)
        .with_max_request_body_bytes(MAX_BODY)
        .with_allowed_hosts(hosts)
        .with_allowed_origins(origins.clone())
        .enforce_origin_validation();
    let tools = Tools::new(desk, store.clone(), feed.clone(), runs, voice);
    let mcp = StreamableHttpService::new(
        move || Ok(tools.clone()),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    let app = Router::new()
        .route_service(PATH, mcp)
        .route_layer(from_fn_with_state(store.clone(), check_token))
        .merge(login::routes(store.clone(), feed))
        .merge(shortcut::routes(store));
    only_at(sites, app)
}

/// Answers only to these addresses.
fn only_at(sites: Vec<Site>, app: Router) -> Router {
    app.layer(axum::extract::DefaultBodyLimit::max(MAX_LOGIN_BODY))
        .layer(from_fn_with_state(Arc::<[Site]>::from(sites), check_site))
}

/// Only one header of this name, and only text.
fn only(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

/// Every page and endpoint, not only MCP, answers to its own names only. A web
/// page elsewhere can neither read nor send anything.
async fn check_site(
    State(sites): State<Arc<[Site]>>,
    mut request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let host = only(headers, header::HOST).unwrap_or_default();
    let site = sites.iter().find(|site| {
        let name = site.0.split_once("://").map_or("", |s| s.1);
        name.eq_ignore_ascii_case(host)
    });
    let Some(site) = site else {
        return (StatusCode::FORBIDDEN, "wrong Host").into_response();
    };
    if headers.contains_key(header::ORIGIN)
        && !only(headers, header::ORIGIN).is_some_and(|o| o.eq_ignore_ascii_case(&site.0))
    {
        return (StatusCode::FORBIDDEN, "wrong Origin").into_response();
    }
    let site = site.clone();
    request.extensions_mut().insert(site);
    next.run(request).await
}

/// The MCP endpoint needs an access token for this very address.
async fn check_token(State(store): State<Store>, request: Request, next: Next) -> Response {
    let (mut parts, body) = request.into_parts();
    let Some(site) = parts.extensions.get::<Site>().cloned() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let refuse = |status, error, rights| {
        let challenge: HeaderValue = site.challenge(error, rights);
        (status, [(header::WWW_AUTHENTICATE, challenge)]).into_response()
    };
    if !parts.headers.contains_key(header::AUTHORIZATION) {
        return refuse(StatusCode::UNAUTHORIZED, None, Rights::ALL);
    }
    let token = only(&parts.headers, header::AUTHORIZATION)
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
        .map(|(_, token)| token.trim())
        .unwrap_or_default();
    let Ok(state) = store.read() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some((id, connection)) = state.identify(store.now(), token, &site.resource()) else {
        return refuse(StatusCode::UNAUTHORIZED, Some("invalid_token"), Rights::ALL);
    };
    let caller = Caller {
        connection: id.to_owned(),
        app: connection.name.clone(),
    };
    let body = match read_body(body, MAX_BODY).await {
        Ok(body) => body,
        Err(status) => return status.into_response(),
    };
    let claim = parts.extensions.get::<Claim>();
    if let Some(Err(why)) = claim.map(|claim| claim.accept(id)) {
        return (StatusCode::SERVICE_UNAVAILABLE, why).into_response();
    }
    // Tells the agent how to ask for more. The desk decides again on its own.
    if let Some((action, needed)) = tools::called(&body)
        && !needed.within(connection.rights)
    {
        let (kind, app) = (Kind::Other, &connection.name);
        journal::write(&store, kind, id, app, &action, "no_permission");
        return refuse(StatusCode::FORBIDDEN, Some("insufficient_scope"), needed);
    }
    // Nothing behind this needs the token.
    parts.headers.remove(header::AUTHORIZATION);
    parts.extensions.insert(caller);
    next.run(Request::from_parts(parts, Body::from(body))).await
}

/// Ends when the address is gone for a while, not for a moment. Someone else
/// could be given it later.
async fn address_lost(ip: IpAddr) {
    let mut misses = 0;
    while misses < 3 {
        sleep(Duration::from_secs(5)).await;
        let there =
            tailnet::local_addresses().is_ok_and(|all| tailnet::choose(&all, Some(ip)).is_ok());
        misses = if there { 0 } else { misses + 1 };
    }
}
