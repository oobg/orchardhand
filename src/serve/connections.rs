//! Answers HTTP on every accepted connection, and keeps a few devices from using
//! up all of them, or one agent all of its device's.
//!
//! A connection costs a file, and some systems give a program only 256. So there
//! is a limit for each device and for all of them together. When one is reached,
//! one that its agent has too many of makes room, then the oldest that has not
//! shown what it is for, and then the oldest idle one. One with a running accepted
//! request is never closed for another.
//!
//! When all of them are busy, a few extra ones are still let in, but not for
//! agents. So the owner can always take control.

use std::{
    collections::HashMap,
    convert::Infallible,
    net::IpAddr,
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    http::{Request, StatusCode},
};
use hyper::{
    body::{Frame, Incoming, SizeHint},
    server::conn::http1,
    service::service_fn,
};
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
const FROM_ONE_DEVICE: usize = 48;
/// Connections with accepted requests. The rest of a device's is for its other
/// agents, and for connections that have not sent a request yet. More than 4
/// requests of an agent do not wait for the iPhone anyway.
const FROM_ONE_AGENT: usize = 8;
const TOGETHER: usize = 96;
/// Extra connections, beyond the limits above.
const EXTRA_FROM_ONE_DEVICE: usize = 2;
const EXTRA: usize = 8;
/// How long a connection may wait before the headers of its first or next
/// request are complete.
const HEADERS: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });
/// How long the body of a request may take.
const BODY: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 15 });

/// The device a request came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peer(pub IpAddr);

const NEW: u8 = 0;
/// An accepted request is being answered.
const BUSY: u8 = 1;
/// Between accepted requests.
const IDLE: u8 = 2;
/// Not busy, and its agent has enough others.
const SPARE: u8 = 3;
/// How long an idle connection may take to send what is left of an answer.
const REST: Duration = Duration::from_secs(1);

/// What a connection is doing.
#[derive(Clone, Default)]
struct Standing(Arc<AtomicU8>);

impl Standing {
    fn is(&self, what: u8) -> bool {
        self.0.load(Ordering::SeqCst) == what
    }

    fn set(&self, what: u8) {
        self.0.store(what, Ordering::SeqCst);
    }

    fn change(&self, from: u8, to: u8) -> bool {
        self.0
            .compare_exchange(from, to, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
}

/// Lets a request protect its connection from making room for others, until it
/// is answered.
#[derive(Clone)]
pub struct Claim {
    id: u64,
    all: Connections,
}

impl Claim {
    /// `false` when the connection is already being closed, or when `agent` uses
    /// too many others.
    pub fn accept(&self, agent: &str) -> bool {
        let mut table = self.all.table();
        let own = |entry: &Entry| entry.id == self.id;
        let Some(entry) = table.entries.iter().find(|e| own(e)) else {
            return false;
        };
        if entry.extra {
            // Kept open, it would be refused forever.
            entry.finish.store(true, Ordering::SeqCst);
            entry.leave.cancel();
            return false;
        }
        let others: Vec<_> = table
            .entries
            .iter()
            .filter(|e| !own(e) && e.agent.as_deref() == Some(agent) && !e.standing.is(SPARE))
            .collect();
        // Closing an idle one now would only make the agent connect again.
        let full = others.len() >= FROM_ONE_AGENT
            && !others.iter().any(|e| e.standing.change(IDLE, SPARE));
        let Some(entry) = table.entries.iter_mut().find(|e| own(e)) else {
            return false;
        };
        entry.agent = Some(agent.to_owned());
        entry.standing.set(if full { SPARE } else { BUSY });
        !full
    }

    /// For the owner, who has no limit.
    pub fn hold(&self) {
        let mut table = self.all.table();
        if let Some(entry) = table.entries.iter_mut().find(|e| e.id == self.id) {
            entry.agent = None;
            entry.standing.set(BUSY);
        }
    }
}

/// An answer. When all of it is sent, or it is given up, its request is over.
struct Answer {
    body: Body,
    standing: Standing,
}

impl Drop for Answer {
    fn drop(&mut self) {
        self.standing.change(BUSY, IDLE);
    }
}

impl hyper::body::Body for Answer {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

struct Entry {
    id: u64,
    device: IpAddr,
    /// Not for agents.
    extra: bool,
    /// Who sent its last accepted request.
    agent: Option<String>,
    standing: Standing,
    /// Asks it to end. Whether it may finish an answer is up to `finish`.
    leave: CancellationToken,
    /// Set when it has had a request, whose answer may still be on its way.
    finish: Arc<AtomicBool>,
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
    finish: Arc<AtomicBool>,
    all: Connections,
}

impl Connections {
    fn table(&self) -> MutexGuard<'_, Table> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `None` when there is no room and nobody has to make any.
    fn admit(&self, device: IpAddr) -> Option<Seat> {
        let mut table = self.table();
        let extra = table.fit(device, false).is_none();
        if extra {
            table.fit(device, true)?;
        }
        table.next += 1;
        let entry = Entry {
            id: table.next,
            device,
            extra,
            agent: None,
            standing: Standing::default(),
            leave: CancellationToken::new(),
            finish: Arc::default(),
        };
        let seat = Seat {
            id: entry.id,
            device,
            standing: entry.standing.clone(),
            leave: entry.leave.clone(),
            finish: entry.finish.clone(),
            all: self.clone(),
        };
        table.entries.push(entry);
        Some(seat)
    }
}

impl Table {
    /// Makes sure that there is room for one more, among the extra ones or the
    /// others.
    fn fit(&mut self, device: IpAddr, extra: bool) -> Option<()> {
        let (from_one, together) = if extra {
            (EXTRA_FROM_ONE_DEVICE, EXTRA)
        } else {
            (FROM_ONE_DEVICE, TOGETHER)
        };
        let mut counts = HashMap::<IpAddr, usize>::new();
        for entry in self.entries.iter().filter(|e| e.extra == extra) {
            *counts.entry(entry.device).or_default() += 1;
        }
        if counts.get(&device).is_some_and(|n| *n >= from_one) {
            return self.make_room(|e| e.extra == extra && e.device == device);
        }
        if counts.values().sum::<usize>() < together {
            return Some(());
        }
        // From whoever has the most. The only connection of a device stays, and the
        // new one becomes an extra one instead.
        let mut devices: Vec<_> = counts
            .into_iter()
            .filter(|(_, count)| extra || *count > 1)
            .collect();
        devices.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        devices
            .into_iter()
            .find_map(|(busiest, _)| self.make_room(|e| e.extra == extra && e.device == busiest))
    }

    /// Closes the oldest connection of the first kind that there is.
    fn make_room(&mut self, from: impl Fn(&Entry) -> bool) -> Option<()> {
        let (oldest, was) = [SPARE, NEW, IDLE].iter().find_map(|was| {
            let closes = |entry: &Entry| from(entry) && entry.standing.is(*was);
            Some((self.entries.iter().position(closes)?, *was))
        })?;
        // Not in the table any more, so no request on it is accepted.
        let entry = self.entries.remove(oldest);
        entry.finish.store(was != NEW, Ordering::SeqCst);
        entry.leave.cancel();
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
        request.extensions_mut().insert(Claim {
            id: seat.id,
            all: seat.all.clone(),
        });
        let standing = seat.standing.clone();
        let answer = app.clone().call(request.map(Body::new));
        async move {
            let answer = answer.await?;
            Ok::<_, Infallible>(answer.map(|body| Answer { body, standing }))
        }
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
            () = seat.leave.cancelled() => {
                if seat.finish.load(Ordering::SeqCst) {
                    connection.as_mut().graceful_shutdown();
                    let _ = timeout(REST, connection.as_mut()).await;
                }
                return;
            }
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

    impl Seat {
        fn accept(&self, agent: usize) -> bool {
            let all = self.all.clone();
            Claim { id: self.id, all }.accept(&agent.to_string())
        }

        fn hold(&self) {
            let all = self.all.clone();
            Claim { id: self.id, all }.hold();
        }

        fn is_extra(&self) -> bool {
            let table = self.all.table();
            table.entries.iter().any(|e| e.id == self.id && e.extra)
        }

        fn answered(&self) {
            drop(Answer {
                body: Body::empty(),
                standing: self.standing.clone(),
            });
        }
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
        assert!(!seats[0].accept(0), "too late");
    }

    #[test]
    fn a_connection_with_an_accepted_request_stays() {
        let all = Connections::default();
        let seats: Vec<_> = (0..FROM_ONE_DEVICE)
            .map(|_| all.admit(device(1)).unwrap())
            .collect();
        assert!(seats[1..].iter().zip(1..).all(|(s, n)| s.accept(n)));
        assert!(all.admit(device(1)).is_some());
        assert!(seats[0].leave.is_cancelled());
        let last = all.admit(device(1)).unwrap();
        assert!(last.accept(9) && last.accept(9));
        assert!(all.admit(device(1)).unwrap().is_extra());
        assert!(!seats[1..].iter().any(|s| s.leave.is_cancelled()));
        assert!(all.admit(device(2)).is_some());
        drop(last);
        assert!(!all.admit(device(1)).unwrap().is_extra());
    }

    #[test]
    fn an_idle_connection_makes_room_after_the_new_ones() {
        let all = Connections::default();
        let seats: Vec<_> = (0..FROM_ONE_DEVICE)
            .map(|_| all.admit(device(1)).unwrap())
            .collect();
        assert!(
            seats[..FROM_ONE_DEVICE - 1]
                .iter()
                .zip(0..)
                .all(|(s, n)| s.accept(n))
        );
        for seat in &seats[2..4] {
            seat.answered();
        }
        let closed = || -> Vec<usize> {
            let closed = |n: &usize| seats[*n].leave.is_cancelled();
            (0..seats.len()).filter(closed).collect()
        };
        let mut later = Vec::new();
        let last = FROM_ONE_DEVICE - 1;
        for expected in [vec![last], vec![2, last], vec![2, 3, last]] {
            let seat = all.admit(device(1)).unwrap();
            assert!(seat.accept(100 + later.len()));
            later.push(seat);
            assert_eq!(closed(), expected);
        }
        assert!(!seats[2].accept(2));
        assert!(all.admit(device(1)).unwrap().is_extra());
    }

    #[test]
    fn an_agent_leaves_room_for_the_others_on_its_device() {
        let all = Connections::default();
        let admit = || all.admit(device(1)).unwrap();
        let other = admit();
        assert!(other.accept(2));
        other.answered();
        let fresh = admit();
        let seats: Vec<_> = (0..FROM_ONE_AGENT).map(|_| admit()).collect();
        assert!(seats.iter().all(|s| s.accept(1)));
        // More are refused and are the first to go.
        let more: Vec<_> = (0..2 * FROM_ONE_DEVICE)
            .map(|_| {
                let seat = admit();
                assert!(!seat.accept(1));
                seat
            })
            .collect();
        let open = more.iter().filter(|s| !s.leave.is_cancelled()).count();
        assert_eq!(open, FROM_ONE_DEVICE - FROM_ONE_AGENT - 2);
        assert!(fresh.accept(2) && other.accept(2));
        // When one is idle, another can take its turn.
        seats[3].answered();
        let last = more.last().unwrap();
        assert!(last.accept(1));
        assert!(!seats[3].accept(1));
        assert!(!seats.iter().any(|s| s.leave.is_cancelled()));
    }

    #[test]
    fn the_owner_gets_in_while_every_connection_is_busy() {
        let all = Connections::default();
        let busy: Vec<_> = (0..TOGETHER)
            .map(|n| {
                let seat = all.admit(device(1 + n / FROM_ONE_DEVICE)).unwrap();
                assert!(seat.accept(n));
                seat
            })
            .collect();
        let agent = all.admit(device(1)).unwrap();
        assert!(agent.is_extra() && !agent.accept(0), "not for agents");
        assert!(agent.leave.is_cancelled(), "so that it connects again");
        drop(agent);

        let phone = all.admit(device(9)).unwrap();
        phone.hold();
        let storm: Vec<_> = (0..200)
            .filter_map(|n| all.admit(device(1 + n % 8)))
            .collect();
        assert_eq!(storm.len(), 200);
        assert!(all.table().entries.len() <= TOGETHER + EXTRA);
        let again = all.admit(device(9)).unwrap();
        assert!(!again.leave.is_cancelled() && !phone.leave.is_cancelled());
        assert!(!busy.iter().any(|s| s.leave.is_cancelled()));
    }

    #[test]
    fn many_connections_of_agents_do_not_close_the_only_one_of_the_phone() {
        let all = Connections::default();
        // It has connected and its request is still on the way.
        let phone = all.admit(device(9)).unwrap();
        let storm: Vec<_> = (0..500)
            .map(|n| all.admit(device(1 + n % 2)).unwrap())
            .collect();
        assert!(!phone.leave.is_cancelled());
        // One that an agent used before does not count for that agent any more.
        assert!(phone.accept(1));
        phone.hold();
        assert_eq!(all.table().entries[0].agent, None);
        drop(storm);
    }

    #[test]
    fn busy_agents_do_not_close_the_only_connection_of_the_phone() {
        let all = Connections::default();
        let busy: Vec<_> = (1..TOGETHER)
            .map(|n| {
                let seat = all.admit(device(1 + n / FROM_ONE_DEVICE)).unwrap();
                assert!(seat.accept(n));
                seat
            })
            .collect();
        // Its request is still on the way.
        let phone = all.admit(device(9)).unwrap();
        let more: Vec<_> = (0..50)
            .filter_map(|n| all.admit(device(3 + n % 4)))
            .collect();
        assert!(!phone.leave.is_cancelled());
        assert!(!busy.iter().any(|s| s.leave.is_cancelled()));
        drop(more);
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
