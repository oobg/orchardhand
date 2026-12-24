//! `ohand serve`: a long-running MCP server (Streamable HTTP) for one iPhone.
//!
//! A request passes these checks, in this order:
//! 1. [`tailnet`]: it arrived on a Tailscale address, from a Tailscale address,
//!    and [`connections`] has room for it.
//! 2. [`access::Access::identify`]: who sent it.
//! 3. rmcp: the `Host` and `Origin` headers, against DNS rebinding.
//! 4. [`access::Access::permit`]: whether they may do this now.

pub mod access;
mod connections;
pub mod desk;
pub mod tailnet;
#[cfg(test)]
mod tests;
mod tools;

use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::StatusCode,
    middleware::{Next, from_fn_with_state},
    response::Response,
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
};
use tokio::{net::TcpListener, time::sleep};
use tokio_util::sync::CancellationToken;

use self::{
    access::{Access, EveryoneOnTheTailnet},
    connections::{Standing, read_body},
    desk::{Desk, Patience},
    tailnet::TailnetOnly,
    tools::Tools,
};
use crate::phone::{Error, Reach, Result};

pub const DEFAULT_PORT: u16 = 7717;
const PATH: &str = "/mcp";
const MAX_BODY: usize = 256 * 1024;
/// How long running requests get to finish when the server stops.
const GOODBYE: Duration = Duration::from_secs(10);

pub struct Options {
    pub port: u16,
    pub address: Option<IpAddr>,
    /// Names besides the address that agents use for this computer.
    pub names: Vec<String>,
}

/// Serve until Ctrl-C or a stop signal. The iPhone is first contacted when an
/// agent asks for something.
pub async fn run<R: Reach + Send + 'static>(options: Options, phone: R) -> Result<()> {
    let failed =
        |what: &str, e: std::io::Error| Error::Invalid(format!("not started: {what}: {e}"));
    let look = || tailnet::local_addresses().map_err(|e| failed("cannot list networks", e));
    let ip = tailnet::choose(&look()?, options.address)?;
    let address = SocketAddr::new(ip, options.port);
    let hosts = hosts(address, &options.names)?;
    let listener = TcpListener::bind(address)
        .await
        .map_err(|e| failed(&format!("cannot listen on port {}", options.port), e))?;
    let listener = TailnetOnly {
        listener,
        allow: tailnet::allow,
    };
    let access: Arc<dyn Access> = Arc::new(EveryoneOnTheTailnet);
    let desk = Desk::open(phone, access.clone(), Patience::default())
        .map_err(|e| failed("cannot start the iPhone thread", e))?;

    println!("Serving MCP on Tailscale only: http://{address}{PATH}");
    eprintln!(
        "warning: there is no login yet. Everything that your tailnet's access rules let reach \
         port {} can see and control the iPhone.",
        options.port
    );

    let stop = CancellationToken::new();
    let _stop_on_return = stop.clone().drop_guard();
    let app = app(&hosts, desk.clone(), access);
    let mut server = std::pin::pin!(connections::serve(listener, app, stop.clone()));
    let result = tokio::select! {
        () = &mut server => return Ok(()),
        () = stop_signal() => Ok(()),
        () = desk.stopped() => Err(Error::Invalid("stopped: the iPhone thread failed".into())),
        () = address_lost(ip) => Err(Error::Invalid(
            "stopped: this computer lost its Tailscale address. Turn Tailscale on and start again"
                .into(),
        )),
    };
    stop.cancel();
    let _ = tokio::time::timeout(GOODBYE, server).await;
    result
}

/// The `Host` values that belong to this server, always with the port: rmcp
/// takes an entry without one to mean any port.
fn hosts(address: SocketAddr, names: &[String]) -> Result<Vec<String>> {
    let mut hosts = vec![address.to_string()];
    for name in names {
        let valid = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
        if name.is_empty() || !name.chars().all(valid) {
            return Err(Error::Invalid(format!(
                "--allow-host takes a name only, without http:// or a port: {name:?}"
            )));
        }
        hosts.push(format!("{name}:{}", address.port()));
    }
    Ok(hosts)
}

fn app(hosts: &[String], desk: Desk, access: Arc<dyn Access>) -> Router {
    let config = StreamableHttpServerConfig::default()
        // Sessions are gone from MCP 2026-07-28, and older clients work without
        // them. Without sessions there is also nothing to steal or to revoke.
        .with_legacy_session_mode(false)
        .with_max_request_body_bytes(MAX_BODY)
        .with_allowed_hosts(hosts)
        .with_allowed_origins(hosts.iter().map(|host| format!("http://{host}")))
        .enforce_origin_validation();
    let mcp = StreamableHttpService::new(
        move || Ok(Tools { desk: desk.clone() }),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    Router::new()
        .route_service(PATH, mcp)
        .layer(from_fn_with_state(access, identify))
}

async fn identify(
    State(access): State<Arc<dyn Access>>,
    request: Request,
    next: Next,
) -> std::result::Result<Response, StatusCode> {
    let (mut parts, body) = request.into_parts();
    let caller = access.identify(&parts.headers)?;
    let body = read_body(body, MAX_BODY).await?;
    let standing = parts.extensions.get::<Standing>();
    if standing.is_some_and(|standing| !standing.accept()) {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    parts.extensions.insert(caller);
    Ok(next.run(Request::from_parts(parts, Body::from(body))).await)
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

async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
