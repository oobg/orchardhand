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

use tokio::{
    sync::{Mutex, MutexGuard, Notify},
    task::JoinSet,
    time::{Instant, sleep, sleep_until, timeout, timeout_at},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    answer::{Answer, Ending, Request, Why},
    cause::{Cause, LastFailure},
    devices::Found,
    net::{self, Ask},
    reason::Code,
    rules::Rules,
    saved::{self, Address},
    session::Session,
    times,
    wire::{self, Client, FromKeeper, Listener, Server, ToKeeper},
};
use crate::{
    control::{Connect, Control, Limits, Link, Services, event::Kind as Told, iphone::Tailscale},
    ending::asked_to_end,
    hooks,
    notices::Feed,
    phone::{Error, Result},
    serve::{desk, handover, state::Store},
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
/// From taking the lock to listening.
const ANSWERING: Duration = Duration::from_secs(1);
const STOPPING: Duration = Duration::from_secs(15);
/// The same for whoever only looks. After it, the iPhone counts as in use.
const ENDING: Duration = Duration::from_secs(5);
/// A request is there as soon as someone connects.
pub(crate) const HEARING: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(20);
/// How often it looks whether the owner took control.
const WATCH: Duration = Duration::from_millis(100);
/// How long everything may take to stop then. `ohand take` waits a little longer.
const LETTING_GO: Duration = Duration::from_secs(35);
/// How long turning the screen off waits for that, because it would be stopped too.
const BEFORE_LOCK: Duration = Duration::from_secs(5);

/// The right to connect to the iPhone, until this is dropped.
pub struct Claim(#[allow(dead_code)] File);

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
        Ok(()) => Ok(Some(Claim(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// The same for a command that sends no input. `ohand take` does not wait for it.
pub struct Look {
    // Given back first, so that nobody else has the iPhone while this is locked.
    _looking: File,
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
        _looking: looking,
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
    let Some(_claim) = claim(dir)? else {
        return Err(io::Error::other(
            "another ohand uses the iPhone, for example `ohand serve`; stop that one first",
        ));
    };
    let mut listener = Listener::open(dir)?;
    let rules = Rules::in_folder(dir.to_owned());
    let services = connect.services();
    let session = Session::start(connect, Limits::default(), rules.clone());
    let learning = times::follow(
        dir.to_owned(),
        address.clone(),
        session.observer(),
        session.control().events(),
    );
    let keeper = Arc::new(Keeper {
        address,
        control: session.control(),
        services,
        rules,
        session: Mutex::new(session),
        inputs: Mutex::new(()),
        stopped_for: StdMutex::default(),
        holder: Uuid::new_v4(),
        watching: AtomicUsize::new(0),
        noted: AtomicU32::new(0),
        stop: Notify::new(),
    });
    // Nothing has run yet.
    if let Ok((takes, _)) = keeper.rules.takes() {
        keeper.has_stopped(takes, true);
    }
    // Apart from what stops an input. Ends when this returns.
    let mut hooks = JoinSet::new();
    let feed = Feed::new(dir, CancellationToken::new());
    hooks.spawn(hooks::run(dir.to_owned(), feed.listen()));
    hooks.spawn(feed.follow());
    hooks.spawn(learning);
    let mut follow_owner = std::pin::pin!(keeper.follow_owner());
    let mut follow_link = std::pin::pin!(keeper.follow_link());
    let mut clients = JoinSet::new();
    let mut last_used = Instant::now();
    let mut told_to_end = std::pin::pin!(asked_to_end());
    loop {
        // Without a client, nobody else holds the session.
        let limit = if keeper.is_offline() {
            idle.min(IDLE_OFFLINE)
        } else {
            idle
        };
        net::forget_old(dir);
        // Now and then, look whether the connection is still there.
        let wake = (last_used + limit).min(Instant::now() + IDLE_OFFLINE / 2);
        tokio::select! {
            client = listener.accept() => {
                let keeper = keeper.clone();
                let client = client?;
                clients.spawn(async move { keeper.serve(client).await });
                last_used = Instant::now();
            }
            Some(_) = clients.join_next() => {
                // The next command connects at once, instead of waiting for the
                // next of ever rarer tries.
                if keeper.is_idle(clients.len()) && keeper.is_offline() {
                    break;
                }
                last_used = Instant::now();
            }
            () = sleep_until(wake) => {
                if keeper.is_idle(clients.len()) && last_used.elapsed() >= limit {
                    break;
                }
            }
            () = keeper.stop.notified() => break,
            () = &mut told_to_end => break,
            () = &mut follow_owner => {}
            () = &mut follow_link => {}
        }
    }
    // Without a connection it ends as soon as the last command has left.
    keeper.note_failure();
    // Dropping a request stops its input and lets go of what is held down.
    clients.shutdown().await;
    let released = keeper.session.lock().await.close().await;
    handover::note_released(dir, keeper.holder, released);
    // `ohand take` may be waiting for this.
    if let Ok((takes, _)) = keeper.rules.takes()
        && keeper.stopped_for() != Some(takes)
    {
        keeper.has_stopped(takes, released);
    }
    Ok(())
}

struct Keeper {
    address: Address,
    control: Control,
    /// For what the control module does not cover.
    services: Option<Services>,
    rules: Rules,
    session: Mutex<Session>,
    /// Held by a request that the owner can end by taking control. Turning the
    /// screen off is none.
    inputs: Mutex<()>,
    /// The latest take after which everything stopped.
    stopped_for: StdMutex<Option<u64>>,
    /// For what its inputs may leave down.
    holder: Uuid,
    /// How many clients only listen. They do not keep the connection open.
    watching: AtomicUsize,
    /// The failure in a row that was remembered last.
    noted: AtomicU32,
    stop: Notify,
}

impl Keeper {
    fn is_offline(&self) -> bool {
        matches!(self.control.link(), Link::Down { .. })
    }

    fn is_idle(&self, clients: usize) -> bool {
        clients <= self.watching.load(Ordering::SeqCst)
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
        match Store::open(self.rules.folder()) {
            Ok(mut store) => {
                store.holder = self.holder;
                handover::answer(&store, takes, released);
            }
            Err(e) => eprintln!("warning: cannot tell `ohand take` that everything stopped: {e}"),
        }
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
                let let_go = self.let_go(!handed_over);
                handed_over = true;
                match timeout(LETTING_GO, let_go).await {
                    Ok((released, _turn)) => self.has_stopped(takes, released),
                    Err(_) => self.has_stopped(takes, false),
                }
            }
            if !taken && std::mem::take(&mut handed_over) {
                self.control.hand_back();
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
        let heard = timeout(HEARING, wire::receive::<ToKeeper>(&mut client)).await;
        let Ok(Ok((message, _))) = heard else {
            return;
        };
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
            ToKeeper::Work { version, .. }
            | ToKeeper::Watch { version, .. }
            | ToKeeper::Net { version, .. }
            | ToKeeper::Check { version, .. }
                if version != wire::VERSION =>
            {
                FromKeeper::OtherVersion
            }
            ToKeeper::Work { address, .. }
            | ToKeeper::Watch { address, .. }
            | ToKeeper::Net { address, .. }
            | ToKeeper::Check { address, .. }
                if address != self.address =>
            {
                FromKeeper::OtherIphone
            }
            ToKeeper::Check { .. } => FromKeeper::Described(self.describe().await),
            ToKeeper::Work { request, .. } => return self.work(client, &request).await,
            ToKeeper::Net { ask, .. } => return self.net(client, &ask).await,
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

    async fn describe(&self) -> Found {
        // An input that is running would answer late, and only the link counts.
        let found = match self.session.try_lock() {
            Ok(session) => session.describe().await,
            Err(_) => Found::busy(),
        };
        found.through(self.address.proxy)
    }

    /// Does not wait for its turn, so that inputs work meanwhile.
    async fn net(&self, client: Server, ask: &Ask) {
        let (mut from, mut to) = tokio::io::split(client);
        let (say, mut said) = tokio::sync::mpsc::unbounded_channel();
        let tell = |message: &str| {
            let _ = say.send(message.to_owned());
        };
        // `Enough`, or the client is gone.
        let left = async {
            let _ = wire::receive::<ToKeeper>(&mut from).await;
        };
        let services = self.services.as_ref();
        let work = net::answer(ask, &self.rules, &self.control, services, tell, left);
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

    async fn work(&self, client: Server, request: &Request) {
        let (mut from, mut to) = tokio::io::split(client);
        let (say, mut said) = tokio::sync::mpsc::unbounded_channel();
        // Before waiting for the turn, so that going on again allows nothing that
        // came while the owner had control.
        let asked = match self.rules.arrive() {
            Ok(asked) => asked,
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
        let work = async {
            let mut session = self.session.lock().await;
            let _input = match request.only_locks() {
                true => None,
                false => Some(self.inputs.lock().await),
            };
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
            let mut working = std::pin::pin!(session.handle_asked(request, asked, &tell));
            loop {
                tokio::select! {
                    biased;
                    Some(message) = said.recv() => {
                        wire::send(&mut to, &FromKeeper::Say(message), &[]).await.ok()?;
                    }
                    answer = &mut working => {
                        telling.end(&answer);
                        // Otherwise the next take or the end of this process tells.
                        let is_known = matches!(answer.outcome, Ending::Sent | Ending::NotSent);
                        if is_marked && (is_known || desk::stop(&self.control).await) {
                            handover::unmark_held(dir, self.holder);
                        }
                        return Some((answer, to));
                    }
                }
            }
        };
        let finished = tokio::select! {
            finished = work => finished,
            // Nothing more is expected, so this means that the client left.
            _ = wire::receive::<ToKeeper>(&mut from) => None,
        };
        if let Some((mut answer, mut to)) = finished {
            let attachment = answer.attachment();
            let _ = wire::send(&mut to, &FromKeeper::Done(Box::new(answer)), &attachment).await;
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
        self.control.tell(kind, code);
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
        _ = wire::receive::<ToKeeper>(&mut from) => {}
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
    keep(&saved::folder()?, address, phone, IDLE)
        .await
        .map_err(failed)
}

// --- The commands ---

/// Passes a request on, and starts the background process if there is none. `began`
/// hears when the request has its turn.
pub async fn ask(
    dir: &Path,
    address: &Address,
    request: &Request,
    say: &(dyn Fn(&str) + Sync),
    began: &(dyn Fn() + Sync),
) -> Result<Answer> {
    let message = ToKeeper::Work {
        version: wire::VERSION.into(),
        address: address.clone(),
        request: request.clone(),
    };
    // A process may be about to end, or be from an older version.
    for _ in 0..3 {
        let mut keeper = reach(dir, address).await?;
        match converse(&mut keeper, &message, request, say, began).await? {
            Some(answer) => return Ok(answer),
            None => {
                stop(dir).await?;
            }
        }
    }
    Err(keeps_ending())
}

/// Hands every event to `each`, until the connection is closed or `each` fails.
pub async fn watch(
    dir: &Path,
    address: &Address,
    mut each: impl FnMut(&serde_json::Value) -> Result<()>,
) -> Result<()> {
    let message = ToKeeper::Watch {
        version: wire::VERSION.into(),
        address: address.clone(),
    };
    for _ in 0..3 {
        let mut keeper = reach(dir, address).await?;
        let mut started = false;
        if wire::send(&mut keeper, &message, &[]).await.is_ok() {
            loop {
                match wire::receive(&mut keeper).await {
                    Ok((FromKeeper::Started, _)) => started = true,
                    Ok((FromKeeper::Event(event), _)) => each(&event)?,
                    Ok((FromKeeper::OtherIphone, _)) => return Err(other_iphone()),
                    Ok((FromKeeper::Refused(why), _)) => return Err(Error::Invalid(why)),
                    _ if started => return Ok(()),
                    _ => break,
                }
            }
        }
        stop(dir).await?;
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
    let message = ToKeeper::Net {
        version: wire::VERSION.into(),
        address: address.clone(),
        ask: ask.clone(),
    };
    for _ in 0..3 {
        let (mut from, mut to) = tokio::io::split(reach(dir, address).await?);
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
        match done {
            Ok((FromKeeper::Net(None), result)) => return Ok(Ok(result)),
            Ok((FromKeeper::Net(Some(why)), _)) => return Ok(Err(why)),
            Ok((FromKeeper::OtherIphone, _)) => return Err(other_iphone()),
            Ok((FromKeeper::Refused(why), _)) => return Err(Error::Invalid(why)),
            // It is from another version or was about to end.
            Ok(_) => {}
            Err(_) if !started.load(Ordering::Relaxed) => {}
            Err(_) => {
                let why = "the background process ended meanwhile";
                return Ok(Err(Why::new(Code::Stopped, why)));
            }
        }
        stop(dir).await?;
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
    Error::Connect("the background process keeps ending; try again".into())
}

/// `None` when nothing was begun and another try is safe.
async fn converse(
    keeper: &mut Client,
    message: &ToKeeper,
    request: &Request,
    say: &(dyn Fn(&str) + Sync),
    began: &(dyn Fn() + Sync),
) -> Result<Option<Answer>> {
    if wire::send(keeper, message, &[]).await.is_err() {
        return Ok(None);
    }
    let mut started = false;
    loop {
        match wire::receive(keeper).await {
            Ok((FromKeeper::Started, _)) => {
                started = true;
                began();
            }
            Ok((FromKeeper::Say(message), _)) => say(&message),
            Ok((FromKeeper::Done(mut answer), attachment)) => {
                if matches!(request, Request::Read { .. }) {
                    answer.text = String::from_utf8(attachment).ok();
                } else if !attachment.is_empty() {
                    answer.png = Some(attachment);
                }
                return Ok(Some(*answer));
            }
            Ok((FromKeeper::OtherIphone, _)) => return Err(other_iphone()),
            Ok((FromKeeper::Refused(why), _)) => return Err(Error::Invalid(why)),
            Ok(_) => return Ok(None),
            Err(_) if !started => return Ok(None),
            Err(_) => {
                let why = Why::new(Code::Stopped, "the background process ended meanwhile");
                return Ok(Some(interrupted(request, why)));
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
    for _ in 0..3 {
        let mut keeper = wire::connect(dir).await.ok()?;
        let asked = async {
            wire::send(&mut keeper, &ToKeeper::Describe, &[]).await?;
            wire::receive(&mut keeper).await
        };
        match timeout_at(until, asked).await {
            Ok(Ok((FromKeeper::Described(found), _))) => return Some(found),
            // It is ending, because the command before this one was its last.
            Ok(Err(_)) => {
                until = until.min(Instant::now() + ENDING);
                let _ = timeout_at(until, until_it_ended(dir)).await;
            }
            _ => break,
        }
    }
    Some(Found::busy())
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
        _ => {
            stop(dir).await?;
            Ok(None)
        }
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

pub async fn stop_unless_served(dir: &Path) -> Result<Stopped> {
    let Ok(mut keeper) = wire::connect(dir).await else {
        return Ok(Stopped::None);
    };
    // It may be ending already, and then the lock tells.
    if wire::send(&mut keeper, &ToKeeper::Stop, &[]).await.is_ok()
        && let Ok(Ok((FromKeeper::Refused(why), _))) =
            timeout(HEARING, wire::receive(&mut keeper)).await
    {
        return Ok(Stopped::Refused(why));
    }
    let until = Instant::now() + STOPPING;
    while Instant::now() < until {
        match claim(dir) {
            Ok(Some(_)) => return Ok(Stopped::Ended),
            Ok(None) => sleep(POLL).await,
            Err(e) => return Err(Error::Invalid(format!("cannot look for ohand: {e}"))),
        }
    }
    Err(Error::Invalid(
        "the background process does not end; its log is in the ohand folder".into(),
    ))
}

/// For `ohand serve`: ends the background process of the commands, and keeps new
/// ones away from the iPhone until the claim is dropped.
pub async fn take_over(dir: &Path) -> Result<Claim> {
    stop(dir).await?;
    claim(dir)
        .map_err(|e| Error::Invalid(format!("cannot claim the iPhone: {e}")))?
        .ok_or_else(|| {
            Error::Invalid("another ohand uses the iPhone already; stop that one first".into())
        })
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
        if ended && claim(dir).map_err(failed)?.is_some() || Instant::now() >= until {
            let log = std::fs::read_to_string(dir.join(LOG)).unwrap_or_default();
            return Err(Error::Invalid(format!(
                "cannot start in the background. {}",
                log.trim()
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
