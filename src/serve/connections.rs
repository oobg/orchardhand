//! Answers HTTP on every accepted connection, and keeps a few devices from using
//! up all of them.
//!
//! A connection costs a file, and some systems give a program only 256. So there
//! is a limit for each device and for all of them together. When one is reached,
//! the oldest connection that has not shown what it is for makes room. One with
//! an accepted request is never closed for another.

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    http::{Request, StatusCode},
};
use hyper::{body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use rustls::ServerConfig;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};
use tokio_rustls::TlsAcceptor;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use tower_service::Service;

use super::tailnet::TailnetOnly;

/// How long a connection may take to agree on encryption.
const HANDSHAKE: Duration = Duration::from_secs(10);
const FROM_ONE_DEVICE: usize = 24;
const TOGETHER: usize = 96;
/// How long a connection may wait before the headers of its first or next
/// request are complete.
const HEADERS: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });
/// How long the body of a request may take.
const BODY: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 15 });

/// The device a request came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peer(pub IpAddr);

const NEW: u8 = 0;
const ACCEPTED: u8 = 1;
const CLOSED: u8 = 2;

/// Lets a request protect its connection from making room for others.
#[derive(Clone, Default)]
pub struct Standing(Arc<AtomicU8>);

impl Standing {
    /// `false` when the connection is already being closed.
    pub fn accept(&self) -> bool {
        self.change(ACCEPTED) || self.0.load(Ordering::SeqCst) == ACCEPTED
    }

    fn close(&self) -> bool {
        self.change(CLOSED)
    }

    fn change(&self, to: u8) -> bool {
        self.0
            .compare_exchange(NEW, to, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
}

struct Entry {
    id: u64,
    device: IpAddr,
    standing: Standing,
    leave: CancellationToken,
}

/// The open connections, oldest first.
#[derive(Default)]
struct Table {
    next: u64,
    entries: Vec<Entry>,
}

#[derive(Clone, Default)]
struct Connections(Arc<Mutex<Table>>);

/// One place in the table, until it is dropped.
struct Seat {
    id: u64,
    device: IpAddr,
    standing: Standing,
    leave: CancellationToken,
    all: Connections,
}

impl Connections {
    fn table(&self) -> MutexGuard<'_, Table> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `None` when there is no room and nobody has to make any.
    fn admit(&self, device: IpAddr) -> Option<Seat> {
        let mut table = self.table();
        let mut counts = HashMap::<IpAddr, usize>::new();
        for entry in &table.entries {
            *counts.entry(entry.device).or_default() += 1;
        }
        if counts.get(&device).is_some_and(|n| *n >= FROM_ONE_DEVICE) {
            table.make_room(|entry| entry.device == device)?;
        } else if table.entries.len() >= TOGETHER {
            // From whoever has the most, so that a single connection is safe.
            let mut devices: Vec<_> = counts.into_iter().collect();
            devices.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
            devices
                .into_iter()
                .find_map(|(busiest, _)| table.make_room(|entry| entry.device == busiest))?;
        }
        table.next += 1;
        let entry = Entry {
            id: table.next,
            device,
            standing: Standing::default(),
            leave: CancellationToken::new(),
        };
        let seat = Seat {
            id: entry.id,
            device,
            standing: entry.standing.clone(),
            leave: entry.leave.clone(),
            all: self.clone(),
        };
        table.entries.push(entry);
        Some(seat)
    }
}

impl Table {
    fn make_room(&mut self, from: impl Fn(&Entry) -> bool) -> Option<()> {
        let oldest = self
            .entries
            .iter()
            .position(|entry| from(entry) && entry.standing.close())?;
        self.entries.remove(oldest).leave.cancel();
        Some(())
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.all.table().entries.retain(|entry| entry.id != self.id);
    }
}

/// Runs until `stop` is cancelled and the open requests are finished. With `tls`
/// it is HTTPS.
pub async fn serve(
    mut listener: TailnetOnly,
    tls: Option<Arc<ServerConfig>>,
    app: Router,
    stop: CancellationToken,
) {
    let tls = tls.map(TlsAcceptor::from);
    let connections = Connections::default();
    let tasks = TaskTracker::new();
    loop {
        let (stream, peer) = tokio::select! {
            biased;
            () = stop.cancelled() => break,
            accepted = axum::serve::Listener::accept(&mut listener) => accepted,
        };
        if let Some(seat) = connections.admit(peer.ip()) {
            let (tls, app, stop) = (tls.clone(), app.clone(), stop.clone());
            tasks.spawn(async move {
                let Some(tls) = tls else {
                    return answer(stream, seat, app, stop).await;
                };
                let secured = tokio::select! {
                    secured = timeout(HANDSHAKE, tls.accept(stream)) => secured,
                    () = seat.leave.cancelled() => return,
                    () = stop.cancelled() => return,
                };
                if let Ok(Ok(stream)) = secured {
                    answer(stream, seat, app, stop).await;
                }
            });
        }
    }
    drop(listener);
    tasks.close();
    tasks.wait().await;
}

async fn answer<S>(stream: S, seat: Seat, app: Router, stop: CancellationToken)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let service = service_fn(|mut request: Request<Incoming>| {
        request.extensions_mut().insert(Peer(seat.device));
        request.extensions_mut().insert(seat.standing.clone());
        app.clone().call(request.map(Body::new))
    });
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADERS)
        .serve_connection(TokioIo::new(stream), service);
    let mut connection = std::pin::pin!(connection);
    let mut stopping = false;
    loop {
        tokio::select! {
            _ = connection.as_mut() => return,
            () = seat.leave.cancelled() => return,
            () = stop.cancelled(), if !stopping => {
                stopping = true;
                connection.as_mut().graceful_shutdown();
            }
        }
    }
}

pub async fn read_body(body: Body, limit: usize) -> Result<Bytes, StatusCode> {
    match timeout(BODY, to_bytes(body, limit)).await {
        Ok(Ok(body)) => Ok(body),
        Ok(Err(_)) => Err(StatusCode::PAYLOAD_TOO_LARGE),
        Err(_) => Err(StatusCode::REQUEST_TIMEOUT),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(n: usize) -> IpAddr {
        IpAddr::from([100, 64, 0, u8::try_from(n).unwrap()])
    }

    #[test]
    fn a_device_at_its_limit_closes_its_own_oldest_connection() {
        let all = Connections::default();
        let other = all.admit(device(2)).unwrap();
        let seats: Vec<_> = (0..=FROM_ONE_DEVICE)
            .map(|_| all.admit(device(1)).unwrap())
            .collect();
        let closed: Vec<_> = seats.iter().map(|s| s.leave.is_cancelled()).collect();
        assert!(closed[0] && !closed[1..].contains(&true));
        assert!(!other.leave.is_cancelled());
        assert!(!seats[0].standing.accept(), "too late");
    }

    #[test]
    fn a_connection_with_an_accepted_request_stays() {
        let all = Connections::default();
        let seats: Vec<_> = (0..FROM_ONE_DEVICE)
            .map(|_| all.admit(device(1)).unwrap())
            .collect();
        assert!(seats[1..].iter().all(|s| s.standing.accept()));
        assert!(all.admit(device(1)).is_some());
        assert!(seats[0].leave.is_cancelled());
        let last = all.admit(device(1)).unwrap();
        assert!(last.standing.accept() && last.standing.accept());
        assert!(all.admit(device(1)).is_none());
        assert!(!seats[1..].iter().any(|s| s.leave.is_cancelled()));
        assert!(all.admit(device(2)).is_some());
        drop(last);
        assert!(all.admit(device(1)).is_some());
    }

    #[test]
    fn many_devices_together_have_a_limit_too() {
        let all = Connections::default();
        let single = all.admit(device(0)).unwrap();
        let seats: Vec<_> = (0..3 * TOGETHER)
            .map(|n| all.admit(device(1 + n % 8)).unwrap())
            .collect();
        assert_eq!(all.table().entries.len(), TOGETHER);
        assert!(!single.leave.is_cancelled());
        let open = seats.iter().filter(|s| !s.leave.is_cancelled()).count();
        assert_eq!(open, TOGETHER - 1);
    }
}
