//! Keeps one connection to the iPhone open between commands.
//!
//! The first command starts this program again in the background. That process
//! ends by itself when nobody has used it for a while, and nothing starts it
//! when the computer starts.
//!
//! Whoever holds the lock `phone.lock` may connect to the iPhone. `ohand serve`
//! can take it with [`claim`], so that the two never connect at the same time.

use std::{
    fs::{File, TryLockError},
    io,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex as StdMutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde_json::Value;
use tokio::{
    sync::{Mutex, MutexGuard, Notify, watch},
    task::JoinSet,
    time::{Instant, sleep, sleep_until, timeout, timeout_at},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    answer::{Answer, Ending, Request, Why},
    cause::{Cause, LastFailure},
    devices::Found,
    logins::screens,
    net::{self, Ask},
    reason::Code,
    rules::Rules,
    saved::{self, Address},
    screen_state::ScreenState,
    session::Session,
    steps::{Draft, Kept, Steps},
    switcher::Memory,
    times, versions,
    way::{self, Kind},
    wire::{self, Client, FromKeeper, Listener, Server, ToKeeper},
};
use crate::{
    control::{
        Connect, Control, Halt, Limits, Link, Services, event::Kind as Told, iphone::Tailscale,
    },
    ending::asked_to_end,
    hooks,
    notices::{self, Feed, HELD_UP},
    phone::{Error, Result},
    serve::{
        broken,
        desk::{self, Login, Logins},
        guiding::Guiding,
        handover,
        state::{SETTINGS, Store},
    },
    vault::{OnePassword, Vault},
};

/// Hidden from the help, because only `ohand` itself uses it.
pub const COMMAND: &str = "keep-connection";
const LOCK: &str = "phone.lock";
const LOG: &str = "keeper.log";

/// On cellular data iOS refuses new connections, so do not close one too soon.
pub const IDLE: Duration = Duration::from_secs(30 * 60);
/// The same without a connection. The next command then tries again at once.
const IDLE_OFFLINE: Duration = Duration::from_secs(60);
const STARTING: Duration = Duration::from_secs(10);
/// Longer than the background process takes to say that the iPhone is silent: the
/// wait for its turn, the question itself and the battery.
const DESCRIBING: Duration = Duration::from_secs(25);
/// From taking the lock to listening. The server does more in between.
const ANSWERING: Duration = Duration::from_secs(5);
const STOPPING: Duration = Duration::from_secs(15);
/// The same for whoever only looks. After it, the iPhone counts as in use.
const ENDING: Duration = Duration::from_secs(5);
/// How long the server lets a request of the background process run on.
const HANDING_OVER: Duration = Duration::from_secs(15);
/// From the end of the background process until the server listens.
const SERVER_STARTS: Duration = Duration::from_secs(5);
/// A request is there as soon as someone connects.
pub(crate) const HEARING: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(20);
/// How long somebody who stopped a request waits to hear whether it had begun.
const STOPPED: Duration = Duration::from_secs(1);
/// How often it looks whether it can end by now.
const LOOK_AGAIN: Duration = Duration::from_millis(500);
/// How often whoever follows the screen looks for a process with the connection.
const FOLLOW_AGAIN: Duration = Duration::from_millis(500);
/// After so long without an answer or a word, the way to the iPhone may be why.
const SLOW: Duration = Duration::from_secs(10);
/// How long a client may take to receive its answer. A picture is there at once.
pub(crate) const RECEIVING: Duration = Duration::from_secs(5);
/// The same when the process is told to end.
const LAST_ANSWERS: Duration = Duration::from_secs(1);
/// How long nothing begins after another version heard that it may end this process.
const ENDED_BY_OTHER: Duration = Duration::from_secs(1);
/// How long a request waits for the others before it says why.
pub(crate) const TELLS: Duration = Duration::from_secs(3);
/// And before it is given up, as in the server.
const PATIENCE: Duration = Duration::from_secs(60);
const GIVEN_UP: &str = "another command used the iPhone for more than 60 seconds, so this one was \
                        given up. Nothing was sent, and it is safe to try again";
/// How often it looks whether the owner took control.
const WATCH: Duration = Duration::from_millis(100);
/// How long everything may take to stop then. `ohand take` waits a little longer.
const LETTING_GO: Duration = Duration::from_secs(35);
/// How long turning the screen off waits for that, because it would be stopped too.
const BEFORE_LOCK: Duration = Duration::from_secs(5);

/// The right to connect to the iPhone, until this is dropped.
pub struct Claim(#[allow(dead_code)] Locked);

/// A file with a lock, until this is dropped.
struct Locked(File);

impl Drop for Locked {
    fn drop(&mut self) {
        // Closing the file is not enough: a program that this process starts at the same
        // moment has it open as well, until it runs.
        let _ = self.0.unlock();
    }
}

/// `None` while another process has it.
pub fn claim(dir: &Path) -> io::Result<Option<Claim>> {
    saved::secure(dir)?;
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(LOCK))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(Claim(Locked(file)))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// The same for a command that sends no input. `ohand take` does not wait for it.
pub struct Look {
    // Given back first, so that nobody else has the iPhone while this is locked.
    _looking: Locked,
    _claim: Claim,
}

pub fn claim_to_look(dir: &Path) -> io::Result<Option<Look>> {
    let Some(claim) = claim(dir)? else {
        return Ok(None);
    };
    let looking = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(handover::LOOKING_LOCK))?;
    // `ohand take` holds it for a moment when it looks.
    looking.lock()?;
    Ok(Some(Look {
        _looking: Locked(looking),
        _claim: claim,
    }))
}

// --- The process in the background ---

/// Runs until nobody has needed it for `idle`, or until it is told to stop.
pub async fn keep<C: Connect>(
    dir: &Path,
    address: Address,
    connect: C,
    idle: Duration,
) -> io::Result<()> {
    let Some(claim) = claim(dir)? else {
        return Err(io::Error::other(
            "another ohand uses the iPhone, for example `ohand serve`; stop that one first",
        ));
    };
    keep_claimed(claim, dir, address, connect, idle).await
}

/// The same for whoever has the right already.
pub async fn keep_claimed<C: Connect>(
    claim: Claim,
    dir: &Path,
    address: Address,
    connect: C,
    idle: Duration,
) -> io::Result<()> {
    keep_with_patience(claim, dir, address, connect, idle, PATIENCE).await
}

/// Only the tests call this by itself, so that they do not wait for a minute. No command
/// and no setting changes how long a request waits for the others.
#[doc(hidden)]
pub async fn keep_with_patience<C: Connect>(
    _claim: Claim,
    dir: &Path,
    address: Address,
    connect: C,
    idle: Duration,
    patience: Duration,
) -> io::Result<()> {
    keep_all(dir, address, connect, idle, Arc::new(OnePassword), patience).await
}

/// With passwords from there. Whoever calls this has the right to keep it.
#[cfg(test)]
pub(crate) async fn keep_with<C: Connect>(
    dir: &Path,
    address: Address,
    connect: C,
    idle: Duration,
    vault: Arc<dyn Vault>,
) -> io::Result<()> {
    keep_all(dir, address, connect, idle, vault, PATIENCE).await
}

/// Keep the session and its cleanup alive when one local connection fails.
async fn accepted<T>(client: io::Result<T>) -> Option<T> {
    match client {
        Ok(client) => Some(client),
        Err(e) => {
            complain!("warning: a command could not reach the background process: {e}");
            sleep(Duration::from_secs(1)).await;
            None
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_next_command_can_connect_after_a_listener_error() {
    let start = Instant::now();
    let mut clients = [Err(io::ErrorKind::ConnectionAborted.into()), Ok(42)].into_iter();
    let client = loop {
        if let Some(client) = accepted(clients.next().unwrap()).await {
            break client;
        }
    };
    assert_eq!(client, 42);
    assert!(start.elapsed() >= Duration::from_secs(1));
}

async fn keep_all<C: Connect>(
    dir: &Path,
    address: Address,
    connect: C,
    idle: Duration,
    vault: Arc<dyn Vault>,
    patience: Duration,
) -> io::Result<()> {
    let mut listener = Listener::open(dir)?;
    let rules = Rules::in_folder(dir.to_owned());
    let services = connect.services();
    let session = Session::start(connect, Limits::default(), rules.clone())
        .with_vault(vault)
        .with_zones(&address);
    // Apart from what stops an input. Ends when this returns.
    let stop = CancellationToken::new();
    let logins = Logins::default();
    let (feed, mut telling) =
        hooks::open_feed(dir, session.screen_memory(), logins.clone(), stop.clone());
    let _stopping = stop.drop_guard();
    let control = session.control();
    let link = move || control.link();
    telling.spawn(broken::follow_quietly(link, feed.clone()));
    let learning = times::follow(
        dir.to_owned(),
        address.clone(),
        session.observer(),
        session.control().events(),
    );
    let keeper = Arc::new(Keeper {
        address,
        control: session.control(),
        screen: session.screen_memory(),
        feed,
        last_used: StdMutex::new(Instant::now()),
        services,
        rules,
        steps: session.steps(),
        guiding: session.guiding(),
        session: Mutex::new(session),
        inputs: Mutex::new(()),
        logins,
        stopped_for: StdMutex::default(),
        holder: Uuid::new_v4(),
        watching: AtomicUsize::new(0),
        awaiting: AtomicUsize::new(0),
        noted: AtomicU32::new(0),
        relay_noted: AtomicBool::new(false),
        working: watch::Sender::new(0),
        patience,
        sending: watch::Sender::new(0),
        leaving: CancellationToken::new(),
        ending: CancellationToken::new(),
        stop: Notify::new(),
    });
    // Nothing has run yet.
    if let Ok((takes, _)) = keeper.rules.takes() {
        keeper.has_stopped(takes, true);
    }
    telling.spawn(learning);
    let mut follow_owner = Box::pin(keeper.follow_owner());
    let mut follow_link = std::pin::pin!(keeper.follow_link());
    let mut clients = JoinSet::new();
    let mut told_to_end = std::pin::pin!(asked_to_end());
    let mut handed_over = std::pin::pin!(keeper.handed_over());
    loop {
        // Without a client, nobody else holds the session.
        let limit = if keeper.is_offline() {
            idle.min(IDLE_OFFLINE)
        } else {
            idle
        };
        net::forget_old(dir);
        // Now and then, look whether the connection is still there.
        let now = Instant::now();
        let wake = (*keeper.last_used() + limit).min(now + IDLE_OFFLINE / 2);
        // A stream of state requests can win every race with the timer. Check the
        // deadline here, before another request can put the next look off.
        if wake <= now && keeper.is_idle(clients.len()) && !keeper.is_breaking() {
            break;
        }
        // Something else may still keep this process after the deadline.
        let wake = if wake > now { wake } else { now + LOOK_AGAIN };
        tokio::select! {
            client = listener.accept() => {
                let Some(client) = accepted(client).await else { continue };
                let keeper = keeper.clone();
                clients.spawn(async move { keeper.serve(client).await });
            }
            Some(_) = clients.join_next() => {
                // The next command connects at once, instead of waiting for the
                // next of ever rarer tries. Unless somebody still wants to hear whether the
                // connection is lost.
                let is_awaited = !clients.is_empty() && keeper.is_breaking();
                if keeper.is_idle(clients.len()) && keeper.is_offline() && !is_awaited {
                    break;
                }
            }
            () = sleep_until(wake) => {}
            () = keeper.stop.notified() => break,
            () = &mut handed_over => break,
            () = &mut told_to_end => break,
            () = &mut follow_owner => {}
            () = &mut follow_link => {}
        }
    }
    // Nobody runs it any more. If it was just letting go for the owner, it would keep its
    // place at the locks that everything below needs.
    drop(follow_owner);
    // Without a connection it ends as soon as the last command has left.
    keeper.note_failure();
    // Dropping a request stops its input and lets go of what is held down.
    keeper.ending.cancel();
    let _ = timeout(LAST_ANSWERS, keeper.until_sent()).await;
    clients.shutdown().await;
    let session = keeper.session.lock().await;
    // `ohand take` may be waiting, but not until the connection is closed.
    if let Some(takes) = keeper.unanswered_take() {
        let (released, _turn) = keeper.let_go(true).await;
        keeper.has_stopped(takes, released);
    }
    let released = session.close().await;
    handover::note_released(dir, keeper.holder, released);
    if let Some(takes) = keeper.unanswered_take() {
        keeper.has_stopped(takes, released);
    }
    Ok(())
}

struct Keeper {
    address: Address,
    control: Control,
    screen: Memory,
    /// Tells the hooks and whoever waits.
    feed: Feed,
    last_used: StdMutex<Instant>,
    /// For what the control module does not cover.
    services: Option<Services>,
    rules: Rules,
    session: Mutex<Session>,
    steps: Steps,
    guiding: Guiding,
    /// Held by a request that the owner can end by taking control. Turning the
    /// screen off is none.
    inputs: Mutex<()>,
    /// So that turning the screen off ends them.
    logins: Logins,
    /// The latest take after which everything stopped.
    stopped_for: StdMutex<Option<u64>>,
    /// For what its inputs may leave down.
    holder: Uuid,
    /// How many clients only listen. They do not keep the connection open.
    watching: AtomicUsize,
    /// How many of them wait for the loss of the connection.
    awaiting: AtomicUsize,
    /// The failure in a row that was remembered last.
    noted: AtomicU32,
    /// Shared by all the commands using this connection, even in different processes.
    relay_noted: AtomicBool,
    /// How many clients wait for the answer to a request.
    working: watch::Sender<usize>,
    /// How long a request waits for the others before it is given up.
    patience: Duration,
    /// How many of them have an answer that is on its way. Counts from before the next
    /// one has its turn.
    sending: watch::Sender<usize>,
    /// Cancelled when the server wants the iPhone. Then no request begins any more.
    leaving: CancellationToken,
    /// Cancelled when this process ends. It stops every request, but not the answers.
    ending: CancellationToken,
    stop: Notify,
}

/// All changes and the initial check are synchronized by the watch channel.
struct Active<'a>(&'a watch::Sender<usize>);

impl<'a> Active<'a> {
    fn begin(count: &'a watch::Sender<usize>) -> Self {
        count.send_modify(|n| *n += 1);
        Self(count)
    }
}
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}
async fn until_idle(count: &watch::Sender<usize>) {
    let _ = count.subscribe().wait_for(|n| *n == 0).await;
}

/// Counts while it is there.
struct Counted<'a>(&'a AtomicUsize);

impl<'a> Counted<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Keeper {
    fn is_offline(&self) -> bool {
        matches!(self.control.link(), Link::Down { .. })
    }

    /// The connection broke, and not everybody was told yet what became of it.
    fn is_breaking(&self) -> bool {
        let is_awaited = self.awaiting.load(Ordering::SeqCst) > 0;
        self.is_offline() && (self.feed.may_be_lost() || is_awaited && self.feed.is_gone())
    }

    /// When the last command came or left.
    fn last_used(&self) -> std::sync::MutexGuard<'_, Instant> {
        self.last_used
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn is_idle(&self, clients: usize) -> bool {
        clients <= self.watching.load(Ordering::SeqCst)
    }

    /// Ends when the server may have the iPhone: the request that ran has its answer.
    async fn handed_over(&self) {
        self.leaving.cancelled().await;
        until_idle(&self.working).await;
    }

    /// Until every answer has arrived.
    async fn until_sent(&self) {
        until_idle(&self.sending).await;
    }

    fn stopped_for(&self) -> Option<u64> {
        *self
            .stopped_for
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Answers `ohand take`, like the server does. `released`: nothing from this
    /// process is held down.
    fn has_stopped(&self, takes: u64, released: bool) {
        *self
            .stopped_for
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(takes);
        if takes == 0 {
            return;
        }
        let mut store = Store::unchecked(self.rules.folder());
        store.holder = self.holder;
        handover::answer(&store, takes, released);
    }

    fn unanswered_take(&self) -> Option<u64> {
        let (takes, _) = self.rules.takes().ok()?;
        (self.stopped_for() != Some(takes)).then_some(takes)
    }

    /// Stops everything when the owner takes control, and says so. Requests see the
    /// rules themselves, so nothing new begins meanwhile. Never ends.
    async fn follow_owner(&self) {
        let mut handed_over = false;
        loop {
            sleep(WATCH).await;
            // Without rules every request is refused. The count may start over then.
            let Ok((takes, taken)) = self.rules.takes() else {
                *self
                    .stopped_for
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = None;
                continue;
            };
            if self.stopped_for() != Some(takes) {
                self.guiding.end();
                let let_go = self.let_go(!handed_over);
                handed_over = true;
                match timeout(LETTING_GO, let_go).await {
                    Ok((released, _turn)) => self.has_stopped(takes, released),
                    Err(_) => self.has_stopped(takes, false),
                }
            }
            if !taken && std::mem::take(&mut handed_over) {
                self.control.hand_back();
                let rules = self.rules.permit();
                if rules.is_ok_and(|r| r.protects(SETTINGS) && r.may_open(SETTINGS)) {
                    self.guiding.given(takes, &self.control);
                }
            }
        }
    }

    /// Remembers why the iPhone could not be reached, for `ohand status`. Never ends.
    async fn follow_link(&self) {
        loop {
            self.note_failure();
            sleep(WATCH).await;
        }
    }

    fn note_failure(&self) {
        let (failures, error) = match self.control.link() {
            Link::Down {
                error, failures, ..
            } => (failures, error),
            _ => (0, String::new()),
        };
        // Zero is also what a connection says that was closed on purpose.
        if self.noted.swap(failures, Ordering::SeqCst) != failures
            && failures > 0
            && self.address.is_saved_in(self.rules.folder())
        {
            LastFailure::note(self.rules.folder(), Cause::of(&error));
        }
    }

    async fn owner_was_noticed(&self) {
        while let Ok((takes, _)) = self.rules.takes()
            && self.stopped_for() != Some(takes)
        {
            sleep(POLL).await;
        }
    }

    /// `false` when the iPhone did not confirm that nothing is held down. A request
    /// that waited could leave its mark before it is refused, so its turn comes only
    /// after the answer.
    async fn let_go(&self, is_new: bool) -> (bool, MutexGuard<'_, ()>) {
        if is_new {
            desk::hand_over(&self.control).await;
        }
        // A request that was allowed just before could still have sent an input.
        // It notices the owner by itself.
        let turn = self.inputs.lock().await;
        (desk::stop(&self.control).await, turn)
    }

    /// A client that leaves or stays silent only ends its own request.
    async fn serve(&self, mut client: Server) {
        let heard = timeout(HEARING, wire::request(&mut client)).await;
        let Ok(Ok(message)) = heard else {
            return;
        };
        let Some(message) = message else {
            return self.make_way(client).await;
        };
        // Nothing on the iPhone is used for that, so it may not keep the connection open.
        if matches!(
            message,
            ToKeeper::State { .. } | ToKeeper::RelayNotice { .. }
        ) {
            return self.answer(client, message).await;
        }
        if matches!(message, ToKeeper::Follow { .. } | ToKeeper::Await { .. }) {
            let _watching = Counted::new(&self.watching);
            return self.answer(client, message).await;
        }
        *self.last_used() = Instant::now();
        self.answer(client, message).await;
        *self.last_used() = Instant::now();
    }

    async fn answer(&self, mut client: Server, message: ToKeeper) {
        let reply = match message {
            ToKeeper::Stop => {
                let _ = wire::send(&mut client, &FromKeeper::Stopping, &[]).await;
                self.stop.notify_one();
                return;
            }
            ToKeeper::Describe => {
                let link = self.describe().await;
                FromKeeper::Described(link)
            }
            ToKeeper::Work { address, .. }
            | ToKeeper::Watch { address, .. }
            | ToKeeper::State { address, .. }
            | ToKeeper::Follow { address, .. }
            | ToKeeper::Moves { address, .. }
            | ToKeeper::Await { address, .. }
            | ToKeeper::Net { address, .. }
            | ToKeeper::Check { address, .. }
            | ToKeeper::RelayNotice { address, .. }
                if address != self.address =>
            {
                FromKeeper::OtherIphone
            }
            ToKeeper::Check { .. } => FromKeeper::Described(self.describe().await),
            ToKeeper::RelayNotice { .. } => {
                FromKeeper::RelayNotice(!self.relay_noted.swap(true, Ordering::Relaxed))
            }
            ToKeeper::State { .. } => FromKeeper::State(Box::new(self.screen.state(&self.rules))),
            ToKeeper::Follow { .. } => {
                return tell_states(&self.screen, &self.rules, &self.logins, client).await;
            }
            ToKeeper::Moves { .. } => return tell_moves(&self.screen, &self.logins, client).await,
            ToKeeper::Await { event, millis, .. } => {
                let is_for_the_loss = event == notices::Kind::Lost;
                let _awaiting = is_for_the_loss.then(|| Counted::new(&self.awaiting));
                return tell_event(&self.feed, &self.rules, event, millis, client).await;
            }
            ToKeeper::Work {
                request,
                asked,
                timing,
                ..
            } => {
                let _working = Active::begin(&self.working);
                let asked = Along {
                    since: asked,
                    timing,
                };
                return self.work(client, &request, asked).await;
            }
            ToKeeper::HandOver { .. } => {
                self.leaving.cancel();
                FromKeeper::HandingOver(None)
            }
            ToKeeper::Net { ask, asked, .. } => return self.net(client, &ask, asked).await,
            ToKeeper::Draft { name, .. } => match self.steps.draft(&name) {
                Ok(draft) => FromKeeper::Drafted(draft),
                Err(why) => FromKeeper::Refused(why),
            },
            ToKeeper::LeftOut { name, .. } => FromKeeper::LeftOut(self.steps.kept(&name)),
            // `Stop` ends everything here.
            ToKeeper::EndLogin => FromKeeper::LoginEnded(false),
            // Only means something after another message.
            ToKeeper::Enough => return,
            ToKeeper::Watch { .. } => {
                self.watching.fetch_add(1, Ordering::SeqCst);
                pass_on(&self.control, client).await;
                self.watching.fetch_sub(1, Ordering::SeqCst);
                return;
            }
        };
        let _ = wire::send(&mut client, &reply, &[]).await;
    }

    /// A command from another version ends this process next. So it hears that only
    /// after the request that is running has its answer, and none begins until it has
    /// done so.
    async fn make_way(&self, client: Server) {
        let (mut from, mut to) = tokio::io::split(client);
        let ready = async {
            let _turn = self.session.lock().await;
            self.until_sent().await;
            let _ = wire::send(&mut to, &FromKeeper::OtherVersion, &[]).await;
            sleep(ENDED_BY_OTHER).await;
        };
        tokio::select! {
            () = ready => {}
            // It left.
            _ = wire::request(&mut from) => {}
        }
    }

    async fn describe(&self) -> Found {
        // An input that is running would answer late, and only the link counts.
        let found = match self.session.try_lock() {
            Ok(session) => session.describe().await,
            Err(_) => Found::busy(),
        };
        found.through(self.address.proxy)
    }

    /// Does not wait for its turn, so that inputs work meanwhile.
    async fn net(&self, client: Server, ask: &Ask, asked: u64) {
        // Control that was taken since then, even if it was given back, ends it.
        let mut rules = self.rules.clone();
        rules.asked_at(asked);
        let (mut from, mut to) = tokio::io::split(client);
        let (say, mut said) = tokio::sync::mpsc::unbounded_channel();
        let tell = |message: &str| {
            let _ = say.send(message.to_owned());
        };
        // `Enough`, or the client is gone.
        let left = async {
            let _ = wire::request(&mut from).await;
        };
        let services = self.services.as_ref();
        let work = net::answer(
            ask,
            &rules,
            &self.control,
            services,
            &self.steps,
            tell,
            left,
        );
        let mut work = std::pin::pin!(work);
        let done = loop {
            tokio::select! {
                biased;
                Some(message) = said.recv() => {
                    // When the client is gone, the tab still has to be let go.
                    let _ = wire::send(&mut to, &FromKeeper::Say(message), &[]).await;
                }
                done = &mut work => break done,
            }
        };
        let (why, result) = match done {
            Ok(result) => (None, result),
            Err(why) => (Some(why), Vec::new()),
        };
        let _ = wire::send(&mut to, &FromKeeper::Net(why), &result).await;
    }

    async fn work(&self, client: Server, request: &Request, before: Along) {
        let (mut from, mut to) = tokio::io::split(client);
        let (say, mut said) = tokio::sync::mpsc::unbounded_channel();
        // Before waiting for the turn, so that going on again allows nothing that
        // came while the owner had control.
        let asked = match self.rules.arrive() {
            Ok(asked) => before.since.unwrap_or(asked),
            Err(_) if request.only_locks() => {
                let _ = timeout(BEFORE_LOCK, self.owner_was_noticed()).await;
                0
            }
            Err(why) => {
                self.control
                    .tell(Told::CommandRefused, Some(why.code.clone()));
                let answer = FromKeeper::Done(Box::new(Answer::refused(request, why)));
                let _ = wire::send(&mut to, &answer, &[]).await;
                return;
            }
        };
        let is_login = matches!(request, Request::Login { .. });
        if request.only_locks() {
            // No password goes out while the owner waits for the screen to turn off.
            self.logins.end();
        }
        let login = is_login.then(|| self.logins.comes());
        let ending = login.as_ref().map(Login::ends).unwrap_or_default();
        let mut turn = std::pin::pin!(async {
            let session = self.session.lock().await;
            let input = match request.only_locks() {
                true => None,
                false => Some(self.inputs.lock().await),
            };
            (session, input)
        });
        // One for the whole time, because half a message must not get lost.
        let mut leaves = Box::pin(wire::request(&mut from));
        let (came, mut is_told) = (Instant::now(), false);
        let (mut session, _input) = loop {
            tokio::select! {
              biased;
              () = self.leaving.cancelled() => {
                  let moved = FromKeeper::HandingOver(Some(asked));
                  let _ = wire::send(&mut to, &moved, &[]).await;
                  return;
              }
              message = &mut leaves => {
                  if matches!(message, Ok(Some(ToKeeper::Enough))) {
                      let answer = Answer::refused(request, before_its_turn());
                      let answer = FromKeeper::Done(Box::new(answer));
                      let _ = wire::send(&mut to, &answer, &[]).await;
                  }
                  return;
              }
              () = self.ending.cancelled() => return,
              turn = &mut turn => break turn,
              () = sleep_until(came + TELLS), if !is_told => {
                  is_told = true;
                  let waits = FromKeeper::Say(waits_for(&self.control.link()));
                  if wire::send(&mut to, &waits, &[]).await.is_err() {
                      return;
                  }
              }
              // Turning the screen off is never given up.
              () = sleep_until(came + self.patience), if !request.only_locks() => {
                  let answer = Answer::refused(request, Why::new(Code::Busy, GIVEN_UP));
                  let answer = FromKeeper::Done(Box::new(answer));
                  let _ = wire::send(&mut to, &answer, &[]).await;
                  return;
              }
            }
        };
        let work = async {
            // Also for the case that this process is killed meanwhile.
            let dir = self.rules.folder();
            let is_marked = request.is_input() && !handover::may_be_held(dir);
            if is_marked {
                handover::mark_held(dir, self.holder);
            }
            wire::send(&mut to, &FromKeeper::Started, &[]).await.ok()?;
            let tell = |message: &str| {
                let _ = say.send(message.to_owned());
            };
            let telling = Telling::begin(&self.control, request);
            session.stop_with(Halt::default(), ending.clone());
            session.time(before.timing);
            let _running = is_login.then(|| self.logins.begin(&self.screen));
            let mut working = std::pin::pin!(session.handle_asked(request, asked, &tell));
            let mut stopping = std::pin::pin!(async {
                ending.cancelled().await;
                desk::stop(&self.control).await
            });
            let mut is_stopped = false;
            loop {
                tokio::select! {
                    biased;
                    Some(message) = said.recv() => {
                        wire::send(&mut to, &FromKeeper::Say(message), &[]).await.ok()?;
                    }
                    _ = &mut stopping, if !is_stopped => is_stopped = true,
                    answer = &mut working => {
                        telling.end(&answer);
                        // Otherwise the next take or the end of this process tells.
                        let is_known = matches!(answer.outcome, Ending::Sent | Ending::NotSent);
                        if is_marked && (is_known || desk::stop(&self.control).await) {
                            handover::unmark_held(dir, self.holder);
                        }
                        return Some((answer, to, Active::begin(&self.sending)));
                    }
                }
            }
        };
        let finished = tokio::select! {
            finished = work => finished,
            // The client left, or the person stopped it.
            _ = &mut leaves => None,
            () = self.ending.cancelled() => None,
        };
        drop((leaves, login));
        if let Some((mut answer, mut to, _sending)) = finished {
            let attachment = answer.attachment();
            let done = FromKeeper::Done(Box::new(answer));
            let taken = async {
                wire::send(&mut to, &done, &attachment).await?;
                wire::until_left(&mut from).await
            };
            let _ = timeout(RECEIVING, taken).await;
        }
    }
}

/// Why a request has no turn yet, for a person who may only hear it. When the one before
/// it waits for the owner, that is what the owner has to know.
pub(crate) fn waits_for(link: &Link) -> String {
    match link {
        Link::Preparing(what) => format!("{what} This command waits for that too."),
        Link::Connecting | Link::Down { .. } => {
            "ohand is still connecting to the iPhone. This command waits for that.".into()
        }
        Link::Up | Link::Quiet => {
            "Another command or an agent is using the iPhone. This command waits for its turn."
                .into()
        }
    }
}

/// Tells when a command begins and how it ends.
struct Telling<'a> {
    control: &'a Control,
    is_input: bool,
    has_ended: bool,
}

impl<'a> Telling<'a> {
    fn begin(control: &'a Control, request: &Request) -> Self {
        let is_input = request.is_input();
        if is_input {
            control.tell(Told::CommandStarted, None);
        }
        Self {
            control,
            is_input,
            has_ended: false,
        }
    }

    fn end(mut self, answer: &Answer) {
        const REFUSED: &[Code] = &[
            Code::Protected,
            Code::TakenOver,
            Code::RulesUnreadable,
            Code::Locked,
            Code::AppHidden,
            Code::AppUnclear,
            Code::IosAsks,
            Code::AppSwitcher,
        ];
        self.has_ended = true;
        let code = answer.reason.as_ref().map(|why| why.code.clone());
        let is_refused = REFUSED.iter().any(|c| Some(c.as_str()) == code.as_deref());
        let kind = match answer.outcome {
            Ending::Failed | Ending::NotSent if is_refused => Told::CommandRefused,
            _ if !self.is_input => return,
            Ending::Ok | Ending::Sent => Told::CommandDone,
            Ending::Failed | Ending::NotSent => Told::CommandFailed,
            Ending::Partial => Told::CommandPartial,
            Ending::Unknown => Told::CommandUnclear,
        };
        self.control.tell_end(kind, code, answer.labs.clone());
    }
}

/// Whoever asked has left, which stops the command somewhere.
impl Drop for Telling<'_> {
    fn drop(&mut self) {
        if self.is_input && !self.has_ended {
            let code = Code::Stopped.as_str().to_owned();
            self.control.tell(Told::CommandUnclear, Some(code));
        }
    }
}

/// Tells a client about every input, until it leaves.
pub(crate) async fn pass_on(control: &Control, client: Server) {
    let (mut from, mut to) = tokio::io::split(client);
    let mut events = control.events();
    let telling = async {
        wire::send(&mut to, &FromKeeper::Started, &[]).await?;
        while let Some(event) = events.next().await {
            let event = FromKeeper::Event(serde_json::to_value(event)?);
            wire::send(&mut to, &event, &[]).await?;
        }
        io::Result::Ok(())
    };
    tokio::select! {
        _ = telling => {}
        _ = wire::request(&mut from) => {}
    }
}

/// Tells a client what is known about the screen, and again whenever that is something
/// else, until it leaves.
///
/// While a login runs, it tells nothing. Otherwise others could count what happens there.
pub(crate) async fn tell_states(screen: &Memory, rules: &Rules, logins: &Logins, client: Server) {
    let (mut from, mut to) = tokio::io::split(client);
    let telling = async {
        let mut state = screen.state(rules);
        loop {
            let message = FromKeeper::State(Box::new(state.clone()));
            wire::send(&mut to, &message, &[]).await?;
            state = loop {
                let other = screen.other_than(&state, rules).await;
                if !logins.is_running() {
                    break other;
                }
                logins.over().await;
            };
        }
        #[allow(unreachable_code)]
        io::Result::Ok(())
    };
    tokio::select! {
        _ = telling => {}
        _ = wire::request(&mut from) => {}
    }
}

/// Tells a client how its wait for an event ended, unless it leaves before.
pub(crate) async fn tell_event(
    feed: &Feed,
    rules: &Rules,
    event: notices::Kind,
    millis: u64,
    client: Server,
) {
    let (mut from, mut to) = tokio::io::split(client);
    let hides = |app: &str| screens::is_unnamed(rules, app);
    let waited = tokio::select! {
        waited = feed.wait_for(event, Duration::from_millis(millis), hides, || true) => waited,
        _ = wire::until_left(&mut from) => return,
    };
    // On Windows the last bytes may still be in the pipe when send returns. Keep the
    // answer until the reader leaves, just as for a command.
    let taken = async {
        wire::send(&mut to, &FromKeeper::Told(waited.into()), &[]).await?;
        wire::until_left(&mut from).await
    };
    let _ = timeout(RECEIVING, taken).await;
}

/// Tells a client whenever something on the screen moved, until it leaves. Everything from
/// while a login runs is told once, when it is over.
pub(crate) async fn tell_moves(screen: &Memory, logins: &Logins, client: Server) {
    let (mut from, mut to) = tokio::io::split(client);
    let telling = async {
        let mut since = Instant::now();
        loop {
            screen.moved(since).await;
            logins.over().await;
            since = Instant::now();
            wire::send(&mut to, &FromKeeper::Moved, &[]).await?;
        }
        #[allow(unreachable_code)]
        io::Result::Ok(())
    };
    tokio::select! {
        _ = telling => {}
        _ = wire::request(&mut from) => {}
    }
}

/// What the background process does with its input: the iPhone to connect to.
pub async fn run() -> Result<()> {
    let failed = |e: io::Error| Error::Invalid(e.to_string());
    let mut text = String::new();
    io::Read::read_to_string(&mut io::stdin(), &mut text).map_err(failed)?;
    let address: Address = serde_json::from_str(&text)
        .map_err(|_| Error::Invalid("this command is only for ohand itself".into()))?;
    let mut phone = Tailscale::new(address.host, address.pairing_file.clone()).port(address.port);
    if let Some(proxy) = address.proxy {
        phone = phone.proxy(proxy);
    }
    let dir = saved::folder()?;
    // Nobody hears this process. The next command at a terminal says it.
    versions::follow(&dir, |_| {});
    keep(&dir, address, phone, IDLE).await.map_err(failed)
}

// --- The commands ---

/// How often a command looks for the background process or starts one.
const TRIES: usize = 4;

/// Why the background process did not begin a request.
enum Gone {
    /// It is from another version.
    Other,
    /// It ended, or was about to.
    Lost,
}

/// Until another try makes sense. Ends a process of another version. The connection to
/// it has to stay open until then, so that it begins nothing meanwhile.
async fn before_next_try(dir: &Path, gone: Gone) -> Result<()> {
    match gone {
        // Never ended here, because the next one may have started already.
        Gone::Lost => until_it_ended(dir).await,
        Gone::Other => {
            stop(dir).await?;
        }
    }
    Ok(())
}

/// Another command may have started a new process already, and that one has to go on.
async fn until_it_ended(dir: &Path) {
    let until = Instant::now() + STOPPING;
    while Instant::now() < until
        && !matches!(claim(dir), Ok(Some(_)))
        && wire::connect(dir).await.is_err()
    {
        sleep(POLL).await;
    }
}

/// What a command says along with its request.
#[derive(Clone, Copy, Default)]
pub struct Along {
    /// What [`Rules::arrive`] said when the command began that it belongs to.
    pub since: Option<u64>,
    /// Came with `--timing`.
    pub timing: bool,
}

/// Passes a request on, and starts the background process if there is none. `began`
/// hears when the request has its turn. If the answer takes long and the iPhone is
/// behind a relay, `say` hears that once per session.
pub async fn ask(
    dir: &Path,
    address: &Address,
    request: &Request,
    say: &(dyn Fn(&str) + Sync),
    began: &(dyn Fn() + Sync),
) -> Result<Answer> {
    let stop = CancellationToken::new();
    ask_until(&stop, dir, address, request, Along::default(), say, began).await
}

/// Leave standard error to the ready signal. Without a listener for progress, do
/// not look up the route or claim the session's relay tip.
pub(super) async fn ask_quietly(
    dir: &Path,
    address: &Address,
    request: &Request,
    since: Option<u64>,
) -> Result<Answer> {
    let stop = CancellationToken::new();
    let asked = Along {
        since,
        ..Along::default()
    };
    pass(&stop, dir, address, request, asked, &|_| {}, &|| {}).await
}

/// The same, until the person stops it with `stop`. Then the answer says that nothing was
/// sent only if the background process says that the request had not begun.
pub async fn ask_until(
    stop: &CancellationToken,
    dir: &Path,
    address: &Address,
    request: &Request,
    asked: Along,
    say: &(dyn Fn(&str) + Sync),
    began: &(dyn Fn() + Sync),
) -> Result<Answer> {
    let asked = ask_and_wait(stop, dir, address, request, asked, say, began);
    let given_up = async {
        stop.cancelled().await;
        sleep(STOPPED).await;
    };
    tokio::select! {
        biased;
        answer = asked => answer,
        () = given_up => Ok(stopped(request)),
    }
}

fn before_its_turn() -> Why {
    Why::new(Code::Stopped, "you stopped it before it began")
}

fn stopped(request: &Request) -> Answer {
    interrupted(request, Why::new(Code::Stopped, "you stopped it"))
}

async fn ask_and_wait(
    stop: &CancellationToken,
    dir: &Path,
    address: &Address,
    request: &Request,
    asked: Along,
    say: &(dyn Fn(&str) + Sync),
    began: &(dyn Fn() + Sync),
) -> Result<Answer> {
    // Since when nobody said anything. None before its turn, and while the owner has to
    // unlock the iPhone.
    let quiet = StdMutex::new(None);
    let has_begun = AtomicBool::new(false);
    let set = |since| *quiet.lock().unwrap_or_else(PoisonError::into_inner) = since;
    let hears = |message: &str| {
        let is_ours = has_begun.load(Ordering::Relaxed) && Cause::of(message) != Cause::Locked;
        set(is_ours.then(Instant::now));
        say(message);
    };
    let begins = || {
        has_begun.store(true, Ordering::Relaxed);
        set(Some(Instant::now()));
        began();
    };
    let slow = async {
        let quiet_since = || *quiet.lock().unwrap_or_else(PoisonError::into_inner);
        let since = loop {
            let since = quiet_since();
            match since.map(|since| since + SLOW) {
                Some(until) if until <= Instant::now() => break since,
                Some(until) => sleep_until(until).await,
                None => sleep(WATCH).await,
            }
        };
        // The iPhone may have asked to be unlocked while Tailscale was answering.
        if address.proxy.is_none()
            && way::find(address.host).await.kind == Some(Kind::Relay)
            && quiet_since() == since
        {
            let notice = ToKeeper::RelayNotice {
                version: wire::VERSION.into(),
                address: address.clone(),
            };
            if let Ok(Some(FromKeeper::RelayNotice(true))) = recall(dir, &notice).await {
                say(way::THROUGH_RELAY);
            }
        }
        std::future::pending::<()>().await
    };
    tokio::select! {
        biased;
        answer = pass(stop, dir, address, request, asked, &hears, &begins) => answer,
        () = slow => unreachable!("never ends"),
    }
}

async fn pass(
    stop: &CancellationToken,
    dir: &Path,
    address: &Address,
    request: &Request,
    Along { since, timing }: Along,
    say: &(dyn Fn(&str) + Sync),
    began: &(dyn Fn() + Sync),
) -> Result<Answer> {
    let message = |asked| ToKeeper::Work {
        version: wire::VERSION.into(),
        address: address.clone(),
        request: request.clone(),
        asked,
        timing,
    };
    // Whoever answers may only be there after the owner took control and returned it.
    let mut asked = match Rules::in_folder(dir.to_owned()).arrive() {
        Ok(asked) => since.or(Some(asked)),
        Err(_) if request.only_locks() => None,
        Err(why) => return Ok(Answer::refused(request, why)),
    };
    let (mut is_told, mut server) = (false, None);
    let mut tries = 0;
    while tries < TRIES {
        let mut keeper = match server.take() {
            Some(server) => server,
            None => reach(dir, address).await?,
        };
        if stop.is_cancelled() {
            break;
        }
        let heard = converse(stop, &mut keeper, &message(asked), request, say, began).await?;
        match heard {
            Heard::Answer(answer) => return Ok(*answer),
            // One agreement covers one request, even if the process never
            // acknowledged it or was handing the connection to another one.
            Heard::HandingOver(_) | Heard::Nothing(_) if matches!(request, Request::TrySeven) => {
                let why = Why::new(Code::Stopped, "the check ended without an answer");
                return Ok(interrupted(request, why));
            }
            // It must not begin at the next one.
            Heard::HandingOver(_) if stop.is_cancelled() => {
                return Ok(Answer::refused(request, before_its_turn()));
            }
            Heard::Nothing(_) if stop.is_cancelled() => break,
            Heard::HandingOver(before) => {
                if !std::mem::replace(&mut is_told, true) {
                    say("`ohand serve` is starting. This waits for it.");
                }
                asked = asked.or(before);
                drop(keeper);
                server = the_next(dir).await;
                // Only as long as the process that leaves is still there.
                tries += usize::from(server.is_none());
            }
            Heard::Nothing(gone) => {
                before_next_try(dir, gone).await?;
                tries += 1;
            }
        }
    }
    match stop.is_cancelled() {
        true => Ok(stopped(request)),
        false => Err(keeps_ending()),
    }
}

/// Whoever answers next, while the server takes over. `None` when nobody does, and then
/// the server has not started after all.
async fn the_next(dir: &Path) -> Option<Client> {
    let until = Instant::now() + SERVER_STARTS;
    while Instant::now() < until {
        sleep(WATCH).await;
        if let Ok(next) = wire::connect(dir).await {
            return Some(next);
        }
    }
    None
}

/// What became of a request.
enum Heard {
    Answer(Box<Answer>),
    /// Nothing was begun. See [`FromKeeper::HandingOver`].
    HandingOver(Option<u64>),
    /// Nothing was begun, and another try is safe.
    Nothing(Gone),
}

/// Hands every event to `each`, until the connection is closed or `each` fails.
pub async fn watch(
    dir: &Path,
    address: &Address,
    mut each: impl FnMut(&Value) -> Result<()>,
) -> Result<()> {
    let message = ToKeeper::Watch {
        version: wire::VERSION.into(),
        address: address.clone(),
    };
    for _ in 0..TRIES {
        let mut keeper = reach(dir, address).await?;
        let mut started = false;
        let mut gone = Gone::Lost;
        if wire::send(&mut keeper, &message, &[]).await.is_ok() {
            loop {
                match wire::receive(&mut keeper).await {
                    Ok((FromKeeper::Started, _)) => started = true,
                    Ok((FromKeeper::Event(event), _)) => each(&event)?,
                    Ok((FromKeeper::OtherIphone, _)) => return Err(other_iphone()),
                    Ok((FromKeeper::Refused(why), _)) => return Err(Error::Invalid(why)),
                    _ if started => return Ok(()),
                    Ok(_) => {
                        gone = Gone::Other;
                        break;
                    }
                    Err(_) => break,
                }
            }
        }
        before_next_try(dir, gone).await?;
    }
    Err(keeps_ending())
}

/// The result of `ask`, or why there is none. Ctrl-C ends it early and still waits
/// for the result, and a second one does not.
pub async fn net(
    dir: &Path,
    address: &Address,
    ask: &Ask,
) -> Result<std::result::Result<Vec<u8>, Why>> {
    // Keep the same owner generation through retries and delivery to the CLI.
    let mut rules = Rules::in_folder(dir.to_owned());
    let asked = match rules.arrive() {
        Ok(asked) => asked,
        Err(why) => return Ok(Err(why)),
    };
    rules.asked_at(asked);
    let message = ToKeeper::Net {
        version: wire::VERSION.into(),
        address: address.clone(),
        ask: ask.clone(),
        asked,
    };
    for _ in 0..TRIES {
        if let Err(why) = net::allowed(&rules) {
            return Ok(Err(why));
        }
        let (mut from, mut to) = tokio::io::split(reach(dir, address).await?);
        if let Err(why) = net::allowed(&rules) {
            return Ok(Err(why));
        }
        let sent = wire::send(&mut to, &message, &[]).await;
        let started = AtomicBool::new(false);
        let mut reading = std::pin::pin!(async {
            sent?;
            loop {
                let (message, result) = wire::receive(&mut from).await?;
                started.store(true, Ordering::Relaxed);
                match message {
                    FromKeeper::Say(message) => eprintln!("{message}"),
                    message => return io::Result::Ok((message, result)),
                }
            }
        });
        let done = tokio::select! {
            done = &mut reading => done,
            _ = tokio::signal::ctrl_c() => {
                let _ = wire::send(&mut to, &ToKeeper::Enough, &[]).await;
                tokio::select! {
                    done = timeout(STARTING, &mut reading) => done.map_err(|_| net::stopped())?,
                    _ = tokio::signal::ctrl_c() => return Err(net::stopped()),
                }
            }
        };
        let gone = match done {
            Ok((FromKeeper::Net(None), result)) => return Ok(net::allowed(&rules).map(|_| result)),
            Ok((FromKeeper::Net(Some(why)), _)) => return Ok(Err(why)),
            Ok((FromKeeper::OtherIphone, _)) => return Err(other_iphone()),
            Ok((FromKeeper::Refused(why), _)) => return Err(Error::Invalid(why)),
            Ok(_) => Gone::Other,
            Err(_) if !started.load(Ordering::Relaxed) => Gone::Lost,
            Err(_) => {
                let why = "the background process ended meanwhile";
                return Ok(Err(Why::new(Code::Stopped, why)));
            }
        };
        if let Err(why) = net::allowed(&rules) {
            return Ok(Err(why));
        }
        before_next_try(dir, gone).await?;
    }
    Err(keeps_ending())
}

fn other_iphone() -> Error {
    Error::Invalid(
        "ohand keeps a connection to another iPhone, or through another proxy. Run `ohand stop` \
         first"
            .into(),
    )
}

fn keeps_ending() -> Error {
    Error::Connect("the background process keeps ending. Run `ohand stop`, then try again".into())
}

async fn converse(
    stop: &CancellationToken,
    keeper: &mut Client,
    message: &ToKeeper,
    request: &Request,
    say: &(dyn Fn(&str) + Sync),
    began: &(dyn Fn() + Sync),
) -> Result<Heard> {
    let (mut from, mut to) = tokio::io::split(keeper);
    if wire::send(&mut to, message, &[]).await.is_err() {
        return Ok(Heard::Nothing(Gone::Lost));
    }
    let (mut started, mut is_told) = (false, false);
    loop {
        let mut heard = std::pin::pin!(wire::receive(&mut from));
        let heard = loop {
            tokio::select! {
                biased;
                heard = &mut heard => break heard,
                () = stop.cancelled(), if !is_told => {
                    let _ = wire::send(&mut to, &ToKeeper::Enough, &[]).await;
                    is_told = true;
                }
            }
        };
        match heard {
            Ok((FromKeeper::Started, _)) => {
                started = true;
                began();
            }
            Ok((FromKeeper::Say(message), _)) => say(&message),
            Ok((FromKeeper::Done(mut answer), attachment)) => {
                if matches!(request, Request::Read { .. } | Request::Check { .. }) {
                    answer.text = String::from_utf8(attachment).ok();
                } else if !attachment.is_empty() {
                    answer.png = Some(attachment);
                }
                return Ok(Heard::Answer(answer));
            }
            Ok((FromKeeper::HandingOver(asked), _)) => return Ok(Heard::HandingOver(asked)),
            Ok((FromKeeper::OtherIphone, _)) => return Err(other_iphone()),
            Ok((FromKeeper::Refused(why), _)) => return Err(Error::Invalid(why)),
            Ok(_) => return Ok(Heard::Nothing(Gone::Other)),
            Err(_) if !started => return Ok(Heard::Nothing(Gone::Lost)),
            Err(_) => {
                let why = Why::new(Code::Stopped, "the background process ended meanwhile");
                return Ok(Heard::Answer(interrupted(request, why).into()));
            }
        }
    }
}

/// The answer when nobody can say any more how far a request came.
pub fn interrupted(request: &Request, why: Why) -> Answer {
    let ending = if request.is_input() {
        Ending::Unknown
    } else {
        Ending::Failed
    };
    Answer::new(ending, Some(why))
}

/// What the background process says about its iPhone. `None` when there is no
/// such process.
pub async fn describe(dir: &Path) -> Option<Found> {
    let mut until = Instant::now() + DESCRIBING;
    let mut is_ending = false;
    while Instant::now() < until {
        if let Ok(mut keeper) = wire::connect(dir).await {
            let asked = async {
                wire::send(&mut keeper, &ToKeeper::Describe, &[]).await?;
                wire::receive(&mut keeper).await
            };
            match timeout_at(until, asked).await {
                Ok(Ok((FromKeeper::Described(found), _))) => return Some(found),
                // The command before this one was its last. Another one may start next.
                Ok(Err(_)) if !is_ending => {
                    is_ending = true;
                    until = until.min(Instant::now() + ENDING);
                }
                Ok(Err(_)) => {}
                _ => break,
            }
        } else if !is_ending || matches!(claim(dir), Ok(Some(_))) {
            return None;
        }
        sleep(POLL).await;
    }
    Some(Found::busy())
}

/// The same, but only for this iPhone through this proxy. `None` also after a
/// process of another version, which this ends.
pub async fn check(dir: &Path, address: &Address) -> Result<Option<Found>> {
    let Ok(mut keeper) = wire::connect(dir).await else {
        return Ok(None);
    };
    let message = ToKeeper::Check {
        version: wire::VERSION.into(),
        address: address.clone(),
    };
    let asked = async {
        wire::send(&mut keeper, &message, &[]).await?;
        wire::receive(&mut keeper).await
    };
    match timeout(DESCRIBING, asked).await {
        Ok(Ok((FromKeeper::Described(found), _))) => Ok(Some(found)),
        Ok(Ok((FromKeeper::OtherIphone, _))) => Err(other_iphone()),
        Ok(Ok((FromKeeper::Refused(why), _))) => Err(Error::Invalid(why)),
        Err(_) => Ok(Some(Found::busy())),
        Ok(Err(_)) => {
            until_it_ended(dir).await;
            Ok(None)
        }
        Ok(Ok(_)) => {
            stop(dir).await?;
            Ok(None)
        }
    }
}

/// What the process that has the connection last knew about the screen. Starts none, and
/// then nothing is known.
pub async fn state(dir: &Path, address: &Address) -> Result<ScreenState> {
    let message = ToKeeper::State {
        version: wire::VERSION.into(),
        address: address.clone(),
    };
    match recall(dir, &message).await? {
        Some(FromKeeper::State(state)) => Ok(*state),
        Some(FromKeeper::OtherIphone) => Err(other_iphone()),
        // None runs, it is ending, or it is another version, which the next command replaces.
        _ => Ok(ScreenState::nothing(
            Rules::in_folder(dir.to_owned()).permit().err(),
        )),
    }
}

fn other_version() -> Error {
    let why = "another version of ohand has the connection. Run `ohand stop` first";
    Error::Invalid(why.into())
}

/// Hands `each` what is known about the screen, and again whenever that is something else.
/// Like [`state`], it starts nothing, and waits until something else does.
pub async fn follow_state(
    dir: &Path,
    address: &Address,
    mut each: impl FnMut(&ScreenState) -> Result<()>,
) -> Result<()> {
    let message = ToKeeper::Follow {
        version: wire::VERSION.into(),
        address: address.clone(),
    };
    let rules = Rules::in_folder(dir.to_owned());
    let mut last = None;
    let mut tell = |state: ScreenState| {
        if last.as_ref().is_some_and(|last| state.is_like(last)) {
            return Ok(());
        }
        each(&state)?;
        last = Some(state);
        Ok(())
    };
    loop {
        if let Ok(mut keeper) = wire::connect(dir).await
            && wire::send(&mut keeper, &message, &[]).await.is_ok()
        {
            loop {
                match wire::receive(&mut keeper).await {
                    Ok((FromKeeper::State(state), _)) => tell(*state)?,
                    Ok((FromKeeper::OtherIphone, _)) => return Err(other_iphone()),
                    Ok((FromKeeper::Refused(why), _)) => return Err(Error::Invalid(why)),
                    // Asking it again and again would hold up its other commands.
                    Ok((FromKeeper::OtherVersion, _)) => {
                        return Err(other_version());
                    }
                    _ => break,
                }
            }
        }
        tell(ScreenState::nothing(rules.permit().err()))?;
        sleep(FOLLOW_AGAIN).await;
    }
}

/// Waits for an event that only the process with the connection knows. It starts no such
/// process. While there is none, nobody can tell.
pub async fn wait_for_event(
    dir: &Path,
    address: &Address,
    event: notices::Kind,
    at_most: Duration,
) -> Result<notices::Told> {
    let until = Instant::now() + at_most;
    let mut has_gap = false;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let message = ToKeeper::Await {
            version: wire::VERSION.into(),
            address: address.clone(),
            event,
            millis: left.as_millis().try_into().unwrap_or(u64::MAX),
        };
        if let Ok(mut keeper) = wire::connect(dir).await
            && wire::send(&mut keeper, &message, &[]).await.is_ok()
        {
            match wire::receive(&mut keeper).await {
                Ok((FromKeeper::Told(told), _)) => match told.outcome {
                    notices::Outcome::Came | notices::Outcome::Already => return Ok(told),
                    notices::Outcome::TimedOut if !has_gap => return Ok(told),
                    notices::Outcome::Unknown if Instant::now() >= until => return Ok(told),
                    // That can stay so for long, and somebody has to do something.
                    notices::Outcome::Unknown if told.reason.as_deref() == Some(HELD_UP) => {
                        return Ok(told);
                    }
                    _ => {}
                },
                Ok((FromKeeper::OtherIphone, _)) => return Err(other_iphone()),
                Ok((FromKeeper::Refused(why), _)) => return Err(Error::Invalid(why)),
                Ok((FromKeeper::OtherVersion, _)) => return Err(other_version()),
                _ => {}
            }
        }
        has_gap = true;
        let now = Instant::now();
        if now >= until {
            return Ok(notices::Waited::Unknown(notices::NOT_CONNECTED).into());
        }
        sleep_until((now + FOLLOW_AGAIN).min(until)).await;
    }
}

/// Tells `moved` whenever something on the screen moved, as far as the process with the
/// connection hears of it. Never ends, and starts nothing.
pub async fn follow_moves(dir: &Path, address: &Address, moved: watch::Sender<()>) {
    let message = ToKeeper::Moves {
        version: wire::VERSION.into(),
        address: address.clone(),
    };
    loop {
        if let Ok(mut keeper) = wire::connect(dir).await
            && wire::send(&mut keeper, &message, &[]).await.is_ok()
        {
            while let Ok((FromKeeper::Moved, _)) = wire::receive(&mut keeper).await {
                moved.send_replace(());
            }
        }
        sleep(FOLLOW_AGAIN).await;
    }
}

/// Asks for something that is only in the memory of the process with the connection, and does
/// not start one. `None` when there is none, or one of another version.
async fn recall(dir: &Path, message: &ToKeeper) -> Result<Option<FromKeeper>> {
    let Ok(mut keeper) = wire::connect(dir).await else {
        return Ok(None);
    };
    let asked = async {
        wire::send(&mut keeper, message, &[]).await?;
        wire::receive(&mut keeper).await
    };
    match timeout(HEARING, asked).await {
        Ok(Ok((FromKeeper::Refused(why), _))) => Err(Error::Invalid(why)),
        Ok(Ok((FromKeeper::OtherVersion, _))) | Ok(Err(_)) | Err(_) => Ok(None),
        Ok(Ok((answer, _))) => Ok(Some(answer)),
    }
}

/// A draft of the steps so far.
pub async fn draft(dir: &Path, name: &str) -> Result<Draft> {
    let message = ToKeeper::Draft {
        version: wire::VERSION.into(),
        name: name.into(),
    };
    match recall(dir, &message).await? {
        Some(FromKeeper::Drafted(draft)) => Ok(draft),
        _ => Err(Error::Invalid(
            "nothing remembers any steps. They are forgotten when the connection was closed. Do \
             the task again, from `ohand open` on, and make the draft right after it"
                .into(),
        )),
    }
}

/// The names that a draft left out, if they are still known. Only for the owner.
pub async fn left_out(dir: &Path, name: &str) -> Option<Kept> {
    let message = ToKeeper::LeftOut {
        version: wire::VERSION.into(),
        name: name.into(),
    };
    match recall(dir, &message).await {
        Ok(Some(FromKeeper::LeftOut(kept))) => kept,
        _ => None,
    }
}

/// What became of the process that keeps the connection.
pub enum Stopped {
    /// There was none.
    None,
    Ended,
    /// It is the server, which only ends where it runs. Says so.
    Refused(String),
}

/// Ends the background process and waits until it let go of the iPhone. False
/// when there was none.
pub async fn stop(dir: &Path) -> Result<bool> {
    match stop_unless_served(dir).await? {
        Stopped::None => Ok(false),
        Stopped::Ended => Ok(true),
        Stopped::Refused(why) => Err(Error::Invalid(why)),
    }
}

/// Ends an `ohand login` that the server is running, and nothing else. `false` when there
/// was none.
pub async fn end_login(dir: &Path) -> bool {
    let answer = async {
        let mut server = wire::connect(dir).await.ok()?;
        wire::send(&mut server, &ToKeeper::EndLogin, &[])
            .await
            .ok()?;
        wire::receive(&mut server).await.ok()
    };
    let answer = timeout(HEARING, answer).await;
    matches!(answer, Ok(Some((FromKeeper::LoginEnded(true), _))))
}

pub async fn stop_unless_served(dir: &Path) -> Result<Stopped> {
    let Ok(mut keeper) = wire::connect(dir).await else {
        return Ok(Stopped::None);
    };
    let answer = async {
        wire::send(&mut keeper, &ToKeeper::Stop, &[]).await?;
        wire::receive(&mut keeper).await
    };
    let is_ending = match timeout(HEARING, answer).await {
        Ok(Ok((FromKeeper::Refused(why), _))) => return Ok(Stopped::Refused(why)),
        // It may have been ending already, and then it says nothing.
        Ok(_) => true,
        Err(_) => false,
    };
    let mut next = std::pin::pin!(async {
        match is_ending {
            true => until_the_next_answers(dir).await,
            false => std::future::pending().await,
        }
    });
    let until = Instant::now() + STOPPING;
    while Instant::now() < until {
        match claim(dir) {
            Ok(Some(_)) => return Ok(Stopped::Ended),
            Ok(None) => {}
            Err(e) => return Err(Error::Invalid(format!("cannot look for ohand: {e}"))),
        }
        tokio::select! {
            () = &mut next => return Ok(Stopped::Ended),
            () = sleep(POLL) => {}
        }
    }
    Err(Error::Invalid(
        "the background process does not end; its log is in the ohand folder".into(),
    ))
}

/// Another command may start the next process so soon that the lock is never seen free.
/// One that is ending answers nobody any more, so an answer comes from the next one.
async fn until_the_next_answers(dir: &Path) {
    loop {
        sleep(POLL).await;
        let Ok(mut keeper) = wire::connect(dir).await else {
            continue;
        };
        if wire::send(&mut keeper, &ToKeeper::Describe, &[])
            .await
            .is_ok()
            && wire::receive::<FromKeeper>(&mut keeper).await.is_ok()
        {
            return;
        }
    }
}

/// For `ohand serve`: ends the background process of the commands, and keeps new
/// ones away from the iPhone until the claim is dropped.
///
/// A command that runs may end first. Those that wait move to the server.
pub async fn take_over(dir: &Path) -> Result<Claim> {
    let failed = |e: io::Error| Error::Invalid(format!("cannot claim the iPhone: {e}"));
    let asked = ask_to_leave(dir).await;
    if matches!(asked, Asked::Leaves) {
        let until = Instant::now() + HANDING_OVER;
        while Instant::now() < until {
            if let Some(claim) = claim(dir).map_err(failed)? {
                return Ok(claim);
            }
            sleep(POLL).await;
        }
    }
    stop(dir).await?;
    claim(dir).map_err(failed)?.ok_or_else(|| {
        Error::Invalid("another ohand uses the iPhone already; stop that one first".into())
    })
}

/// What the background process says when it is asked to leave.
enum Asked {
    Leaves,
    /// It is from another version, and begins nothing while this is open.
    Other {
        _open: Client,
    },
    /// There is none, or it does not answer.
    Nothing,
}

async fn ask_to_leave(dir: &Path) -> Asked {
    let Ok(mut keeper) = wire::connect(dir).await else {
        return Asked::Nothing;
    };
    let message = ToKeeper::HandOver {
        version: wire::VERSION.into(),
    };
    let asked = async {
        wire::send(&mut keeper, &message, &[]).await?;
        wire::receive(&mut keeper).await
    };
    // One of another version only answers after the request that is running.
    match timeout(HANDING_OVER, asked).await {
        Ok(Ok((FromKeeper::HandingOver(_), _))) => Asked::Leaves,
        Ok(Ok((FromKeeper::OtherVersion, _))) => Asked::Other { _open: keeper },
        _ => Asked::Nothing,
    }
}

async fn reach(dir: &Path, address: &Address) -> Result<Client> {
    if let Ok(keeper) = wire::connect(dir).await {
        return Ok(keeper);
    }
    let failed = |e: io::Error| Error::Invalid(format!("cannot start in the background: {e}"));
    let mut child = spawn(dir, address).map_err(failed)?;
    let mut until = Instant::now() + STARTING;
    loop {
        // Another command may have started one at the same moment, and then
        // this child ends at once.
        if let Ok(keeper) = wire::connect(dir).await {
            return Ok(keeper);
        }
        let ended = child.try_wait().map_err(failed)?.is_some();
        if ended {
            // If someone else has the iPhone, there may never be an answer.
            until = until.min(Instant::now() + ANSWERING);
        }
        let is_free = ended && claim(dir).map_err(failed)?.is_some();
        if is_free || Instant::now() >= until {
            let log = std::fs::read_to_string(dir.join(LOG)).unwrap_or_default();
            let why = match log.trim() {
                _ if ended && !is_free => {
                    "another ohand has the iPhone and does not answer. If `ohand serve` is still \
                     starting, try again in a moment. If not, stop that one first"
                }
                "" => "it gave no reason. Try again",
                log => log,
            };
            return Err(Error::Invalid(format!(
                "cannot start in the background: {why}"
            )));
        }
        sleep(POLL).await;
    }
}

fn spawn(dir: &Path, address: &Address) -> io::Result<Child> {
    saved::secure(dir)?;
    let log = dir.join(LOG);
    saved::write_private(&log, b"")?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(COMMAND)
        .env("OHAND_STATE_DIR", std::path::absolute(dir)?)
        // It gets the iPhone below, and half of these would stop it.
        .env_remove("OHAND_HOST")
        .env_remove("OHAND_PAIRING_FILE")
        .env_remove("OHAND_PROXY")
        .env_remove("OHAND_RUNNER")
        // Otherwise the folder of the first command could not be removed.
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(File::options().append(true).open(log)?);
    detach(&mut command);
    let mut child = command.spawn()?;
    // Not as an argument, because other users can see those.
    let mut input = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
    io::Write::write_all(&mut input, &serde_json::to_vec(address)?)?;
    Ok(child)
}

/// Ctrl-C and closing the terminal must not end it.
#[cfg(unix)]
fn detach(command: &mut Command) {
    std::os::unix::process::CommandExt::process_group(command, 0);
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::{io::AsRawHandle, process::CommandExt};
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    const DETACHED_PROCESS: u32 = 0x8;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    // A program that reads our output would wait for the background process too,
    // because Windows passes these on to it.
    for handle in [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ] {
        // SAFETY: the handles belong to this process and stay open. A failure
        // only means that there is nothing to pass on.
        unsafe { SetHandleInformation(handle.cast(), HANDLE_FLAG_INHERIT, 0) };
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{
        cli::{answer::Go, labs},
        fake::Fake,
        serve::state::temporary,
    };

    /// There is no lab yet, so the test brings one, and a place in [`Session`] where it asks.
    #[tokio::test]
    async fn the_result_and_the_event_name_a_lab_that_was_used() {
        const LAB: labs::Lab = labs::Lab {
            name: "one",
            about: "Does something.",
            problems: "It is slow.",
            issue: 1,
        };
        let store = temporary();
        let dir = store.dir();
        let rules = Rules::in_folder(dir.to_owned());
        let mut session = Session::start(Fake::default(), Limits::default(), rules);
        let control = session.control();
        let request = Request::Go {
            to: Go::Home,
            show: false,
        };
        for (is_tried, is_on) in [(true, false), (true, true), (false, true)] {
            session.tried = is_tried.then_some(&LAB);
            labs::switch(dir, &[LAB], LAB.name, is_on).unwrap();
            let mut events = control.events();
            let telling = Telling::begin(&control, &request);
            let answer = session.handle(&request, &|_| {}).await;
            telling.end(&answer);
            let ended = loop {
                let event = serde_json::to_value(events.next().await.unwrap()).unwrap();
                if event["type"] == "command.done" {
                    break event;
                }
            };
            let result = serde_json::to_value(&answer).unwrap();
            for said in [ended, result] {
                match is_tried && is_on {
                    true => assert_eq!(said["labs"], serde_json::json!(["one"])),
                    false => assert!(said.get("labs").is_none(), "{said}"),
                }
            }
            let text = crate::cli::describe(&answer);
            assert_eq!(text.contains("labs: one"), is_tried && is_on, "{text}");
        }
        session.close().await;
    }

    /// The test that waits for it has a shorter one.
    #[test]
    fn a_command_is_given_up_after_the_minute_that_it_names() {
        assert_eq!(PATIENCE, Duration::from_secs(60));
        assert!(GIVEN_UP.contains("more than 60 seconds"));
    }

    /// As a program has the files that this process starts while it holds them.
    #[test]
    fn the_iphone_is_free_at_once_when_another_program_has_the_files_open() {
        let dir = std::env::temp_dir().join(format!("oh-{}", Uuid::new_v4().simple()));
        let looking = claim_to_look(&dir).unwrap().unwrap();
        let _open = [&looking._claim.0.0, &looking._looking.0].map(|f| f.try_clone().unwrap());
        assert!(claim(&dir).unwrap().is_none());
        drop(looking);
        assert!(claim(&dir).unwrap().is_some());
        let file = File::open(dir.join(handover::LOOKING_LOCK)).unwrap();
        assert!(file.try_lock().is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
#[tokio::test]
#[ignore]
async fn perf_t4_suite_keeper_handoff_latency() {
    let mut samples = vec![];
    for i in 0..110 {
        let count = watch::Sender::new(0);
        let guard = Active::begin(&count);
        let (_, start) = tokio::join!(biased;until_idle(&count),async{let now=Instant::now();drop(std::hint::black_box(guard));now});
        if i >= 10 {
            samples.push(start.elapsed());
        }
    }
    wire::timings("handoff", samples);
}

#[cfg(test)]
#[tokio::test]
async fn completion_waits_for_the_last_guard_and_wakes_every_waiter() {
    let count = watch::Sender::new(0);
    let first = Active::begin(&count);
    let last = Active::begin(&count);
    let mut waiting = std::pin::pin!(until_idle(&count));
    assert!(futures_util::poll!(&mut waiting).is_pending());
    drop(first);
    assert!(futures_util::poll!(&mut waiting).is_pending());
    tokio::join!(biased;waiting,until_idle(&count),async{drop(last)});
    until_idle(&count).await;
}
