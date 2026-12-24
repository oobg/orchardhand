//! Hands requests to the iPhone one at a time, on a thread of its own.
//!
//! An agent that disconnects drops its HTTP request at any moment. Work that
//! already started must not be dropped with it, or a key could stay pressed. Only
//! the owner, by pausing or disconnecting, stops started work.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use tokio::{
    sync::{mpsc, oneshot},
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use super::{
    access::{Access, Caller, Need},
    state::is_bundle_id,
};
use crate::phone::{Error, Node, Phone, Point, Reach, Result};

/// Requests that wait or run, of all agents and of one connection.
const QUEUE: usize = 32;
const QUEUE_OF_ONE: usize = 4;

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
    _place: Place,
}

/// How many requests each connection has here.
#[derive(Clone, Default)]
struct Places(Arc<Mutex<HashMap<String, usize>>>);

/// One of them, until it is dropped.
struct Place {
    connection: String,
    all: Places,
}

impl Places {
    fn counts(&self) -> MutexGuard<'_, HashMap<String, usize>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take(&self, connection: &str) -> Option<Place> {
        let mut counts = self.counts();
        let count = counts.entry(connection.to_owned()).or_default();
        if *count >= QUEUE_OF_ONE {
            return None;
        }
        *count += 1;
        Some(Place {
            connection: connection.to_owned(),
            all: self.clone(),
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut counts = self.all.counts();
        if let Some(count) = counts.get_mut(&self.connection) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.connection);
            }
        }
    }
}

#[derive(Clone)]
pub struct Desk {
    jobs: mpsc::Sender<Job>,
    places: Places,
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
        Ok(Self {
            jobs,
            places: Places::default(),
            stopped,
        })
    }

    /// Ends when no more requests can be handled.
    pub async fn stopped(&self) {
        self.stopped.cancelled().await;
    }

    pub async fn submit(&self, caller: Caller, order: Order) -> Result<Answer> {
        if let Order::Open(bundle_id) = &order
            && !is_bundle_id(bundle_id)
        {
            let why = "this is not a bundle ID, such as com.apple.calculator";
            return Err(Error::Invalid(why.into()));
        }
        let place = self.places.take(&caller.connection).ok_or_else(|| {
            let why = "too many of your requests are waiting. Send one after the other";
            Error::Invalid(why.into())
        })?;
        let (reply, answer) = oneshot::channel();
        let lost = order.lost("the server stopped while working on this");
        let job = Job {
            caller,
            order,
            reply,
            _place: place,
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
        ..
    }: &Job,
) -> Option<Result<Answer>> {
    let permitted = || access.permit(caller, order.need()).map_err(Error::Invalid);
    // The apps that this is about. The user can protect one at any time.
    let apps = RefCell::new(Vec::new());
    let unprotected = || check_protected(access, &apps.borrow());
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
            *apps.borrow_mut() = find_apps(&mut phone, order).await?;
            unprotected()?;
            // Connecting can take a while.
            if reply.is_closed() {
                return Ok(None);
            }
            permitted()?;
            given.set(true);
            let answer = give(&mut phone, order).await;
            if order.need() == Need::Look && *order != Order::Status {
                // Another app could have come to the front before the picture.
                check_protected(access, &find_apps(&mut phone, order).await?)?;
                // The reason could quote the screen.
                return answer
                    .map(Some)
                    .map_err(|_| Error::Device("it did not show its screen. Try again".into()));
            }
            answer.map(Some)
        };
        timeout(patience.order, work)
            .await
            .unwrap_or_else(|_| Err(interrupted("the iPhone did not answer in time")))
            .transpose()
    };
    let refused = async {
        loop {
            if let Err(e) = permitted().and_then(|()| unprotected()) {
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

/// The app in front and the one to open.
async fn find_apps(phone: &mut impl Phone, order: &Order) -> Result<Vec<String>> {
    if *order == Order::Status {
        return Ok(Vec::new()); // says nothing about the screen
    }
    let front = phone.front_app().await.map_err(|_| {
        Error::Invalid(
            "blocked: ohand cannot tell which app is in front, and it could be one that the user \
             protects"
                .into(),
        )
    })?;
    let mut apps = vec![front];
    if let Order::Open(bundle_id) = order {
        apps.push(bundle_id.clone());
    }
    Ok(apps)
}

fn check_protected(access: &dyn Access, apps: &[String]) -> Result<()> {
    for app in apps {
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
