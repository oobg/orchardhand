//! Hands requests to the iPhone one at a time, on a thread of its own.
//!
//! An agent that disconnects drops its HTTP request at any moment. Work that
//! already started must not be dropped with it, or a key could stay pressed.

use std::{sync::Arc, time::Duration};

use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use super::access::{Access, Caller, Need};
use crate::phone::{Error, Node, Phone, Point, Reach, Result};

const QUEUE: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub enum Order {
    Status,
    Screenshot,
    Read,
    Tap(Point),
    Open(String),
    Lock,
    Type(String),
}

impl Order {
    fn need(&self) -> Need {
        match self {
            Self::Status | Self::Screenshot | Self::Read => Need::Look,
            Self::Tap(_) | Self::Open(_) | Self::Lock | Self::Type(_) => Need::Act,
        }
    }

    /// The error when nobody knows how this ended.
    fn lost(&self, why: &str) -> Error {
        match self.need() {
            Need::Look => Error::Device(why.into()),
            Need::Act => Error::Uncertain(why.into()),
        }
    }
}

#[derive(Debug)]
pub enum Answer {
    Done,
    Status(String),
    Png(Vec<u8>),
    Nodes(Vec<Node>),
}

/// How long to wait for the iPhone.
#[derive(Clone, Copy)]
pub struct Patience {
    /// Includes downloading and mounting the developer disk image.
    pub connect: Duration,
    pub order: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(120),
            order: Duration::from_secs(60),
        }
    }
}

struct Job {
    caller: Caller,
    order: Order,
    reply: oneshot::Sender<Result<Answer>>,
}

#[derive(Clone)]
pub struct Desk {
    jobs: mpsc::Sender<Job>,
    stopped: CancellationToken,
}

impl Desk {
    pub fn open<R>(phone: R, access: Arc<dyn Access>, patience: Patience) -> std::io::Result<Self>
    where
        R: Reach + Send + 'static,
    {
        let (jobs, mut queue) = mpsc::channel::<Job>(QUEUE);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let stopped = CancellationToken::new();
        let guard = stopped.clone().drop_guard();
        std::thread::Builder::new()
            .name("iphone".into())
            .stack_size(crate::STACK_SIZE)
            .spawn(move || {
                let _guard = guard; // also reports a panic
                runtime.block_on(async {
                    while let Some(job) = queue.recv().await {
                        if let Some(result) = carry_out(&phone, &*access, patience, &job).await {
                            let _ = job.reply.send(result);
                        }
                    }
                });
            })?;
        Ok(Self { jobs, stopped })
    }

    /// Ends when no more requests can be handled.
    pub async fn stopped(&self) {
        self.stopped.cancelled().await;
    }

    pub async fn submit(&self, caller: Caller, order: Order) -> Result<Answer> {
        let (reply, answer) = oneshot::channel();
        let lost = order.lost("the server stopped while working on this");
        let job = Job {
            caller,
            order,
            reply,
        };
        self.jobs.try_send(job).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => {
                Error::Invalid("too many requests are waiting for the iPhone".into())
            }
            mpsc::error::TrySendError::Closed(_) => Error::Invalid("the server stopped".into()),
        })?;
        answer.await.unwrap_or(Err(lost))
    }
}

/// `None` when the agent left before the iPhone was used.
async fn carry_out<R: Reach>(
    phone: &R,
    access: &dyn Access,
    patience: Patience,
    Job {
        caller,
        order,
        reply,
    }: &Job,
) -> Option<Result<Answer>> {
    let permitted = || access.permit(caller, order.need()).map_err(Error::Invalid);
    if reply.is_closed() {
        return None;
    }
    if let Err(e) = permitted() {
        return Some(Err(e));
    }
    let mut phone = match timeout(patience.connect, phone.reach()).await {
        Ok(Ok(phone)) => phone,
        Ok(Err(e)) => return Some(Err(e)),
        Err(_) => return Some(Err(Error::Connect("timed out".into()))),
    };
    // Connecting can take a while.
    if reply.is_closed() {
        return None;
    }
    if let Err(e) = permitted() {
        return Some(Err(e));
    }
    Some(
        timeout(patience.order, give(&mut phone, order))
            .await
            .unwrap_or_else(|_| Err(order.lost("the iPhone did not answer in time"))),
    )
}

async fn give(phone: &mut impl Phone, order: &Order) -> Result<Answer> {
    match order {
        Order::Status => return phone.status().await.map(Answer::Status),
        Order::Screenshot => return phone.screenshot().await.map(Answer::Png),
        Order::Read => return phone.read().await.map(Answer::Nodes),
        Order::Tap(at) => phone.tap(*at).await?,
        Order::Open(bundle_id) => phone.open(bundle_id).await?,
        Order::Lock => phone.lock().await?,
        Order::Type(text) => phone.type_text(text).await?,
    }
    Ok(Answer::Done)
}
