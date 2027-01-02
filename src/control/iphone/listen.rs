//! Hears from the iPhone when another app comes to the front.
//!
//! Written from `docs/spec/screen-reading-protocol.md`. The service only tells
//! about changes, so the list of processes says where things start. It never says
//! that the phone was locked. Input checks with each sign of life. An app wait
//! checks once at the start and on a settled transition only.

use std::{
    collections::{HashMap, HashSet},
    io,
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use plist::Dictionary;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};

use super::{
    archive::{Archive, Item},
    dtx::{self, Inbox, Received},
};
use crate::control::{Front, FrontLog, Fronts, Heard, Interruption, Publication};

pub const SERVICE: &str = "com.apple.accessibility.axAuditDaemon.remoteserver.shim.remote";
const SWITCH: &str = "deviceSetAppMonitoringEnabled:";
const CHANGED: &str = "hostAppStateChanged:";
/// Any question with a short answer would do.
pub(super) const SIGN: &str = "deviceApiVersion";
/// The value of `state` for an app in front, as seen on a phone.
pub(in crate::control) const IN_FRONT: i64 = 8;
pub(super) const HOME_SCREEN: &str = "com.apple.springboard";
const LARGEST_GREETING: usize = 1 << 16;

const OPEN: Duration = Duration::from_secs(5);
const END: Duration = Duration::from_secs(1);
/// From one sign of life to the next.
pub(super) const BEAT: Duration = Duration::from_millis(250);
/// Without a sign of life for this long, nobody listens any more.
const SILENT: Duration = Duration::from_secs(3);
/// Maximum age of a direct list used to reconcile an event.
const COMPARE: Duration = Duration::from_secs(5);
/// Without news for this long, a change is over. On a phone, there were up to 0.8
/// seconds between two of the messages about one change.
const OVER: Duration = Duration::from_millis(1500);
/// The list should be there by then. Whoever asks next waits for it, but no longer than
/// this.
const LIST: Duration = Duration::from_secs(5);
/// The list may be behind for a moment after a change.
const AFTER_CHANGE: Duration = Duration::from_secs(2);

/// A process that iOS counts as in front.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub name: String,
    pub bundle_id: Option<String>,
    pub is_application: Option<bool>,
    /// Draws a web page for some app.
    pub is_page: bool,
}

/// Take a number when asking for a list or hearing a change. They can happen
/// in the same clock tick, and the answer can come well after the change.
#[derive(Clone, Copy, Default, PartialEq, PartialOrd)]
pub struct KeyboardOrder(u64);

impl KeyboardOrder {
    pub(super) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// A list replaces the whole set. A notification describes just one process.
pub enum EmojiUpdate {
    List(HashSet<Option<i64>>),
    Opened(i64),
    Left(i64),
}

impl EmojiUpdate {
    pub(super) fn listed(shown: &HashMap<i64, Shown>) -> Self {
        let pids = shown
            .iter()
            .filter(|(_, app)| app.is_emoji_keyboard())
            .map(|(&pid, _)| Some(pid))
            .collect();
        Self::List(pids)
    }
}

/// What the notifications leave out.
pub trait Ask: Send + 'static {
    /// The processes in front, by their number.
    fn list(&self) -> impl Future<Output = Option<HashMap<i64, Shown>>> + Send;
    fn is_locked(&self) -> impl Future<Output = Option<bool>> + Send;
    /// Somebody else is getting the list right now or soon will, and would have to wait
    /// for another.
    fn is_busy(&self) -> bool {
        false
    }
    /// The phone took too long for the last lists, so it gets no question that no input
    /// needs.
    fn is_resting(&self) -> bool {
        false
    }
    /// The last list that somebody else got, and when it was asked for.
    fn last_list(&self) -> Option<(Instant, HashMap<i64, Shown>)> {
        None
    }
    /// Only a fresh list or a change to the keyboard itself can update this.
    /// A sign of life says nothing about which keyboard is up.
    fn emoji_keyboard(&self, _at: KeyboardOrder, _update: EmojiUpdate) {}
    /// What counts as in front when these are shown.
    fn front(&self, shown: &HashMap<i64, Shown>) -> Front;
}

pub struct Listener {
    pub(super) log: FrontLog,
    after_end: Option<crate::control::AfterEnd>,
    heard: Fronts,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
    checks: mpsc::Sender<Check>,
    queries: mpsc::Sender<Query>,
}

struct Query {
    handle: Vec<u8>,
    epoch: (u64, u64, u64),
    reply: oneshot::Sender<Option<String>>,
}

// A request is accepted only before sending the next heartbeat. A beat
// already in flight cannot confirm a later read or the delivery of a tap.
type Check = oneshot::Sender<Option<Front>>;

impl Listener {
    /// Starts in the background. Until it knows what is in front, and whenever it
    /// ends, the caller has to ask in another way.
    #[cfg(test)]
    pub fn start<S, O>(open: O, ask: impl Ask + Sync) -> Self
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
        O: Future<Output = io::Result<S>> + Send + 'static,
    {
        Self::begin(open, ask, false, Default::default(), Default::default())
    }

    pub(super) fn begin<S, O>(
        open: O,
        ask: impl Ask + Sync,
        passive: bool,
        monitoring: std::sync::Arc<tokio::sync::Mutex<()>>,
        keep_out: std::sync::Arc<[String]>,
    ) -> Self
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
        O: Future<Output = io::Result<S>> + Send + 'static,
    {
        let (tx, heard) = watch::channel(None);
        let log = FrontLog::default();
        log.protect_apps(keep_out);
        let writing = log.clone();
        let (stop, mut stopped) = oneshot::channel();
        let (checks, requests) = mpsc::channel(1);
        let (queries, incoming) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            // Keep the next ON behind the preceding OFF, even when dropping the
            // last lease detached the task and nobody can join it any more.
            let _exclusive = tokio::select! {
                biased;
                _ = &mut stopped => return,
                guard = monitoring.lock_owned() => guard,
            };
            let opened = async {
                let mut stream = open.await?;
                check_in(&mut stream).await?;
                Ok::<_, io::Error>(stream)
            };
            let mut stream = tokio::select! {
                opened = timeout(OPEN, opened) => match opened {
                    Ok(Ok(stream)) => stream,
                    _ => return,
                },
                _ = &mut stopped => return,
            };
            let mut inbox = Inbox::default();
            let mut session = Session {
                ask: &ask,
                heard: tx,
                log: writing,
                shown: None,
                locked: false,
                asked: Instant::now(),
                last_change: Instant::now(),
                moving_since: None,
                arrival: None,
                changes: 0,
                id: 0,
                passive,
                requests,
                incoming,
            };
            let _ = session.run(&mut stream, &mut inbox, &mut stopped).await;
            let id = session.id;
            // From here on, nobody may take silence for no change.
            drop(session);
            // Also after a failure, or the phone would go on for nobody. A connection that
            // is gone fails at once.
            let _ = timeout(END, switch_off(&mut stream, &mut inbox, id)).await;
        });
        Self {
            heard,
            stop,
            task,
            log,
            after_end: None,
            checks,
            queries,
        }
    }

    pub(super) async fn identifier(&self, handle: &[u8]) -> Option<String> {
        let revision = self.revision();
        revision.screen?;
        let epoch = revision.epoch();
        let (reply, result) = oneshot::channel();
        self.queries
            .try_send(Query {
                handle: handle.to_vec(),
                epoch,
                reply,
            })
            .ok()?;
        let value = timeout(BEAT * 2, result).await.ok()?.ok()??;
        let now = self.revision();
        (now.screen.is_some() && now.epoch() == epoch).then_some(value)
    }

    pub fn is_live(&self) -> bool {
        !self.task.is_finished()
    }

    pub(super) fn check(&self) -> Option<impl Future<Output = Option<Front>> + Send + 'static> {
        let heard = self.heard()?;
        let current = heard.borrow().clone()?;
        let revision = self.log.revision();
        if current.moving_since.is_some()
            || current.asked.elapsed() > BEAT * 3
            || !matches!(current.front, Front::App(_))
            || revision.screen.is_none()
        {
            return None;
        }
        let checks = self.checks.clone();
        let epoch = revision.epoch();
        let log = self.log.clone();
        Some(async move {
            let (reply, answer) = oneshot::channel();
            checks.try_send(reply).ok()?;
            let front = timeout(BEAT * 2, answer).await.ok()?.ok()??;
            heard.has_changed().ok()?;
            let now = heard.borrow();
            let now = now.as_ref()?;
            // A layout event can leave the cached app and its start time intact.
            (now.front == front
                && now.since == current.since
                && now.moving_since.is_none()
                && log.revision().epoch() == epoch)
                .then_some(front)
        })
    }

    /// Keep the last changes visible even when the stream ends before the next key.
    pub(super) fn revision(&self) -> crate::control::FrontRevision {
        // The sender closes before the service finishes switching off.
        let ended = self.heard.has_changed().is_err();
        let mut revision = self.log.revision();
        revision.tracks_app = true;
        if ended {
            revision.screen = None;
            revision.after_end = self.after_end.clone();
            revision.doubts += 1;
            revision.unclear = true;
        }
        revision
    }

    // Replace the slot before dispatch. An older reply cannot fill a newer
    // question's slot, and a live channel never accepts a query as news.
    pub(super) fn question_after_end(&mut self) -> Option<crate::control::AfterEnd> {
        self.heard.has_changed().err()?;
        self.after_end = Some(Default::default());
        self.after_end.clone()
    }

    // Even an immediate open error must keep its wait separate from queries.
    pub(in crate::control) fn channel(&self) -> Fronts {
        self.heard.clone()
    }

    /// `None` once it has ended.
    pub fn heard(&self) -> Option<Fronts> {
        self.heard.has_changed().ok()?;
        Some(self.heard.clone())
    }

    /// What is in front, as told after this call. `None` when this cannot tell.
    #[cfg(test)]
    pub fn front(&self) -> impl Future<Output = Option<Front>> + Send + 'static {
        let asked = Instant::now();
        let is_ready = self.heard.borrow().is_some();
        let mut heard = self.heard.clone();
        async move {
            if !is_ready {
                return None;
            }
            let is_new = |h: &Option<Heard>| h.as_ref().is_some_and(|h| h.asked >= asked);
            let front = heard.wait_for(is_new).await.ok()?.as_ref()?.front.clone();
            (!matches!(front, Front::Unclear(_))).then_some(front)
        }
    }

    pub async fn stop(mut self) {
        let _ = self.stop.send(());
        if timeout(END * 2, &mut self.task).await.is_err() {
            self.task.abort();
            let _ = self.task.await;
        }
    }
}

struct Session<'a, A> {
    requests: mpsc::Receiver<Check>,
    incoming: mpsc::Receiver<Query>,
    ask: &'a A,
    heard: watch::Sender<Option<Heard>>,
    log: FrontLog,
    /// Not known before the first list, and after a message nobody could read.
    shown: Option<HashMap<i64, Shown>>,
    locked: bool,
    /// The last sign of life was asked for at this time.
    asked: Instant,
    last_change: Instant,
    /// The first message of a change that is not over.
    moving_since: Option<Instant>,
    // A positive app notification, never a direct answer or a departure.
    // Only a newer independent list naming this exact app can settle early.
    arrival: Option<Front>,
    changes: u64,
    /// Of the last message to the phone.
    id: u32,
    passive: bool,
}

type Answer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Waits for as long as nothing was asked.
async fn answer<T>(asked: &mut Option<Answer<'_, T>>) -> T {
    let answer = match asked {
        Some(asked) => asked.await,
        None => std::future::pending().await,
    };
    *asked = None;
    answer
}

/// One question for a sign of life, along with one about the lock.
struct Beat {
    check: Option<Check>,
    id: u32,
    asked: Instant,
    answered: bool,
    locked: Option<bool>,
}

impl<A: Ask> Session<'_, A> {
    /// Ends well only when asked to stop.
    async fn run(
        &mut self,
        stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
        inbox: &mut Inbox,
        stopped: &mut oneshot::Receiver<()>,
    ) -> io::Result<()> {
        let mut capabilities = Dictionary::new();
        capabilities.insert("com.apple.private.DTXConnection".into(), 1.into());
        let id = self.next_id();
        let hello = dtx::call(id, "_notifyOfPublishedCapabilities:", capabilities, false);
        let on = dtx::call(self.next_id(), SWITCH, true, false);
        send(stream, &[hello, on].concat()).await?;

        if self.passive {
            return tokio::select! {
                biased;
                _ = stopped => Ok(()),
                result = self.notifications(stream, inbox) => result,
            };
        }
        let ask = self.ask;
        let mut beat: Option<Beat> = None;
        let mut query: Option<(u32, oneshot::Sender<Option<String>>)> = None;
        let mut locking: Option<Answer<Option<bool>>> = None;
        let mut listing: Option<Answer<Option<HashMap<i64, Shown>>>> = None;
        let mut changes_before = 0;
        let mut list_asked = KeyboardOrder::default();
        let mut retry = BEAT;
        let mut unresolved = None;
        let mut on_since = None;
        let mut beat_at = Instant::now();
        loop {
            // A timed-out caller drops its receiver. Keep decoding the same
            // stream, including any late reply and intervening notifications.
            query.take_if(|(_, pending)| pending.is_closed());
            let mut check = None;
            let silent_at = beat.as_ref().map_or(beat_at, |b| b.asked) + SILENT;
            let is_beating = beat.is_some();
            tokio::select! {
                biased;
                _ = &mut *stopped => return Ok(()),
                message = inbox.next(stream) => {
                    let message = message?.ok_or(io::ErrorKind::UnexpectedEof)?;
                    if message.wants_reply {
                        send(stream, &message.acknowledgement()).await?;
                    }
                    // Never stop consuming app, touch or lock news while waiting
                    // for a value. A late answer cannot satisfy a later request.
                    if let Some((_, pending)) = query.take_if(|(id, _)| {
                        message.turn != 0 && message.id == *id && message.channel == 0
                    }) {
                        let _ = pending.send(super::tree::identifier_reply(&message));
                    } else {
                        match &mut beat {
                            Some(beat) if message.answers(beat.id) => beat.answered = true,
                            _ => self.take(&message),
                        }
                    }
                }
                locked = answer(&mut locking) => {
                    let Some(locked) = locked else {
                        return Err(io::ErrorKind::InvalidData.into());
                    };
                    // A stalled sign of life must never hold up a lock veto.
                    if locked && !self.locked {
                        self.locked = true;
                        self.changes += 1;
                        self.last_change = Instant::now();
                        self.log.interrupted(Interruption::Lock);
                        self.tell(Publication::Cached);
                    }
                    if let Some(beat) = &mut beat {
                        beat.locked = Some(locked);
                    }
                }
                list = answer(&mut listing) => {
                    let list = list.ok_or(io::ErrorKind::InvalidData)?;
                    // Keyboard changes can be reconciled by process number, even
                    // when the foreground as a whole is no longer certain.
                    ask.emoji_keyboard(list_asked, EmojiUpdate::listed(&list));
                    // Otherwise nobody knows which of the two is newer.
                    if self.changes == changes_before {
                        let rev = self.log.revision();
                        // Keep the epoch only for an identical unresolved list
                        // with no intervening notification.
                        if !rev.unclear || rev.screen.is_none() || self.shown.as_ref() != Some(&list) {
                            self.shown = Some(list);
                            self.tell(Publication::List);
                            self.log.reconciled();
                        }
                        if self.log.revision().unclear {
                            if unresolved.is_some() {
                                retry = (retry * 2).min(COMPARE);
                            }
                            unresolved = Some(Instant::now());
                        }
                    }
                }
                Some(request) = self.incoming.recv() => {
                    let rev = self.log.revision();
                    if !request.reply.is_closed() && !self.locked && self.moving_since.is_none()
                        && rev.screen.is_some() && request.epoch == rev.epoch()
                        && query.as_ref().is_none_or(|(_, old)| old.is_closed()) {
                        let id = self.next_id();
                        send(stream, &super::tree::identifier_question(id, &request.handle)).await?;
                        query = Some((id, request.reply));
                    }
                }
                Some(reply) = self.requests.recv(), if !is_beating => {
                    check = Some(reply);
                    beat_at = Instant::now();
                }
                () = sleep_until(beat_at), if !is_beating => {}
                () = sleep_until(silent_at), if is_beating => {
                    return Err(io::ErrorKind::TimedOut.into());
                }
            }
            if let Some(b) = beat.take_if(|b| b.answered && b.locked.is_some()) {
                // A late beat must not make an old snapshot current again.
                let gap = b.asked.saturating_duration_since(self.asked) > BEAT * 3
                    || b.asked.elapsed() > BEAT * 3;
                if self.locked != (b.locked == Some(true)) || gap {
                    self.arrival = None;
                    if gap {
                        self.log.gap();
                        self.moving_since.get_or_insert_with(Instant::now);
                    } else {
                        self.log.interrupted(Interruption::Lock);
                    }
                    self.changes += 1;
                    self.last_change = Instant::now();
                }
                self.locked = b.locked == Some(true);
                self.asked = b.asked;
                // Only what was asked after that long can say so.
                if self.last_change + OVER <= b.asked {
                    self.moving_since = None;
                }
                self.tell(Publication::Cached);
                if let Some(reply) = b.check {
                    let verified = self.log.revision().screen.is_some();
                    let front = self.heard.borrow().as_ref().map(|h| h.front.clone());
                    if verified && self.moving_since.is_none() && !self.locked {
                        // A heartbeat alone cannot detect a dropped app notification.
                        let _ = reply.send(front);
                    } else {
                        let _ = reply.send(None);
                    }
                }
                // The phone has switched the notifications on by now, so nothing
                // is missed between the list and the first of them.
                let now = Instant::now();
                let on_since = *on_since.get_or_insert_with(|| {
                    self.log.listening(now);
                    now
                });
                // Even the first list can still name the departing app. Only
                // a request started after the last change settles can be trusted.
                let calm_from = match self.changes {
                    0 => on_since,
                    _ => self.last_change + AFTER_CHANGE,
                };
                // Trust an uninterrupted baseline until an event or gap.
                // A silent switch can therefore outlive a healthy heartbeat.
                let rev = self.log.revision();
                if !rev.unclear || self.changes != changes_before {
                    retry = BEAT;
                    unresolved = None;
                }
                let missing = !self.locked && (rev.screen.is_none() || rev.unclear);
                let is_due =
                    missing && calm_from <= now && unresolved.is_none_or(|at| at + retry <= now);
                // A list from an input is as good, and saves the next input a wait.
                if listing.is_none()
                    && missing
                    && (is_due || self.arrival.is_some())
                    && let Some((asked, list)) = ask.last_list()
                    && unresolved.is_none_or(|at| asked >= at)
                    && (!rev.unclear || !matches!(ask.front(&list), Front::Unclear(_)))
                    && asked + COMPARE > now
                    && (asked >= calm_from
                        || (asked >= on_since
                            && asked > self.last_change
                            && b.asked >= asked
                            && self.arrival.as_ref().is_some_and(|app| {
                                let rev = self.log.revision();
                                !rev.unclear
                                    && rev.last.as_deref() == Some(app)
                                    && rev.arrival() == Some(app)
                                    && ask.front(&list) == *app
                            })))
                {
                    // Do not erase any event counters. A launch still has to
                    // account for the entire transition before using this view.
                    self.moving_since = None;
                    self.shown = Some(list);
                    self.tell(Publication::List);
                    self.log.reconciled();
                } else if listing.is_none() && is_due && ask.is_resting() {
                    // Without the list nobody knows if something was missed, so inputs have
                    // to ask for themselves.
                    return Err(io::ErrorKind::TimedOut.into());
                } else if listing.is_none() && is_due && !ask.is_busy() {
                    changes_before = self.changes;
                    list_asked = KeyboardOrder::next();
                    let list = timeout(LIST, ask.list());
                    listing = Some(Box::pin(async { list.await.ok().flatten() }));
                }
            }
            if beat.is_none() && beat_at <= Instant::now() {
                // If the previous reply took a whole period the next beat
                // starts here without another select. Attach a queued check
                // before sending, never to a beat already in flight.
                let check = check.or_else(|| self.requests.try_recv().ok());
                let (id, asked) = (self.next_id(), Instant::now());
                beat_at = asked + BEAT;
                send(stream, &dtx::question(id, SIGN)).await?;
                locking = Some(Box::pin(ask.is_locked()));
                beat = Some(Beat {
                    check,
                    id,
                    asked,
                    answered: false,
                    locked: None,
                });
            }
        }
    }

    // Only for a pending app wait. Never use this less complete view for input.
    // Order the initial list after the switch. A racing notification makes that
    // baseline ambiguous, so abandon it instead of asking a second time.
    async fn notifications(
        &mut self,
        stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
        inbox: &mut Inbox,
    ) -> io::Result<()> {
        let id = self.next_id();
        send(stream, &dtx::question(id, SIGN)).await?;
        let ask = self.ask;
        let baseline = async {
            loop {
                let msg = inbox
                    .next(stream)
                    .await?
                    .ok_or(io::ErrorKind::UnexpectedEof)?;
                if msg.wants_reply {
                    send(stream, &msg.acknowledgement()).await?;
                }
                if msg.answers(id) {
                    break;
                }
                if msg.refuses(id) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
            }
            self.asked = Instant::now();
            let read = async { tokio::join!(ask.list(), ask.is_locked()) };
            tokio::pin!(read);
            loop {
                tokio::select! {
                    biased;
                    message = inbox.next(stream) => {
                        let msg = message?.ok_or(io::ErrorKind::UnexpectedEof)?;
                        if msg.wants_reply { send(stream, &msg.acknowledgement()).await?; }
                        self.take(&msg);
                        if self.changes != 0 { return Err(io::ErrorKind::InvalidData.into()); }
                    }
                    result = &mut read => return Ok::<_, io::Error>(result),
                }
            }
        };
        let (list, locked) = timeout(LIST, baseline).await??;
        self.shown = Some(list.ok_or(io::ErrorKind::InvalidData)?);
        self.locked = locked.ok_or(io::ErrorKind::InvalidData)?;
        self.tell(Publication::List);
        loop {
            tokio::select! {
                biased;
                msg = inbox.next(stream) => {
                    let msg = msg?.ok_or(io::ErrorKind::UnexpectedEof)?;
                    if msg.wants_reply { send(stream, &msg.acknowledgement()).await?; }
                    self.take(&msg);
                    if self.shown.is_none() { return Err(io::ErrorKind::InvalidData.into()); }
                }
                () = sleep_until(self.last_change + OVER), if self.moving_since.is_some() => {
                    // A lock can look like Home. Check only on a settled transition.
                    self.asked = Instant::now();
                    self.locked = timeout(SILENT, ask.is_locked()).await?.ok_or(io::ErrorKind::InvalidData)?;
                    self.moving_since = None;
                    self.tell(Publication::Cached);
                }
            }
        }
    }

    fn next_id(&mut self) -> u32 {
        self.id += 1;
        self.id
    }

    fn take(&mut self, message: &Received) {
        let method = Archive::open(&message.body);
        let method = method.as_ref().and_then(Archive::root).and_then(Item::text);
        if message.turn > 0 {
            return;
        }
        if method == Some("hostInspectorMonitoredEventTypeChanged:") {
            // A physical touch and an automation touch can look alike.
            // Invalidate before publishing, even if the app did not change.
            self.log.interrupted(Interruption::Touch);
            self.moving();
            if !self.passive {
                self.tell(Publication::Cached);
            }
            return;
        }
        if method != Some(CHANGED) {
            // Layout, focus, monitoring changes and future AX notifications
            // all invalidate a screen, even when they carry no useful data.
            if method != Some("_notifyOfPublishedCapabilities:") {
                self.log.changed(false);
            }
            return;
        }
        let change = message.arguments.first().and_then(|a| change_from(a));
        match change {
            Some(change) => {
                let pending = self.shown.is_none();
                // A departure may repeat the executable name but omit the
                // bundle. Keep the list's evidence for the same PID and name,
                // never for a new arrival or a conflicting identity.
                let listed = self
                    .shown
                    .as_ref()
                    .and_then(|list| list.get(&change.process));
                let process = if !change.in_front() && change.app.bundle_id.is_none() {
                    listed
                        .filter(|old| change.app.name.is_empty() || change.app.name == old.name)
                        .unwrap_or(&change.app)
                } else {
                    &change.app
                };
                // Use the same identity as a list. System surfaces can
                // change the layout but are not separate foreground apps.
                if let Some(old) = listed.and_then(|p| p.bundle_id.as_deref())
                    && let Some(id) = process.bundle_id.as_deref()
                    && !old.eq_ignore_ascii_case(id)
                {
                    // A helper ID cannot explain a different app's PID.
                    self.log.changed(true);
                } else if let Some(front) = process.front() {
                    if !self.log.process_state(front, change.state, pending) {
                        if !change.in_front()
                            && listed.is_some_and(|p| p.is_page)
                            && let Some(shown) = &mut self.shown
                        {
                            shown.remove(&change.process);
                        }
                        return;
                    }
                } else if process.is_keyboard_ui() {
                    self.log.keyboard_changed();
                } else if process.is_system_ui() {
                    self.log.changed(false);
                } else if !pending && (process.is_emoji_keyboard() || process.is_page) {
                    // Keep the stricter overlay invalidation for a picker
                    // or web process known only by name and PID.
                    self.log.overlay();
                } else if pending {
                    self.log.unnamed();
                } else {
                    self.log.changed(true);
                }
                // An input can have seen a different keyboard, even before our first list.
                if !self.passive
                    && let Some(update) = change.keyboard()
                {
                    self.ask.emoji_keyboard(KeyboardOrder::next(), update);
                }
                // The app that was left and the system's own surfaces still
                // have news after the last arrival. A newer list that names
                // only the arrived app answers for those too.
                let kept = self.arrival.take().filter(|app| change.spares(app));
                self.moving();
                if kept.is_some() {
                    self.arrival = kept;
                } else if change.in_front() {
                    self.arrival = change.app.front().filter(|f| matches!(f, Front::App(_)));
                }
                let Some(shown) = &mut self.shown else {
                    // A notification alone can never authorize input.
                    return;
                };
                change.apply(shown);
            }
            None => {
                self.moving();
                if self.shown.is_none() {
                    self.log.unnamed();
                } else {
                    self.log.changed(true);
                }
                self.shown = None;
            }
        }
        if !self.passive {
            self.tell(Publication::Cached);
        }
    }

    fn moving(&mut self) {
        self.arrival = None;
        self.changes += 1;
        self.last_change = Instant::now();
        self.moving_since.get_or_insert(self.last_change);
    }

    fn tell(&self, source: Publication) {
        let front = match &self.shown {
            _ if self.locked => Front::Locked,
            Some(shown) => self.ask.front(shown),
            None => Front::Unclear("the iPhone has not said yet".into()),
        };
        self.heard.send_if_modified(|heard| {
            // Nobody waits for this until the first list is there.
            if heard.is_none() && self.shown.is_none() && !self.locked {
                return false;
            }
            self.log.observe(&front, source);
            let last = heard.take();
            let is_same = last.as_ref().is_some_and(|last| last.front == front);
            let since = last.filter(|_| is_same).map(|last| last.since);
            *heard = Some(Heard {
                front,
                since: since.unwrap_or_else(Instant::now),
                asked: self.asked,
                moving_since: self.moving_since,
            });
            true
        });
    }
}

/// One process came to the front or left it.
#[derive(Debug, PartialEq)]
struct Change {
    process: i64,
    state: i64,
    app: Shown,
}

impl Change {
    fn in_front(&self) -> bool {
        self.state == IN_FRONT
    }

    /// Whether this cannot have moved `arrived` out of the foreground. Without
    /// an identity nobody knows.
    fn spares(&self, arrived: &Front) -> bool {
        match self.app.front() {
            Some(Front::App(id)) if self.in_front() => {
                super::is_system_service(&id) || super::is_keyboard_service(&id)
            }
            Some(front) => !self.in_front() && front != *arrived,
            None => false,
        }
    }

    fn keyboard(&self) -> Option<EmojiUpdate> {
        if self.in_front() {
            self.app
                .is_emoji_keyboard()
                .then_some(EmojiUpdate::Opened(self.process))
        } else {
            // Only the shared set knows whether this process was a keyboard.
            Some(EmojiUpdate::Left(self.process))
        }
    }

    fn apply(self, all: &mut HashMap<i64, Shown>) {
        // SpringBoard stays in the list behind any app. Prefer the list's
        // names when a notification repeats a process that is already there.
        if self.in_front() {
            if !self.app.is_home() {
                all.entry(self.process).or_insert(self.app);
            }
        } else if !all.get(&self.process).is_some_and(Shown::is_home) {
            all.remove(&self.process);
        }
    }
}

impl Shown {
    fn front(&self) -> Option<Front> {
        if self.is_home() {
            Some(Front::Home)
        } else {
            self.bundle_id.clone().map(Front::App)
        }
    }
}

fn change_from(argument: &[u8]) -> Option<Change> {
    let archive = Archive::open(argument)?;
    let root = archive.root()?;
    // The specification has it as it is, and a phone sent it wrapped.
    let about = root.entry("Value").unwrap_or(root);
    let process = about.entry("pid")?.number()?;
    let state = about.entry("state")?.number()?;
    let text = |key| about.entry(key).and_then(Item::text);
    let bundle_id = text("displayID").filter(|id| !id.is_empty());
    let program = text("execName").and_then(|path| path.rsplit('/').next());
    // The programs of the system are called like the end of their ID.
    let last = bundle_id.and_then(|id| id.rsplit('.').next());
    Some(Change {
        process,
        state,
        app: Shown {
            name: program.or(last).unwrap_or_default().into(),
            bundle_id: bundle_id.map(Into::into),
            is_application: None,
            is_page: bundle_id.is_some_and(super::is_web_service),
        },
    })
}

/// Services whose name ends in `.shim.remote` want this before their own messages.
pub(super) async fn check_in(stream: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> io::Result<()> {
    let mut hello = Dictionary::new();
    for (key, value) in [
        ("Label", "ohand"),
        ("ProtocolVersion", "2"),
        ("Request", "RSDCheckin"),
    ] {
        hello.insert(key.into(), value.into());
    }
    let mut text = Vec::new();
    plist::to_writer_xml(&mut text, &hello).map_err(io::Error::other)?;
    let length = (text.len() as u32).to_be_bytes();
    send(stream, &[&length[..], &text].concat()).await?;
    for _ in 0..2 {
        let length = stream.read_u32().await? as usize;
        if length > LARGEST_GREETING {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut answer = vec![0; length];
        stream.read_exact(&mut answer).await?;
        let answer: Dictionary = plist::from_bytes(&answer).map_err(io::Error::other)?;
        if answer.contains_key("Error") {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
    }
    Ok(())
}

/// Left on, the iPhone would keep sending while it is connected.
async fn switch_off(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    inbox: &mut Inbox,
    last: u32,
) -> io::Result<()> {
    let off = dtx::call(last + 1, SWITCH, false, false);
    send(stream, &[off, dtx::question(last + 2, SIGN)].concat()).await?;
    while let Some(message) = inbox.next(stream).await? {
        if message.answers(last + 2) {
            break;
        }
    }
    Ok(())
}

pub(super) async fn send(stream: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> io::Result<()> {
    timeout(SILENT, async {
        stream.write_all(bytes).await?;
        stream.flush().await
    })
    .await?
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use plist::Value;
    use tokio::{
        io::{DuplexStream, duplex},
        sync::mpsc,
        time::sleep,
    };

    use super::*;

    const NOTES: &str = "com.example.notes";
    const WEB: &str = "com.example.web";

    /// What the phone answers when it is asked.
    #[derive(Default)]
    struct Answers {
        list: HashMap<i64, Shown>,
        emoji: super::super::EmojiKeyboard,
        is_locked: bool,
        lists_asked: usize,
        /// From somebody else.
        last_list: Option<(Instant, HashMap<i64, Shown>)>,
        is_busy: bool,
        is_resting: bool,
    }

    #[derive(Clone)]
    struct Phone(Arc<Mutex<Answers>>);

    impl Phone {
        /// A list obtained directly by an input, before the listener refreshes its own.
        fn input_saw_keyboards(&self, pids: &[i64]) {
            self.answer_keyboards(KeyboardOrder::next(), pids);
        }

        async fn delayed_keyboards(&self, pids: &[i64]) {
            let asked = KeyboardOrder::next();
            sleep(Duration::from_millis(65)).await;
            self.answer_keyboards(asked, pids);
        }

        fn answer_keyboards(&self, asked: KeyboardOrder, pids: &[i64]) {
            let list: Vec<_> = pids
                .iter()
                .map(|&pid| {
                    Dictionary::from_iter([
                        ("pid", Value::from(pid)),
                        ("name", super::super::EMOJI_KEYBOARD.into()),
                        ("foregroundRunning", true.into()),
                    ])
                })
                .collect();
            self.0.lock().unwrap().emoji.record_input(asked, &list);
        }
    }

    impl Ask for Phone {
        async fn list(&self) -> Option<HashMap<i64, Shown>> {
            let list = {
                let mut phone = self.0.lock().unwrap();
                phone.lists_asked += 1;
                phone.list.clone()
            };
            sleep(Duration::from_millis(100)).await;
            Some(list)
        }

        async fn is_locked(&self) -> Option<bool> {
            Some(self.0.lock().unwrap().is_locked)
        }

        fn is_busy(&self) -> bool {
            self.0.lock().unwrap().is_busy
        }

        fn is_resting(&self) -> bool {
            self.0.lock().unwrap().is_resting
        }

        fn last_list(&self) -> Option<(Instant, HashMap<i64, Shown>)> {
            self.0.lock().unwrap().last_list.clone()
        }

        fn emoji_keyboard(&self, at: KeyboardOrder, update: EmojiUpdate) {
            self.0.lock().unwrap().emoji.record(at, update);
        }

        fn front(&self, shown: &HashMap<i64, Shown>) -> Front {
            super::super::front_among(shown.values(), &["InputUI".to_owned()])
        }
    }

    fn shown(name: &str, id: &str) -> Shown {
        Shown {
            name: name.into(),
            bundle_id: Some(id.into()),
            is_application: None,
            is_page: false,
        }
    }

    enum Do {
        Say(Vec<u8>),
        Next(IdentifierReply),
        Hush,
        Slow(Duration),
    }

    #[derive(Default)]
    enum IdentifierReply {
        #[default]
        Value,
        TouchFirst,
        Silent,
        Error,
        WrongLength,
    }

    fn check_identifier_request(message: &Received) {
        assert!(message.wants_reply);
        assert_eq!(message.channel, 0);
        assert_eq!(message.arguments.len(), 2);
        let element = Archive::open(&message.arguments[0]).unwrap();
        let attribute = Archive::open(&message.arguments[1]).unwrap();
        let field = |root: Item<'_>, kind: &str| {
            assert_eq!(root.entry("ObjectType").unwrap().text(), Some(kind));
        };
        let element = element.root().unwrap();
        let attribute = attribute.root().unwrap();
        field(element, "AXAuditElement_v1");
        field(attribute, "AXAuditElementAttribute_v1");
        let bytes = element
            .entry("Value")
            .unwrap()
            .entry("Value")
            .unwrap()
            .entry("PlatformElementValue_v1")
            .unwrap()
            .entry("Value")
            .unwrap();
        assert_eq!(bytes.bytes(), Some(&[60, 7][..]));
        let name = attribute
            .entry("Value")
            .unwrap()
            .entry("Value")
            .unwrap()
            .entry("AttributeNameValue_v1")
            .unwrap()
            .entry("Value")
            .unwrap();
        assert_eq!(name.text(), Some("Identifier"));
    }

    /// The service. What it is told to switch comes out of the receiver.
    async fn serve(
        mut stream: DuplexStream,
        mut orders: mpsc::UnboundedReceiver<Do>,
        switched: mpsc::UnboundedSender<bool>,
    ) {
        let length = stream.read_u32().await.unwrap();
        let mut hello = vec![0; length as usize];
        stream.read_exact(&mut hello).await.unwrap();
        let hello: Dictionary = plist::from_bytes(&hello).unwrap();
        assert_eq!(hello["Request"].as_string(), Some("RSDCheckin"));
        for request in ["RSDCheckin", "StartService"] {
            let mut text = Vec::new();
            let answer = Dictionary::from_iter([("Request", Value::from(request))]);
            plist::to_writer_xml(&mut text, &answer).unwrap();
            stream.write_u32(text.len() as u32).await.unwrap();
            stream.write_all(&text).await.unwrap();
        }
        let mut inbox = Inbox::default();
        let mut is_hushed = false;
        let mut slow = Duration::ZERO;
        let mut next = IdentifierReply::Value;
        loop {
            tokio::select! {
                message = inbox.next(&mut stream) => {
                    let Ok(Some(message)) = message else { return };
                    let method = Archive::open(&message.body).unwrap();
                    if method.root().and_then(Item::text) == Some(SWITCH) {
                        let on = plist::from_bytes::<Value>(&message.arguments[0]).unwrap();
                        let on = format!("{on:?}").contains("Boolean(true)");
                        switched.send(on).unwrap();
                    }
                    if method.root().and_then(Item::text) == Some("deviceElement:valueForAttribute:") {
                        check_identifier_request(&message);
                        let response = std::mem::take(&mut next);
                        if !is_hushed && !matches!(response, IdentifierReply::Silent) {
                            if matches!(response, IdentifierReply::TouchFirst) {
                                let touch = dtx::call(32, "hostInspectorMonitoredEventTypeChanged:", 1, false);
                                stream.write_all(&touch).await.unwrap();
                            }
                            let wrapped = super::super::focus::wrapped("passthrough", "StandardInputView;value:6,912");
                            let archive = dtx::call(1, "test", wrapped, false);
                            let body = Inbox::default().next(&mut &archive[..]).await.unwrap().unwrap();
                            let mut reply = dtx::tests::answer_with(&message, &body.arguments[0]);
                            if matches!(response, IdentifierReply::Error) {
                                reply[32..36].copy_from_slice(&4_u32.to_le_bytes());
                            }
                            let mut pieces = dtx::tests::in_pieces(&reply, 2);
                            if matches!(response, IdentifierReply::WrongLength) {
                                pieces[12] ^= 1;
                            }
                            stream.write_all(&pieces).await.unwrap();
                        }
                    } else if message.wants_reply && !is_hushed {
                        if !slow.is_zero() {
                            sleep(slow).await;
                        }
                        stream.write_all(&message.acknowledgement()).await.unwrap();
                    }
                }
                Some(order) = orders.recv() => match order {
                    Do::Say(bytes) => stream.write_all(&bytes).await.unwrap(),
                    Do::Next(response) => next = response,
                    Do::Hush => is_hushed = true,
                    Do::Slow(by) => slow = by,
                },
            }
        }
    }

    fn change(process: i64, id: &str, state: i64) -> Do {
        let about = Dictionary::from_iter([
            ("pid", Value::from(process)),
            ("state", state.into()),
            ("displayID", id.into()),
        ]);
        let wrapped = Dictionary::from_iter([
            ("ObjectType", Value::from("passthrough")),
            ("Value", about.into()),
        ]);
        Do::Say(dtx::call(70, CHANGED, wrapped, false))
    }

    struct Setup {
        phone: Phone,
        listener: Listener,
        orders: mpsc::UnboundedSender<Do>,
        switched: mpsc::UnboundedReceiver<bool>,
    }

    /// Listening to a phone with one app in front.
    async fn setup() -> Setup {
        let list = HashMap::from([
            (1, shown("SpringBoard", HOME_SCREEN)),
            (2, shown("InputUI", "com.apple.InputUI")),
            (3, shown("Notes", NOTES)),
        ]);
        let s = start(Answers {
            list,
            ..Answers::default()
        });
        assert_eq!(s.listener.front().await, None, "nothing is known yet");
        let mut heard = s.listener.heard().unwrap();
        heard.wait_for(Option::is_some).await.unwrap();
        s
    }

    fn start(answers: Answers) -> Setup {
        let phone = Phone(Arc::new(Mutex::new(answers)));
        let (ours, theirs) = duplex(1 << 16);
        let (orders, todo) = mpsc::unbounded_channel();
        let (tx, switched) = mpsc::unbounded_channel();
        tokio::spawn(serve(theirs, todo, tx));
        let listener = Listener::start(async { Ok(ours) }, phone.clone());
        Setup {
            phone,
            listener,
            orders,
            switched,
        }
    }

    impl Setup {
        fn front(&self) -> Front {
            let heard = self.listener.heard().unwrap();
            let heard = heard.borrow();
            heard.as_ref().unwrap().front.clone()
        }

        async fn hear(&self, order: Do) -> Front {
            self.orders.send(order).ok().unwrap();
            sleep(Duration::from_millis(1)).await;
            self.front()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn checks_join_the_next_beat_even_when_the_last_reply_took_more_than_a_period() {
        let s = setup().await;
        s.orders
            .send(Do::Slow(BEAT + Duration::from_millis(10)))
            .ok()
            .unwrap();
        sleep(Duration::from_secs(3)).await;
        for attempt in 1..=10 {
            assert!(
                s.listener.check().unwrap().await.is_some(),
                "attempt {attempt}"
            );
            sleep(Duration::from_millis(137)).await;
        }
    }

    fn app(id: &str) -> Front {
        Front::App(id.into())
    }

    fn picker_opens(pid: i64) -> Do {
        let picker = Dictionary::from_iter([
            ("pid", Value::from(pid)),
            ("state", IN_FRONT.into()),
            ("execName", super::super::EMOJI_KEYBOARD.into()),
        ]);
        Do::Say(dtx::call(70, CHANGED, picker, false))
    }

    #[tokio::test(start_paused = true)]
    async fn an_older_picker_leaving_does_not_discard_a_pending_keyboard_list() {
        let s = setup().await;
        s.hear(picker_opens(4)).await;
        tokio::join!(s.phone.delayed_keyboards(&[9]), async {
            sleep(Duration::from_millis(10)).await;
            s.hear(change(4, "", 4)).await;
        });
        assert!(s.phone.0.lock().unwrap().emoji.is_open());
        s.hear(change(9, "", 4)).await;
        assert!(!s.phone.0.lock().unwrap().emoji.is_open());
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_pending_keyboard_list_cannot_reopen_a_picker_that_left() {
        let s = setup().await;
        tokio::join!(s.phone.delayed_keyboards(&[9]), async {
            sleep(Duration::from_millis(10)).await;
            s.hear(change(9, "", 4)).await;
        });
        assert!(!s.phone.0.lock().unwrap().emoji.is_open());
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_pending_keyboard_list_respects_changes_in_the_same_clock_tick() {
        let s = setup().await;
        tokio::join!(biased; s.phone.delayed_keyboards(&[9]), async {
            // No clock advance between the request and the first notification.
            s.hear(change(9, "", 4)).await;
            s.hear(picker_opens(11)).await;
        });
        assert!(s.phone.0.lock().unwrap().emoji.is_open());
        s.hear(change(11, "", 4)).await;
        assert!(!s.phone.0.lock().unwrap().emoji.is_open());
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_pending_keyboard_list_keeps_the_last_change_for_each_picker() {
        let s = setup().await;
        tokio::join!(s.phone.delayed_keyboards(&[9, 10]), async {
            sleep(Duration::from_millis(10)).await;
            s.hear(change(9, "", 4)).await;
            s.hear(picker_opens(9)).await;
            s.hear(picker_opens(10)).await;
            s.hear(change(10, "", 4)).await;
            s.hear(picker_opens(11)).await;
        });
        s.hear(change(11, "", 4)).await;
        assert!(s.phone.0.lock().unwrap().emoji.is_open());
        s.hear(change(9, "", 4)).await;
        assert!(!s.phone.0.lock().unwrap().emoji.is_open());
        // A subsequent list can show the same process back in front.
        s.phone.input_saw_keyboards(&[10]);
        assert!(s.phone.0.lock().unwrap().emoji.is_open());
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_listener_reconciles_a_pending_keyboard_list_before_its_first_foreground() {
        let picker = Shown {
            name: super::super::EMOJI_KEYBOARD.into(),
            bundle_id: None,
            is_application: None,
            is_page: false,
        };
        let s = start(Answers {
            list: HashMap::from([(9, picker)]),
            ..Answers::default()
        });
        s.phone.input_saw_keyboards(&[4]);
        sleep(Duration::from_millis(10)).await;
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 1);
        s.orders.send(change(4, "", 4)).ok().unwrap();
        sleep(Duration::from_millis(100)).await;
        assert!(s.phone.0.lock().unwrap().emoji.is_open());
        assert!(s.listener.heard().unwrap().borrow().is_none());
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_old_keyboard_pid_leaving_cannot_clear_a_new_one() {
        let s = setup().await;
        s.hear(picker_opens(4)).await;
        s.phone.input_saw_keyboards(&[9]);
        s.hear(change(4, "", 4)).await;
        assert!(s.phone.0.lock().unwrap().emoji.is_open());
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_keyboard_pid_seen_only_by_an_input_can_leave() {
        let s = setup().await;
        s.phone.input_saw_keyboards(&[9]);
        assert!(s.phone.0.lock().unwrap().emoji.is_open());
        s.hear(change(9, "", 4)).await;
        assert!(!s.phone.0.lock().unwrap().emoji.is_open());
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_last_keyboard_pid_leaving_clears_the_guard() {
        let s = setup().await;
        s.phone.input_saw_keyboards(&[4, 9]);
        s.hear(change(4, "", 4)).await;
        assert!(s.phone.0.lock().unwrap().emoji.is_open());
        s.hear(change(9, "", 4)).await;
        assert!(!s.phone.0.lock().unwrap().emoji.is_open());
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_old_list_cannot_change_the_keyboard_seen_by_an_input() {
        let s = setup().await;
        let open = || s.phone.0.lock().unwrap().emoji.is_open();
        s.hear(picker_opens(4)).await;
        assert!(open());
        // An input gets a newer list. The listener still has the picker.
        s.phone.input_saw_keyboards(&[]);
        sleep(BEAT * 2).await;
        s.hear(change(5, WEB, IN_FRONT)).await;
        assert!(!open());
        s.hear(change(4, "", 4)).await;
        // The other direction matters too. No letters may go to the picker.
        s.phone.input_saw_keyboards(&[9]);
        sleep(BEAT * 2).await;
        s.hear(change(5, WEB, 4)).await;
        assert!(open());
        // A fresh list from the listener can clear it.
        sleep(COMPARE + BEAT).await;
        assert!(!open());
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_list_cannot_overwrite_a_newer_keyboard_observation() {
        let s = start(Answers::default());
        let mut heard = s.listener.heard().unwrap();
        sleep(Duration::from_millis(50)).await;
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 1);
        s.phone.input_saw_keyboards(&[9]);
        heard.wait_for(Option::is_some).await.unwrap();
        assert!(s.phone.0.lock().unwrap().emoji.is_open());
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn springboard_before_the_first_list_is_home_and_never_a_verified_screen() {
        let mut s = start(Answers {
            is_busy: true,
            ..Answers::default()
        });
        assert_eq!(s.switched.recv().await, Some(true));
        s.orders
            .send(change(1, HOME_SCREEN, IN_FRONT))
            .ok()
            .unwrap();
        sleep(Duration::from_millis(2)).await;
        let home = s.listener.revision();
        assert_eq!(home.last.as_deref(), Some(&Front::Home));
        assert!(home.provisional && home.screen.is_none());
        s.orders.send(change(3, NOTES, IN_FRONT)).ok().unwrap();
        sleep(Duration::from_millis(2)).await;
        let now = s.listener.revision();
        assert_eq!(now.last.as_deref(), Some(&app(NOTES)));
        assert!(now.provisional && now.screen.is_none());
        assert!(s.listener.heard().unwrap().borrow().is_none());
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_list_waits_for_an_app_switch_to_settle() {
        let mut s = start(Answers {
            is_busy: true,
            list: HashMap::from([
                (1, shown("SpringBoard", HOME_SCREEN)),
                (3, shown("Notes", NOTES)),
            ]),
            ..Answers::default()
        });
        assert_eq!(s.switched.recv().await, Some(true));
        s.orders.send(change(4, WEB, 8)).ok().unwrap();
        sleep(Duration::from_millis(2)).await;
        assert!(s.listener.log.revision().provisional);
        s.phone.0.lock().unwrap().is_busy = false;
        // The process list still names the departing app for a second.
        sleep(AFTER_CHANGE / 2).await;
        s.phone.0.lock().unwrap().list = HashMap::from([
            (1, shown("SpringBoard", HOME_SCREEN)),
            (4, shown("Web", WEB)),
        ]);
        let during = s.listener.log.revision();
        sleep(AFTER_CHANGE).await;
        let after = s.listener.front().await;
        sleep(Duration::from_secs(12)).await;
        assert_eq!(s.listener.front().await, Some(app(WEB)));
        assert_eq!(after, Some(app(WEB)));
        assert!(during.screen.is_none());
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 1);
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn before_the_first_list_even_an_unrelated_departure_can_pause_typing() {
        let mut s = start(Answers {
            is_busy: true,
            list: HashMap::from([
                (1, shown("SpringBoard", HOME_SCREEN)),
                (3, shown("Notes", NOTES)),
            ]),
            ..Answers::default()
        });
        assert_eq!(s.switched.recv().await, Some(true));
        let mut heard = s.listener.heard().unwrap();
        let before = s.listener.log.revision();
        s.orders.send(change(3, NOTES, 8)).ok().unwrap();
        sleep(Duration::from_millis(2)).await;
        let first = s.listener.log.revision();
        assert_eq!(first.gaps, before.gaps);
        assert_eq!(first.last.as_deref(), Some(&app(NOTES)));
        s.orders.send(change(4, WEB, 4)).ok().unwrap();
        sleep(Duration::from_millis(2)).await;
        assert!(heard.borrow().is_none());
        s.phone.0.lock().unwrap().is_busy = false;
        heard.wait_for(Option::is_some).await.unwrap();
        assert_eq!(s.front(), app(NOTES));
        assert_eq!(s.listener.log.revision().gaps, first.gaps + 1);
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_app_that_comes_or_goes_is_known_at_once() {
        let mut s = setup().await;
        assert_eq!(s.switched.recv().await, Some(true));
        assert_eq!(s.front(), app(NOTES));
        // The new one may come before the old one has left.
        assert!(matches!(s.hear(change(4, WEB, 8)).await, Front::Unclear(_)));
        assert_eq!(s.hear(change(3, NOTES, 4)).await, app(WEB));
        assert_eq!(s.hear(change(1, HOME_SCREEN, 8)).await, app(WEB));
        assert_eq!(s.hear(change(4, WEB, 4)).await, Front::Home);
        assert_eq!(s.hear(change(1, HOME_SCREEN, 4)).await, Front::Home);
        assert_eq!(s.hear(change(3, NOTES, 8)).await, app(NOTES));
        // A process that serves the system does not count.
        assert_eq!(s.hear(change(9, "com.apple.InputUI", 8)).await, app(NOTES));
        assert_eq!(s.listener.front().await, Some(app(NOTES)));
        s.listener.stop().await;
        assert_eq!(s.switched.recv().await, Some(false));
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_lasts_from_its_first_message_until_there_are_no_more() {
        let s = setup().await;
        let moving = || {
            let heard = s.listener.heard().unwrap();
            let heard = heard.borrow();
            heard.as_ref().unwrap().moving_since
        };
        assert_eq!(moving(), None);
        // On the way Home, a widget comes first and the app leaves last.
        let began = Instant::now();
        let widget = "com.apple.chrono.WidgetRenderer-Default";
        assert_eq!(s.hear(change(7, widget, 8)).await, app(NOTES));
        assert_eq!(moving(), Some(began));
        sleep(Duration::from_millis(760)).await;
        assert_eq!(moving(), Some(began));
        assert_eq!(s.hear(change(3, NOTES, 4)).await, Front::Home);
        sleep(OVER - BEAT).await;
        assert_eq!(moving(), Some(began));
        sleep(BEAT * 3).await;
        assert_eq!(moving(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_sign_of_life_comes_often_and_an_answer_is_never_older_than_its_question() {
        let s = setup().await;
        for _ in 0..20 {
            sleep(Duration::from_millis(130)).await;
            let heard = s.listener.heard().unwrap();
            let asked = heard.borrow().as_ref().unwrap().asked;
            assert!(asked.elapsed() <= BEAT * 2, "{:?}", asked.elapsed());
            let now = Instant::now();
            assert_eq!(s.listener.front().await, Some(app(NOTES)));
            assert!(heard.borrow().as_ref().unwrap().asked >= now);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_latest_question_after_closure_can_confirm_a_touch() {
        let mut s = setup().await;
        assert!(s.listener.question_after_end().is_none());
        s.orders.send(Do::Hush).ok().unwrap();
        assert_eq!(s.listener.front().await, None);
        let first = s.listener.question_after_end().unwrap();
        let second = s.listener.question_after_end().unwrap();
        first.set((Instant::now(), app(NOTES))).unwrap();
        assert!(s.listener.revision().after_end.unwrap().get().is_none());
        second.set((Instant::now(), app(NOTES))).unwrap();
        let closed = s.listener.revision();
        assert!(closed.unclear);
        assert_eq!(closed.after_end.unwrap().get().unwrap().1, app(NOTES));
    }

    #[tokio::test(start_paused = true)]
    async fn silence_ends_it_instead_of_looking_like_no_change() {
        let s = setup().await;
        let before = s.listener.revision();
        s.orders.send(Do::Hush).ok().unwrap();
        let heard = s.listener.heard().unwrap();
        let last = heard.borrow().as_ref().unwrap().asked;
        assert_eq!(s.listener.front().await, None);
        assert!(last.elapsed() <= SILENT + BEAT * 2);
        assert!(s.listener.heard().is_none() && heard.has_changed().is_err());
        let closed = s.listener.revision();
        assert!(closed.unclear && closed.doubts > before.doubts);
        assert!(s.listener.is_live());
        // It still tries to switch the notifications off, but not for long.
        sleep(END + Duration::from_millis(1)).await;
        assert!(!s.listener.is_live());
        let after = s.listener.revision();
        assert_eq!(before.source, after.source);
        assert_eq!(after.doubts, closed.doubts);
    }

    #[tokio::test(start_paused = true)]
    async fn reading_an_identifier_shares_the_live_monitor_and_never_moves_focus() {
        let s = setup().await;
        let before = s.listener.revision().epoch();
        assert_eq!(
            s.listener.identifier(&[60, 7]).await.as_deref(),
            Some("StandardInputView;value:6,912")
        );
        assert_eq!(s.listener.revision().epoch(), before);
        assert_eq!(s.listener.check().unwrap().await, Some(app(NOTES)));
        s.orders.send(Do::Hush).ok().unwrap();
        sleep(Duration::from_millis(1)).await;
        let touch = dtx::call(32, "hostInspectorMonitoredEventTypeChanged:", 1, false);
        let (answer, _) = tokio::join!(s.listener.identifier(&[60, 7]), async {
            sleep(Duration::from_millis(10)).await;
            s.hear(Do::Say(touch)).await
        });
        assert_eq!(answer, None);
        assert_ne!(s.listener.revision().epoch(), before);
    }

    #[tokio::test(start_paused = true)]
    async fn display_query_preserves_a_touch_before_the_reply() {
        let s = setup().await;
        s.hear(Do::Next(IdentifierReply::TouchFirst)).await;
        assert_eq!(s.listener.identifier(&[60, 7]).await, None);
        assert!(s.listener.revision().screen.is_none());
        assert!(s.listener.check().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn display_query_timeout_does_not_hide_the_next_app() {
        let s = setup().await;
        s.hear(Do::Next(IdentifierReply::Silent)).await;
        assert_eq!(s.listener.identifier(&[60, 7]).await, None);
        {
            let mut phone = s.phone.0.lock().unwrap();
            phone.list.remove(&3);
            phone.list.insert(4, shown("Web", WEB));
        }
        s.hear(change(4, WEB, 8)).await;
        s.hear(change(3, NOTES, 4)).await;
        sleep(AFTER_CHANGE + BEAT * 2).await;
        assert_eq!(s.listener.check().unwrap().await, Some(app(WEB)));
    }

    #[tokio::test(start_paused = true)]
    async fn display_query_fragmented_error_keeps_the_monitor_alive() {
        let s = setup().await;
        for response in [IdentifierReply::Error, IdentifierReply::WrongLength] {
            s.hear(Do::Next(response)).await;
            assert_eq!(s.listener.identifier(&[60, 7]).await, None);
            assert_eq!(s.listener.check().unwrap().await, Some(app(NOTES)));
        }
        assert_eq!(
            s.listener.identifier(&[60, 7]).await.as_deref(),
            Some("StandardInputView;value:6,912")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn active_checks_reuse_the_baseline_until_an_app_event() {
        let s = setup().await;
        let first = s.listener.revision().screen.unwrap();
        for _ in 0..30 {
            sleep(BEAT).await;
            let start = Instant::now();
            assert_eq!(s.listener.check().unwrap().await, Some(app(NOTES)));
            assert!(start.elapsed() < BEAT);
        }
        let comparisons = s.phone.0.lock().unwrap().lists_asked;
        assert_eq!(comparisons, 1);
        assert_eq!(s.listener.revision().screen, Some(first));
        let pending = s.listener.check().unwrap();
        let layout = dtx::call(30, "hostInspectorNotificationReceived:", "layout", false);
        s.hear(Do::Say(layout)).await;
        assert_ne!(s.listener.revision().screen, Some(first));
        assert_eq!(
            pending.await,
            None,
            "a new layout invalidates the old check"
        );
        assert_eq!(s.listener.check().unwrap().await, Some(app(NOTES)));
        let pending = s.listener.check().unwrap();
        s.hear(change(3, NOTES, 4)).await;
        s.hear(change(3, NOTES, 8)).await;
        assert_eq!(pending.await, None);
        assert!(s.listener.check().is_none());
        assert!(s.listener.revision().screen.is_none());
        sleep(AFTER_CHANGE + BEAT * 2).await;
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, comparisons + 1);
        assert_eq!(s.listener.check().unwrap().await, Some(app(NOTES)));
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn webkit_and_sleeping_apps_leave_the_same_foreground_ready_for_input() {
        let s = setup().await;
        let before = s.listener.revision();
        let mut web_changes = before.web_changes;
        for (pid, id, state) in [
            (5, "COM.APPLE.WEBKIT.WEBCONTENT", 8),
            (5, "com.apple.WebKit.WebContent", 4),
            (5, "com.apple.WebKit.WebContent", 4),
            (5, "com.apple.WebKit.WebContent", 2),
            (5, "com.apple.WebKit.WebContent", 1),
            (6, "COM.APPLE.WEBKIT.NETWORKING", 8),
            (6, "com.apple.WebKit.Networking", 2),
            (7, "com.apple.WebKit.GPU", 1),
            (8, "com.apple.mobilesafari", 2),
            (8, "com.apple.mobilesafari", 1),
        ] {
            assert_eq!(s.hear(change(pid, id, state)).await, app(NOTES));
            let now = s.listener.revision();
            web_changes += u64::from(pid == 5);
            assert_eq!(now.web_changes, web_changes, "{id} {state}");
            assert_eq!(now.app_changes, before.app_changes, "{id} {state}");
            assert_eq!(now.last_interruption, before.last_interruption);
            assert_eq!(now.screen, before.screen);
            assert_eq!(s.listener.check().unwrap().await, Some(app(NOTES)));
        }
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 1);
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_late_state_needs_a_known_other_app_and_cannot_hide_a_protected_exit() {
        for (pid, id, state) in [
            (3, NOTES, 4),
            (3, NOTES, 2),
            (5, "COM.EXAMPLE.NOTES", 1),
            (5, WEB, 8),
            (5, WEB, 4),
            (5, WEB, 2),
            (5, WEB, 1),
            (5, "", 2),
            (3, "com.apple.WebKit.GPU", 2),
            (5, "com.apple.WebKit.GPU.extra", 8),
            (5, "com.example.other", 4),
            (5, "com.example.other", 0),
        ] {
            let s = setup().await;
            s.listener.log.protect_apps(Arc::from([WEB.to_uppercase()]));
            let before = s.listener.revision();
            s.hear(change(pid, id, state)).await;
            let after = s.listener.revision();
            assert!(after.last_interruption > before.app_changes, "{id} {state}");
            assert!(s.listener.check().is_none());
            s.listener.stop().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_listed_web_process_can_leave_by_pid_and_executable_name() {
        let page = "com.apple.WebKit.WebContent";
        for (pid, name, veto) in [(4, page, false), (5, page, true), (4, "Other", true)] {
            let s = setup().await;
            let process = Dictionary::from_iter([
                ("name", Value::from(page)),
                ("isApplication", false.into()),
                (
                    "realAppName",
                    "/System/Library/ExtensionKit/Extensions/WebContentExtension.appex/WebContent"
                        .into(),
                ),
            ]);
            s.phone
                .0
                .lock()
                .unwrap()
                .list
                .insert(4, super::super::shown_from(&process));
            s.hear(change(3, NOTES, IN_FRONT)).await;
            sleep(AFTER_CHANGE + BEAT * 2).await;
            let before = s.listener.revision();
            let left = Dictionary::from_iter([
                ("pid", Value::from(pid)),
                ("state", 4.into()),
                ("execName", name.into()),
            ]);
            assert_eq!(
                s.hear(Do::Say(dtx::call(71, CHANGED, left, false))).await,
                app(NOTES)
            );
            let now = s.listener.revision();
            assert!(now.screen.is_none());
            assert_eq!(now.last_interruption > before.app_changes, veto);
            s.listener.stop().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_sticker_picker_departure_without_an_arrival_is_keyboard_news() {
        let s = setup().await;
        let before = s.listener.revision();
        let picker = "com.apple.StickerKit.StickerPickerService";
        assert_eq!(s.hear(change(9, picker, 4)).await, app(NOTES));
        let left = s.listener.revision();
        assert_eq!(left.last_interruption, before.last_interruption);
        assert_eq!(left.app_changes, before.app_changes);
        assert_eq!(left.keyboard_changes, before.keyboard_changes + 1);
        assert_ne!(left.screen, before.screen);
        assert_eq!(
            s.hear(change(9, &picker.to_uppercase(), IN_FRONT)).await,
            app(NOTES)
        );
        assert!(s.phone.0.lock().unwrap().emoji.is_open());
        assert_eq!(s.hear(change(9, picker, 4)).await, app(NOTES));
        assert!(!s.phone.0.lock().unwrap().emoji.is_open());
        assert_eq!(s.listener.revision().app_changes, before.app_changes);
        for id in [
            "com.apple.StickerKit.StickerPickerService.other",
            "example.StickerPickerService",
        ] {
            let before = s.listener.revision();
            s.hear(change(9, id, 4)).await;
            assert!(s.listener.revision().last_interruption > before.app_changes);
        }
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn keyboard_processes_have_the_same_identity_in_notifications_and_full_lists() {
        let s = setup().await;
        let before = s.listener.revision();
        for (pid, name, id) in [
            (5, "InputUI", "com.apple.inputui"),
            (
                6,
                "AccessibilityUIServer",
                "com.apple.accessibilityuiserver",
            ),
        ] {
            s.phone.0.lock().unwrap().list.insert(pid, shown(name, id));
            assert_eq!(s.hear(change(pid, id, IN_FRONT)).await, app(NOTES));
        }
        let during = s.listener.revision();
        assert_eq!(during.app_changes, before.app_changes);
        assert_eq!(during.keyboard_changes, before.keyboard_changes + 1);
        assert_ne!(during.screen, before.screen);
        // A layout change alone must not request another process list.
        // A repeated app arrival asks for one with both helpers still present.
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 1);
        assert_eq!(s.hear(change(3, NOTES, IN_FRONT)).await, app(NOTES));
        sleep(AFTER_CHANGE + BEAT * 2).await;
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 2);
        assert_eq!(s.front(), app(NOTES));
        let after = s.listener.revision();
        assert!(after.screen.is_some());
        assert_eq!(after.last_interruption, before.last_interruption);

        // Neither a matching name nor a bundle prefix identifies system UI.
        s.phone
            .0
            .lock()
            .unwrap()
            .list
            .insert(7, shown("InputUI", "com.apple.InputUI.other"));
        s.hear(change(3, NOTES, IN_FRONT)).await;
        sleep(AFTER_CHANGE + BEAT * 2).await;
        assert!(matches!(s.front(), Front::Unclear(_)));
        assert!(s.listener.revision().last_interruption > after.app_changes);
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn unclear_lists_back_off_and_recover_without_an_app_event() {
        let s = start(Answers {
            list: HashMap::from([
                (1, shown("SpringBoard", HOME_SCREEN)),
                (3, shown("Notes", NOTES)),
                (4, shown("Web", WEB)),
            ]),
            ..Answers::default()
        });
        sleep(BEAT).await;
        assert!(matches!(s.front(), Front::Unclear(_)));
        let epoch = s.listener.revision().epoch();
        sleep(BEAT * 6).await;
        assert_eq!(s.listener.revision().epoch(), epoch);
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 3);
        s.phone.0.lock().unwrap().list.remove(&4);
        sleep(BEAT * 6).await;
        assert_eq!(s.front(), app(NOTES));
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 4);
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_app_in_a_list_alone_interrupts_typing() {
        let s = setup().await;
        let before = s.listener.revision();
        // A repeated Notes notification requests a list. No individual
        // arrival or departure notification ever names the other app.
        s.phone.0.lock().unwrap().list.insert(4, shown("Web", WEB));
        s.hear(change(3, NOTES, IN_FRONT)).await;
        sleep(AFTER_CHANGE + BEAT * 2).await;
        assert!(matches!(s.front(), Front::Unclear(_)));
        let interrupted = s.listener.revision().last_interruption;
        assert!(interrupted > before.app_changes);

        s.phone.0.lock().unwrap().list.remove(&4);
        s.hear(change(3, NOTES, IN_FRONT)).await;
        sleep(AFTER_CHANGE + BEAT * 2).await;
        assert_eq!(s.front(), app(NOTES));
        assert!(s.listener.revision().last_interruption >= interrupted);
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn keyboard_notifications_cannot_erase_an_app_or_touch_interruption() {
        let s = setup().await;
        let before = s.listener.revision();
        assert_eq!(s.hear(change(3, NOTES, IN_FRONT)).await, app(NOTES));
        assert_eq!(s.hear(picker_opens(9)).await, app(NOTES));
        assert_eq!(s.hear(change(9, "", 4)).await, app(NOTES));
        let now = s.listener.revision();
        assert!(now.app_changes > before.app_changes && now.screen.is_none());
        assert_eq!(now.last_interruption, before.last_interruption);

        // The aggregate never names the second app. Its raw arrival
        // must still stop input, even after another matching arrival.
        assert!(matches!(
            s.hear(change(4, WEB, IN_FRONT)).await,
            Front::Unclear(_)
        ));
        let arrived = s.listener.revision();
        assert!(arrived.last_interruption > now.app_changes);
        assert_eq!(s.hear(change(4, WEB, 4)).await, app(NOTES));
        let left = s.listener.revision();
        assert!(left.last_interruption > arrived.app_changes);
        s.hear(change(3, NOTES, IN_FRONT)).await;
        assert_eq!(
            s.listener.revision().last_interruption,
            left.last_interruption
        );
        let touch = dtx::call(32, "hostInspectorMonitoredEventTypeChanged:", 1, false);
        s.hear(Do::Say(touch)).await;
        assert!(s.listener.revision().last_interruption > left.app_changes);
        assert_eq!(
            s.listener.revision().interruption.timing(),
            "typing interrupted by possible touch"
        );
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_possible_owner_touch_requires_a_new_baseline() {
        let s = setup().await;
        let first = s.listener.revision().screen.unwrap();
        let touch = dtx::call(32, "hostInspectorMonitoredEventTypeChanged:", 1, false);
        s.hear(Do::Say(touch)).await;
        assert!(s.listener.revision().screen.is_none());
        assert!(s.listener.check().is_none());
        sleep(AFTER_CHANGE + BEAT * 2).await;
        assert_ne!(s.listener.revision().screen.unwrap(), first);
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 2);
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_departure_is_invisible_until_a_new_baseline() {
        let s = setup().await;
        s.phone.0.lock().unwrap().list.remove(&3);
        for _ in 0..24 {
            if let Some(check) = s.listener.check() {
                let _ = check.await;
            }
            sleep(BEAT).await;
        }
        assert_eq!(s.front(), app(NOTES));
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 1);
        s.hear(change(3, NOTES, 4)).await;
        sleep(AFTER_CHANGE + BEAT * 2).await;
        assert_eq!(s.front(), Front::Home);
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 2);
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_resumed_heartbeat_cannot_revive_a_snapshot_across_a_gap() {
        let s = setup().await;
        let before = s.listener.revision();
        tokio::time::advance(BEAT * 4).await;
        sleep(Duration::from_millis(1)).await;
        assert!(s.listener.revision().screen.is_none());
        assert_eq!(s.listener.revision().gaps, before.gaps + 1);
        assert!(s.listener.check().is_none());
        sleep(AFTER_CHANGE + BEAT * 2).await;
        let current = s.listener.revision().screen.unwrap();
        assert_ne!(before.screen.unwrap(), current);
        s.listener.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_lock_or_missing_beat_never_confirms_the_previous_app() {
        for lock in [false, true] {
            let s = setup().await;
            let check = s.listener.check().unwrap();
            if lock {
                s.phone.0.lock().unwrap().is_locked = true;
            } else {
                s.orders.send(Do::Hush).ok().unwrap();
                sleep(Duration::from_millis(1)).await;
            }
            assert_eq!(check.await, None);
            if lock {
                assert_eq!(s.front(), Front::Locked);
                assert!(s.listener.revision().screen.is_none());
            }
            s.listener.stop().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn unlock_requires_a_new_list_even_without_an_app_event() {
        let s = setup().await;
        s.phone.0.lock().unwrap().is_locked = true;
        assert_eq!(s.listener.front().await, Some(Front::Locked));
        sleep(Duration::from_millis(1)).await;
        s.phone.0.lock().unwrap().is_locked = false;
        assert_eq!(s.listener.front().await, Some(app(NOTES)));
        // The app ended, and no message said so.
        s.phone.0.lock().unwrap().list.remove(&3);
        sleep(COMPARE + BEAT * 2).await;
        assert_eq!(s.front(), Front::Home);
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_that_an_input_got_saves_another_one() {
        let s = setup().await;
        let asked = || s.phone.0.lock().unwrap().lists_asked;
        sleep(AFTER_CHANGE + BEAT * 2).await;
        let before = asked();
        // An event requires a list. A recent direct answer suffices.
        s.hear(change(3, NOTES, 4)).await;
        sleep(AFTER_CHANGE - BEAT).await;
        s.phone.0.lock().unwrap().is_busy = true;
        sleep(BEAT * 2).await;
        let mut list = s.phone.0.lock().unwrap().list.clone();
        list.remove(&3);
        s.phone.0.lock().unwrap().last_list = Some((Instant::now(), list));
        sleep(BEAT * 5).await;
        assert_eq!((s.front(), asked()), (Front::Home, before));
        // An old list cannot satisfy a second change while an input is asking.
        s.hear(change(3, NOTES, 8)).await;
        sleep(COMPARE * 2).await;
        assert_eq!(asked(), before);
        s.phone.0.lock().unwrap().is_busy = false;
        sleep(BEAT * 3).await;
        assert_eq!((s.front(), asked()), (app(NOTES), before + 1));
        // One from before a change does not undo it.
        let old = (Instant::now(), s.phone.0.lock().unwrap().list.clone());
        s.phone.0.lock().unwrap().last_list = Some(old);
        s.hear(change(4, WEB, 8)).await;
        s.hear(change(3, NOTES, 4)).await;
        sleep(COMPARE).await;
        assert_eq!(s.front(), app(NOTES), "the phone's list, asked again");
        assert_eq!(asked(), before + 2);
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_post_arrival_list_and_beat_can_settle_a_launch_early() {
        for case in ["new", "old", "different", "left", "helper", "unknown"] {
            let mut s = start(Answers {
                is_busy: true,
                ..Answers::default()
            });
            assert_eq!(s.switched.recv().await, Some(true));
            sleep(BEAT * 2).await;
            let old = Instant::now();
            s.orders.send(change(4, WEB, IN_FRONT)).ok().unwrap();
            sleep(Duration::from_millis(5)).await;
            // News about something else does not take the arrival back.
            match case {
                "helper" => {
                    let helper = "com.apple.AccessibilityUIServer";
                    s.orders.send(change(8, helper, IN_FRONT)).ok().unwrap();
                    s.orders.send(change(1, HOME_SCREEN, 4)).ok().unwrap();
                }
                "unknown" => s.orders.send(change(8, "", IN_FRONT)).ok().unwrap(),
                _ => (),
            }
            sleep(Duration::from_millis(5)).await;
            let during = s.listener.revision();
            assert!(during.screen.is_none());
            let asked = if case == "old" { old } else { Instant::now() };
            let mut list = match case {
                "different" => HashMap::from([(3, shown("Notes", NOTES))]),
                _ => HashMap::from([(4, shown("Web", WEB))]),
            };
            list.insert(1, shown("SpringBoard", HOME_SCREEN));
            if case == "left" {
                s.orders.send(change(4, WEB, 4)).ok().unwrap();
            }
            s.phone.0.lock().unwrap().last_list = Some((asked, list));
            sleep(BEAT * 2).await;
            let now = s.listener.revision();
            let settles = matches!(case, "new" | "helper");
            assert_eq!(now.screen.is_some(), settles, "{case}");
            if settles {
                assert_eq!(s.front(), app(WEB));
                assert_eq!(now.app_changes, during.app_changes);
                assert!(
                    s.listener
                        .heard()
                        .unwrap()
                        .borrow()
                        .as_ref()
                        .unwrap()
                        .moving_since
                        .is_none()
                );
            }
            assert_eq!(s.phone.0.lock().unwrap().lists_asked, 0);
            s.listener.stop().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_list_may_come_from_an_input_too() {
        let list = HashMap::from([
            (1, shown("SpringBoard", HOME_SCREEN)),
            (3, shown("Notes", NOTES)),
        ]);
        // An app that came before the notifications were on may be missing.
        let early = Some((Instant::now(), HashMap::new()));
        sleep(Duration::from_millis(1)).await;
        let s = start(Answers {
            list: list.clone(),
            last_list: early,
            is_busy: true,
            ..Answers::default()
        });
        sleep(BEAT * 4).await;
        assert!(s.listener.heard().unwrap().borrow().is_none());
        s.phone.0.lock().unwrap().last_list = Some((Instant::now(), list));
        sleep(BEAT * 2).await;
        assert_eq!(s.front(), app(NOTES));
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_new_list_can_confirm_a_return_to_the_cached_app() {
        let s = setup().await;
        s.phone.0.lock().unwrap().is_busy = true;
        let log = &s.listener.log;
        log.answered(Some(&app(WEB)));
        let before = log.revision();
        sleep(BEAT * 2).await;
        let heartbeat = log.revision();
        assert!(heartbeat.observed > before.observed);
        assert_eq!(heartbeat.app_changes, before.app_changes);
        assert!(heartbeat.screen.is_none());

        s.phone.0.lock().unwrap().is_busy = false;
        sleep(BEAT * 3).await;
        assert_eq!(s.front(), app(NOTES));
        assert!(log.revision().app_changes > before.app_changes);
    }

    #[tokio::test(start_paused = true)]
    async fn a_healthy_listener_never_polls_for_another_list() {
        let s = setup().await;
        sleep(COMPARE * 3).await;
        assert_eq!(s.front(), app(NOTES));
        assert_eq!(s.phone.0.lock().unwrap().lists_asked, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_waits_long_for_a_list_that_never_comes() {
        struct Silent(Arc<tokio::sync::Mutex<()>>);

        impl Ask for Silent {
            async fn list(&self) -> Option<HashMap<i64, Shown>> {
                let _turn = self.0.lock().await;
                std::future::pending().await
            }

            async fn is_locked(&self) -> Option<bool> {
                Some(false)
            }

            fn front(&self, _: &HashMap<i64, Shown>) -> Front {
                Front::Home
            }
        }

        let turn = Arc::new(tokio::sync::Mutex::new(()));
        let (ours, theirs) = duplex(1 << 16);
        let (_orders, todo) = mpsc::unbounded_channel();
        let (tx, mut switched) = mpsc::unbounded_channel();
        tokio::spawn(serve(theirs, todo, tx));
        let listener = Listener::start(async { Ok(ours) }, Silent(turn.clone()));
        sleep(BEAT * 2).await;
        assert!(turn.try_lock().is_err());
        assert!(timeout(LIST, turn.lock()).await.is_ok());
        // Whoever listened has to ask in another way from now on.
        assert!(listener.heard().is_none());
        // The phone does not go on telling nobody.
        assert_eq!(switched.recv().await, Some(true));
        assert_eq!(switched.recv().await, Some(false));
    }

    #[tokio::test(start_paused = true)]
    async fn while_the_phone_rests_it_ends_instead_of_going_on_without_a_list() {
        let mut s = setup().await;
        sleep(AFTER_CHANGE + BEAT * 3).await;
        let asked = || s.phone.0.lock().unwrap().lists_asked;
        let before = asked();
        s.phone.0.lock().unwrap().is_resting = true;
        sleep(COMPARE).await;
        assert_eq!(s.front(), app(NOTES));
        s.hear(change(3, NOTES, 4)).await;
        sleep(AFTER_CHANGE + BEAT * 2).await;
        assert!(s.listener.heard().is_none());
        assert_eq!(asked(), before);
        assert_eq!(s.switched.recv().await, Some(true));
        assert_eq!(s.switched.recv().await, Some(false));
    }

    #[tokio::test(start_paused = true)]
    async fn a_list_from_around_a_change_does_not_undo_it() {
        let s = setup().await;
        // The list keeps the old state for a while.
        sleep(AFTER_CHANGE + BEAT * 2).await;
        sleep(COMPARE - BEAT).await;
        s.hear(change(4, WEB, 8)).await;
        assert_eq!(s.hear(change(3, NOTES, 4)).await, app(WEB));
        sleep(AFTER_CHANGE - BEAT * 2).await;
        assert_eq!(
            (s.front(), s.phone.0.lock().unwrap().lists_asked),
            (app(WEB), 1)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_change_nobody_can_read_the_list_decides() {
        let s = setup().await;
        let odd = dtx::call(70, CHANGED, "something else", false);
        assert!(matches!(s.hear(Do::Say(odd)).await, Front::Unclear(_)));
        assert_eq!(s.listener.front().await, None);
        sleep(AFTER_CHANGE / 2).await;
        assert!(matches!(s.front(), Front::Unclear(_)));
        sleep(AFTER_CHANGE).await;
        assert_eq!(s.front(), app(NOTES));
    }

    #[tokio::test(start_paused = true)]
    async fn a_service_that_refuses_only_ends_the_listening() {
        let (ours, theirs) = duplex(1 << 10);
        drop(theirs);
        let phone = Phone(Arc::default());
        let listener = Listener::start(async { Ok(ours) }, phone);
        sleep(Duration::from_millis(10)).await;
        assert_eq!(listener.front().await, None);
        assert!(listener.heard().is_none());
        listener.stop().await;
    }
}
