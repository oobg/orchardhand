//! Keep one unused connection ready per tunnel. Screen notifications carry
//! no request ID, so even a matching stop reply and an empty inbox cannot
//! rule out a late screen. Only preconnect an unused socket. Never send a
//! start until the next authorized request.

use super::*;
use idevice::tcp::handle::AdapterHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::{io::AsyncReadExt, task::JoinSet};

const IDLE: Duration = Duration::from_secs(30);
const CLOSE: Duration = Duration::from_millis(100);

pub struct Service<S = super::super::Socket> {
    standby: Arc<Mutex<Option<Standby<S>>>>,
    retired: Arc<AtomicBool>,
}

impl<S> Default for Service<S> {
    fn default() -> Self {
        Self {
            standby: Arc::default(),
            retired: Arc::default(),
        }
    }
}

struct Standby<S> {
    take: oneshot::Sender<()>,
    // Dropping the service gives up the claim on any pending connection.
    task: JoinSet<Option<S>>,
}

impl<S: AsyncRead + Unpin + Send + 'static> Standby<S> {
    fn new(open: impl Future<Output = Result<S, Unread>> + Send + 'static) -> Self {
        let (take, wanted) = oneshot::channel();
        let mut task = JoinSet::new();
        task.spawn(async move {
            let until = Instant::now() + IDLE;
            let mut byte = [0];
            let mut stream = timeout_at(until, open).await.ok()?.ok()?;
            tokio::select! {
                biased;
                _ = stream.read(&mut byte) => None,
                _ = tokio::time::sleep_until(until) => None,
                request = wanted => request.ok().map(|()| stream),
            }
        });
        Self { take, task }
    }

    async fn claim(mut self) -> Option<S> {
        self.take.send(()).ok()?;
        self.task.join_next().await?.ok()?
    }
}

impl Service {
    pub fn clear(&mut self) {
        // A new standby slot on the same tunnel keeps its retirement flag.
        self.standby = Arc::default();
    }

    pub fn needs_new_tunnel(&self) -> bool {
        self.retired.load(Ordering::Relaxed)
    }

    pub fn read(
        &self,
        adapter: &AdapterHandle,
        port: u16,
        turns: &Turns,
        quick: bool,
    ) -> TreeReading {
        if self.needs_new_tunnel() {
            return Box::pin(async { Err(Unread::Disconnected("the AX tunnel closed".into())) });
        }
        let opener = adapter.clone();
        let retired = self.retired.clone();
        let open = move || {
            let mut adapter = opener.clone();
            let retired = retired.clone();
            async move {
                // The adapter can complete a handshake after we stop waiting.
                // Keep a receiver for that socket so its handle drops and
                // sends FIN even on timeout, cancellation or standby eviction.
                let opening = tokio::spawn(async move {
                    let result = adapter.connect(port).await;
                    if result
                        .as_ref()
                        .is_err_and(|e| e.kind() == io::ErrorKind::TimedOut)
                    {
                        // jktcp 0.1.8 gave up the receiver. A later SYN-ACK
                        // can still open a socket with no handle to close it.
                        // Only this adapter owns it. Retire the tunnel and
                        // let the worker reconnect on a new authorized request.
                        retired.store(true, Ordering::Relaxed);
                        let _ = adapter.close().await;
                    }
                    result
                });
                let stream = timeout(OPEN, opening)
                    .await
                    .map_err(|_| Unread::NoData(OPEN))?
                    .map_err(|_| Unread::Disconnected("the AX connection task ended".into()))?
                    .map_err(|e| Unread::BadData(format!("the service refused: {e}")))?;
                Ok(Box::new(stream) as super::super::Socket)
            }
        };
        let adapter = adapter.clone();
        // Asking for a local port only fails when the whole tunnel is gone.
        let is_alive = move || {
            let adapter = adapter.clone();
            async move {
                // Local adapter operation, with no device round trip. A
                // timeout cannot prove that the phone closed the service.
                super::super::probe_tunnel(adapter, Duration::from_millis(100)).await == Some(true)
            }
        };
        self.request(open, is_alive, turns.clone(), quick)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> Service<S> {
    fn request<F, H>(
        &self,
        open: impl Fn() -> F + Send + 'static,
        is_alive: impl Fn() -> H + Send + 'static,
        turns: Turns,
        quick: bool,
    ) -> TreeReading
    where
        F: Future<Output = Result<S, Unread>> + Send + 'static,
        H: Future<Output = bool> + Send,
    {
        let slot = Arc::downgrade(&self.standby);
        let (mut caller, answer) = oneshot::channel();
        tokio::spawn(async move {
            let mut state = turns.0.lock().await;
            if caller.is_closed() || state.closed {
                return;
            }
            let idle = match slot.upgrade() {
                Some(slot) => slot.lock().await.take(),
                None => None,
            };
            let mut ready = match idle {
                Some(idle) => tokio::select! {
                    ready = idle.claim() => ready,
                    () = caller.closed() => return,
                },
                None => None,
            };
            loop {
                let preconnected = ready.is_some();
                let mut stream = match ready.take() {
                    Some(ready) => ready,
                    None => tokio::select! {
                        () = caller.closed() => return,
                        opened = open() => match opened {
                            Ok(stream) => stream,
                            Err(why) => {
                                state.tunnel_lost = !is_alive().await;
                                let _ = caller.send(Err(if state.tunnel_lost {
                                    Unread::Disconnected(why.to_string())
                                } else {
                                    why
                                }));
                                return;
                            }
                        },
                    },
                };
                let (result, end) = session(&mut stream, &mut caller, quick).await;
                // Request a FIN even on cancellation, malformed data or silence.
                // A local shutdown is not a stop ACK. Drop both halves before
                // probing or allowing another START, even if shutdown hangs.
                if end != End::Confirmed {
                    let _ = timeout(CLOSE, stream.shutdown()).await;
                }
                drop(stream);
                let live = end == End::Confirmed && result.is_ok() || is_alive().await;
                state.tunnel_lost = !live;
                let ended = end == End::Confirmed || end == End::HungUp && live;
                if preconnected && result.is_err() && live && ended && !caller.is_closed() {
                    // Only repeat a read, once. No input has been sent.
                    continue;
                }
                let result = match result {
                    Ok(mut tree) => {
                        tree.has_ended = ended;
                        Ok(tree)
                    }
                    // No tree can carry the warning. Fail this request closed,
                    // without disabling the next authorized reading.
                    Err(_) if !ended => Err(Unread::CleanupUnconfirmed),
                    Err(why) if !live => Err(Unread::Disconnected(why.to_string())),
                    Err(why) => Err(why),
                };
                if result.is_ok()
                    && ended
                    && !caller.is_closed()
                    && let Some(slot) = slot.upgrade()
                {
                    *slot.lock().await = Some(Standby::new(open()));
                }
                let _ = caller.send(result);
                return;
            }
        });
        Box::pin(async move {
            answer
                .await
                .unwrap_or_else(|_| Err(Unread::Disconnected("the reading was given up".into())))
        })
    }
}

#[cfg(test)]
pub(super) fn begin<S>(
    open: impl Future<Output = Result<S, Unread>> + Send + 'static,
    is_alive: impl Future<Output = bool> + Send + 'static,
    turns: Turns,
    quick: bool,
) -> TreeReading
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let open = std::sync::Mutex::new(Some(open));
    let live = std::sync::Mutex::new(Some(is_alive));
    Service::default().request(
        move || open.lock().unwrap().take().unwrap(),
        move || live.lock().unwrap().take().unwrap(),
        turns,
        quick,
    )
}

#[cfg(test)]
mod tests;
