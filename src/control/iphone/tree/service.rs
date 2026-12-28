//! One idle service per tunnel. Only a caller that has permission to read can
//! send "on". Once "off" is confirmed, listen for closure or late data, and
//! replace the socket in the background at most once. Never queue a screen.

use super::*;
use idevice::tcp::handle::AdapterHandle;
use tokio::{io::AsyncReadExt, task::JoinSet};

const IDLE: Duration = Duration::from_secs(30);

pub struct Service<S = super::super::Socket>(Arc<Mutex<Option<Standby<S>>>>);

impl<S> Default for Service<S> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

struct Standby<S> {
    take: oneshot::Sender<()>,
    // Dropping the service also cancels a pending connect.
    task: JoinSet<Option<(S, u32)>>,
}

impl<S: AsyncRead + Unpin + Send + 'static> Standby<S> {
    fn new(
        stopped: Option<(S, u32)>,
        open: impl Future<Output = Result<S, Unread>> + Send + 'static,
    ) -> Self {
        let (take, mut wanted) = oneshot::channel();
        let mut task = JoinSet::new();
        task.spawn(async move {
            let until = Instant::now() + IDLE;
            let mut byte = [0];
            if let Some((mut stream, last)) = stopped {
                tokio::select! {
                    biased;
                    // Any byte after a stop might be part of an old tree.
                    _ = stream.read(&mut byte) => {}
                    _ = tokio::time::sleep_until(until) => return None,
                    request = &mut wanted => return request.ok().map(|()| (stream, last)),
                }
            }
            let mut stream = timeout_at(until, open).await.ok()?.ok()?;
            tokio::select! {
                biased;
                _ = stream.read(&mut byte) => None,
                _ = tokio::time::sleep_until(until) => None,
                request = wanted => request.ok().map(|()| (stream, LAST_CALL)),
            }
        });
        Self { take, task }
    }

    async fn claim(mut self) -> Option<(S, u32)> {
        self.take.send(()).ok()?;
        self.task.join_next().await?.ok()?
    }
}

impl Service {
    pub fn read(
        &self,
        adapter: &AdapterHandle,
        port: u16,
        turns: &Turns,
        quick: bool,
    ) -> TreeReading {
        let opener = adapter.clone();
        let open = move || {
            let mut adapter = opener.clone();
            async move {
                match timeout(OPEN, adapter.connect(port)).await {
                    Ok(Ok(stream)) => Ok(Box::new(stream) as super::super::Socket),
                    Ok(Err(e)) => Err(Unread::BadData(format!("the service refused: {e}"))),
                    Err(_) => Err(Unread::NoData(OPEN)),
                }
            }
        };
        let adapter = adapter.clone();
        // Asking for a local port only fails when the whole tunnel is gone.
        let is_alive = move || {
            let adapter = adapter.clone();
            async move {
                let port = timeout(Duration::from_secs(1), adapter.bind_udp(0)).await;
                !matches!(port, Ok(Err(_)))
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
        let slot = Arc::downgrade(&self.0);
        let (mut caller, answer) = oneshot::channel();
        tokio::spawn(async move {
            let mut state = turns.0.lock().await;
            if caller.is_closed() || state.closed {
                return;
            }
            if state.left_running {
                let _ = caller.send(Err(Unread::CleanupUnconfirmed));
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
                let reused = ready.is_some();
                let (mut stream, last) = match ready.take() {
                    Some(ready) => ready,
                    None => tokio::select! {
                        () = caller.closed() => return,
                        opened = open() => match opened {
                            Ok(stream) => (stream, LAST_CALL),
                            Err(why) => {
                                let _ = caller.send(Err(if is_alive().await {
                                    why
                                } else {
                                    Unread::Disconnected(why.to_string())
                                }));
                                return;
                            }
                        },
                    },
                };
                let (result, end, clean) = session(&mut stream, &mut caller, quick, last).await;
                // A complete reply already proves that the connection worked.
                let live = end != End::HungUp && result.is_ok() || is_alive().await;
                state.left_running = end == End::Unknown || end == End::HungUp && !live;
                if reused && result.is_err() && live && !state.left_running && !caller.is_closed() {
                    // Only repeat a read, once. No input has been sent.
                    continue;
                }
                let result = match result {
                    Ok(mut tree) => {
                        tree.has_ended = !state.left_running;
                        Ok(tree)
                    }
                    Err(why) if !live => Err(Unread::Disconnected(why.to_string())),
                    Err(why) => Err(why),
                };
                if result.is_ok()
                    && !state.left_running
                    && !caller.is_closed()
                    && let Some(slot) = slot.upgrade()
                {
                    let next = last
                        .checked_add(2)
                        .filter(|_| clean && end == End::Confirmed);
                    *slot.lock().await = Some(Standby::new(next.map(|id| (stream, id)), open()));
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
