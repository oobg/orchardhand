//! Hands requests to the iPhone one at a time, on a thread of its own.
//!
//! An agent that disconnects drops its HTTP request at any moment. Work that
//! already started must not be dropped with it, or a key could stay pressed. Only
//! the owner, by pausing or disconnecting, stops started work.

use std::{cell::Cell, sync::Arc, time::Duration};

use tokio::{
    sync::{mpsc, oneshot},
    time::{sleep, timeout},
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
    /// Its name in the activity log.
    fn name(&self) -> &'static str {
        match self {
            Self::Status => "iphone_status",
            Self::Screenshot => "iphone_screenshot",
            Self::Read => "iphone_screen_text",
            Self::Tap(_) => "iphone_tap",
            Self::Open(_) => "iphone_open_app",
            Self::Lock => "iphone_lock",
            Self::Type(_) => "iphone_enter_text",
        }
    }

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
                        let result = carry_out(&phone, &*access, patience, &job).await;
                        access.record(&job.caller, job.order.name(), result_name(&job, &result));
                        if let Some(result) = result {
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

fn result_name(job: &Job, result: &Option<Result<Answer>>) -> &'static str {
    match (result, job.order.need()) {
        (Some(Ok(_)), Need::Look) => "ok",
        (Some(Ok(_)), Need::Act) => "sent",
        (Some(Err(Error::Uncertain(_))), _) => "unknown",
        (_, Need::Look) => "failed",
        (_, Need::Act) => "not_sent",
    }
}

/// How often a running request looks whether it may still run.
const WATCH: Duration = Duration::from_millis(100);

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
    // Whether the iPhone may have received something.
    let given = Cell::new(false);
    let interrupted = |why: &str| {
        if given.get() {
            order.lost(why)
        } else {
            Error::Invalid(why.into())
        }
    };
    let work = async {
        if reply.is_closed() {
            return None;
        }
        let mut phone = match timeout(patience.connect, phone.reach()).await {
            Ok(Ok(phone)) => phone,
            Ok(Err(e)) => return Some(Err(e)),
            Err(_) => return Some(Err(Error::Connect("timed out".into()))),
        };
        let work = async {
            check_apps(&mut phone, access, order).await?;
            // Connecting can take a while.
            if reply.is_closed() {
                return Ok(None);
            }
            permitted()?;
            given.set(true);
            let answer = give(&mut phone, order).await?;
            if order.need() == Need::Look {
                // Another app could have come to the front before the picture.
                check_apps(&mut phone, access, order).await?;
            }
            Ok(Some(answer))
        };
        timeout(patience.order, work)
            .await
            .unwrap_or_else(|_| Err(interrupted("the iPhone did not answer in time")))
            .transpose()
    };
    let refused = async {
        loop {
            if let Err(e) = permitted() {
                break e;
            }
            sleep(WATCH).await;
        }
    };
    tokio::select! {
        biased;
        e = refused => Some(Err(interrupted(&e.to_string()))),
        result = work => result,
    }
}

/// Refuses while a protected app is, or could be, on the screen.
async fn check_apps(phone: &mut impl Phone, access: &dyn Access, order: &Order) -> Result<()> {
    if *order == Order::Status {
        return Ok(()); // says nothing about the screen
    }
    let front = phone.front_app().await.map_err(|_| {
        Error::Invalid(
            "blocked: ohand cannot tell which app is in front, and it could be one that the user \
             protects"
                .into(),
        )
    })?;
    let opened = match order {
        Order::Open(bundle_id) => Some(bundle_id.as_str()),
        _ => None,
    };
    for app in [Some(front.as_str()), opened].into_iter().flatten() {
        if access.is_protected(app).map_err(Error::Invalid)? {
            return Err(Error::Invalid(
                "blocked: the user protects this app. Ask the user to do this step".into(),
            ));
        }
    }
    Ok(())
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
