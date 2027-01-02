//! The commands of the person at this computer, in the same queue as the agents.
//!
//! They keep the rules and the answers that they have without the server, so a
//! [`Session`](crate::cli::session::Session) carries them out. Unlike an agent, a
//! command that leaves stops its input.

use super::*;
use crate::aloud::warn;
use crate::cli::{
    answer::{Answer as Told, Ending, Move as Step, Request, Why},
    checks,
    keeper::{TELLS, interrupted, waits_for},
    logins,
    reason::Code,
    rules::Rules,
    session::{For, batch_time, until_connected},
    setup::words::{Line, Words},
};

/// No connection of an agent has this ID.
const ID: &str = "-";
const NAME: &str = "commands";
/// The tool of the agents.
const LOGIN: &str = "iphone_login";
const TOO_MANY_LOGIN_CHECKS: &str = "logins were checked too often in the last 10 minutes, so nothing was checked. \
                               The login itself checks everything";
/// Turning the screen off has places of its own.
const LOCKING: &str = "-lock";
/// Telling a command that it has its turn takes no time, unless it is suspended.
const HEARING: Duration = Duration::from_secs(1);

pub(in crate::serve) fn caller() -> Caller {
    Caller {
        connection: ID.into(),
        app: NAME.into(),
    }
}

/// What a command hears before its answer.
pub(in crate::serve) enum News {
    /// For the person at the terminal.
    Say(String),
    /// From here on it may have an effect. Nothing begins before this is confirmed,
    /// because a command that has not heard it asks again when the server is killed.
    Starts(oneshot::Sender<()>),
}

/// A command as it comes in.
pub(in crate::serve) struct Coming {
    pub request: Request,
    /// They know how often the owner had taken control when it came.
    pub rules: Rules,
    pub asked: u64,
    /// It came with `--timing`.
    pub is_timed: bool,
    pub news: mpsc::UnboundedSender<News>,
    /// Cancelled when the command has ended.
    pub left: CancellationToken,
    /// It is a login for this agent or a check of one, and no command.
    pub agent: Option<Asker>,
}

/// An agent that asks for a login.
pub(in crate::serve) struct Asker {
    caller: Caller,
    by: For,
}

impl Coming {
    fn who(&self) -> Caller {
        match &self.agent {
            Some(agent) => agent.caller.clone(),
            None => caller(),
        }
    }

    /// Ends when whoever asked has left and that ends the request. An agent that leaves ends
    /// nothing from the first key on, as with its other inputs.
    async fn left(&self) {
        self.left.cancelled().await;
        if self
            .agent
            .as_ref()
            .is_some_and(|a| a.by.typing.is_cancelled())
        {
            std::future::pending::<()>().await;
        }
    }

    fn record(&self, access: &dyn Access, result: &str) {
        match &self.agent {
            // In the words of the other tools.
            Some(agent) => access.record(&agent.caller, LOGIN, &for_agents(result)),
            None => access.record(&caller(), &name(&self.request), result),
        }
    }
}

pub(super) enum Reply {
    Done(Box<Told>),
    /// Waiting for the iPhone must not hold up anyone else, so that happens outside
    /// the queue.
    NotConnected(Box<Control>),
}

pub(super) struct Ask {
    coming: Arc<Coming>,
    input: Option<u64>,
    reply: oneshot::Sender<Reply>,
    fate: Fate,
    /// Ends a login. `None` for everything else.
    ends: Option<CancellationToken>,
}

/// The kind of a request, as it is sent to another process.
fn name(request: &Request) -> String {
    let kind = match request {
        // Not the text only to learn that it is one.
        Request::Type { .. } | Request::TypeRead { .. } => return "type".into(),
        Request::Batch { .. } | Request::Taps { .. } => return "batch".into(),
        // Not the steps only to learn what it is.
        Request::CheckRun { .. } => return "check_run".into(),
        Request::Keys { .. } => return "keys".into(),
        Request::GuideFocus { .. } => return "focus".into(),
        Request::Glance { .. } | Request::GuideSwitch { .. } | Request::TrackedSwitch { .. } => {
            return "wait".into();
        }
        request => serde_json::to_value(request),
    };
    let kind = kind.ok().and_then(|r| Some(r["do"].as_str()?.to_owned()));
    kind.unwrap_or_else(|| "command".into())
}

/// A result in the words of the tools. Only a check is ever "ok".
fn for_agents(result: &str) -> String {
    let result = result.replace("not sent", "not_sent");
    match &*result {
        "ok" => "checked".into(),
        _ => result,
    }
}

fn result_of(answer: &Told) -> String {
    let word = match answer.outcome {
        Ending::Ok => "ok",
        Ending::Failed => "failed",
        Ending::Sent => "sent",
        Ending::NotSent => "not sent",
        Ending::Unknown => "unknown",
        Ending::Partial => "sent in part",
    };
    match &answer.reason {
        Some(why) if why.code == Code::TakenOver.as_str() => format!("{word} (taken over)"),
        _ => word.into(),
    }
}

/// How long these steps take at least: the waits and the keys.
fn at_least(steps: &[Step], limits: &Limits) -> Duration {
    // A syllable in Korean is two keys or more.
    let keys = |c: char| 1 + u32::from(('가'..='힣').contains(&c));
    let each = steps.iter().map(|step| match step {
        Step::Wait { seconds } => Duration::try_from_secs_f64(*seconds).unwrap_or_default(),
        Step::Type { text, .. } => {
            // The keys never go out faster than the iPhone writes them.
            limits.key_lag * text.chars().map(keys).sum::<u32>()
        }
        _ => Duration::ZERO,
    });
    each.sum()
}

const YOUR_LOCK: &str = "another command turned the screen off";

fn stopping() -> Why {
    Why::new(Code::Stopped, "the server is stopping")
}

/// A login that waits when `ohand stop` or `ohand key lock` comes.
fn never_begun() -> Why {
    Why::new(Code::Stopped, "you ended this login before it began")
}

async fn until(ends: Option<&CancellationToken>) {
    match ends {
        Some(ends) => ends.cancelled().await,
        None => std::future::pending().await,
    }
}

fn left() -> Why {
    Why::new(Code::Stopped, "you stopped it")
}

impl Ask {
    fn only_locks(&self) -> bool {
        self.coming.request.only_locks()
    }

    pub(super) fn begins(&self) -> bool {
        self.fate.decide()
    }

    /// Turning the screen off is always allowed.
    fn permit(&self) -> Result<(), Why> {
        if self.only_locks() {
            return Ok(());
        }
        self.coming.rules.permit()?;
        let may_go_on = self.coming.agent.as_ref().map(|agent| &agent.by.may_go_on);
        let may_go_on = may_go_on.map_or(Ok(()), |ask| ask());
        may_go_on.map_err(|why| Why::new(Code::Refused, why))
    }

    pub(super) fn is_taken_over(&self, access: &dyn Access) -> bool {
        !self.only_locks() && is_taken_over(access, self.coming.asked)
    }

    pub(super) fn finish(self, live: &Live, access: &dyn Access, answer: Told, held: bool) {
        let mut result = result_of(&answer);
        if held {
            result.push_str(" (may still be pressed)");
        }
        self.coming.record(access, &result);
        live.command_ended(self.input, &answer);
        let _ = self.reply.send(Reply::Done(Box::new(answer)));
    }

    pub(super) fn refuse(self, live: &Live, access: &dyn Access, why: Why) {
        let answer = Told::refused(&self.coming.request, why);
        self.finish(live, access, answer, false);
    }

    pub(super) fn refuse_taken(self, live: &Live, access: &dyn Access) {
        let why = self.permit().err();
        let why = why.unwrap_or_else(|| Why::new(Code::TakenOver, TAKEN));
        self.refuse(live, access, why);
    }

    pub(super) fn refuse_stopping(self, live: &Live, access: &dyn Access) {
        self.refuse(live, access, stopping());
    }
}

impl Desk {
    /// Carries out a command. This has to run to its end: `left` is how it is
    /// stopped. `was_up`: a command has reached the iPhone before.
    pub(in crate::serve) async fn command(&self, coming: Coming, was_up: &AtomicBool) -> Told {
        let coming = Arc::new(coming);
        let request = &coming.request;
        let who = coming.who();
        let is_command = coming.agent.is_none();
        let input = self.live.command_queued(request, &who.app, is_command);
        let refused = |why: Why| {
            let answer = Told::refused(request, why);
            coming.record(&*self.access, &result_of(&answer));
            self.live.command_ended(input, &answer);
            answer
        };
        if let Err(why) = request.check_size() {
            return refused(why);
        }
        if let Request::Batch { steps, .. }
        | Request::Taps { steps, .. }
        | Request::CheckRun { steps, .. } = request
        {
            let (least, most) = (at_least(steps, &self.limits), batch_time());
            if least > most {
                return refused(Why::new(
                    Code::Invalid,
                    format!(
                        "these steps take at least {} seconds, and at most {} are allowed. Split \
                         them",
                        least.as_secs_f64().ceil(),
                        most.as_secs()
                    ),
                ));
            }
        }
        let only_locks = request.only_locks();
        let Some(_place) = self
            .places
            .take(if only_locks { LOCKING } else { &who.connection })
        else {
            let why = match is_command {
                true => format!("{QUEUE_OF_ONE} commands wait or run already"),
                false => TOO_MANY.into(),
            };
            return refused(Why::new(Code::Busy, why));
        };
        let login = matches!(request, Request::Login { .. }).then(|| self.logins.comes());
        let ends = login.as_ref().map(Login::ends);
        let (came, mut is_told) = (tokio::time::Instant::now(), false);
        loop {
            let (reply, answer) = oneshot::channel();
            let fate = Fate::default();
            let ask = Ask {
                coming: coming.clone(),
                input,
                reply,
                fate: fate.clone(),
                ends: ends.clone(),
            };
            let sent = match only_locks {
                true => self.halting.send(&self.locks, Turn::Command(ask)),
                false => self.jobs.try_send(Turn::Command(ask)).map_err(without_turn),
            };
            match sent {
                // No password goes out while the owner waits for the screen to turn off.
                Ok(()) if only_locks => {
                    self.logins.end();
                }
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(())) => {
                    let why = "too many requests are waiting for the iPhone";
                    return refused(Why::new(Code::Busy, why));
                }
                Err(mpsc::error::TrySendError::Closed(())) => return refused(stopping()),
            }
            // Turning the screen off is never given up.
            let most = if only_locks {
                Duration::MAX
            } else {
                self.patience()
            };
            let mut answer = std::pin::pin!(in_time(answer, &fate, most));
            let answer = loop {
                tokio::select! {
                    biased;
                    answer = &mut answer => break answer,
                    () = coming.left.cancelled() => {
                        if fate.decide() {
                            return refused(left());
                        }
                        break answer.await;
                    }
                    // Once it has begun, it answers itself.
                    () = until(ends.as_ref()), if !fate.is_decided() => {
                        if fate.decide() {
                            return refused(never_begun());
                        }
                    }
                    () = sleep_until(came + TELLS), if !is_told && !fate.is_decided() => {
                        is_told = true;
                        // Without a connection, the one before is not started yet.
                        let link = self.control().map_or(Link::Connecting, |c| c.link());
                        let _ = coming.news.send(News::Say(waits_for(&link)));
                    }
                }
            };
            let Some(answer) = answer else {
                return refused(Why::new(Code::Busy, WAITED));
            };
            let control = match answer {
                Ok(Reply::Done(answer)) => return *answer,
                Ok(Reply::NotConnected(control)) => *control,
                Err(_) => {
                    let why = "the server stopped while working on this";
                    let answer = interrupted(request, Why::new(Code::Stopped, why));
                    self.live.command_ended(input, &answer);
                    return answer;
                }
            };
            let say = |message: &str| {
                let _ = coming.news.send(News::Say(message.to_owned()));
            };
            let rules = (!only_locks).then_some(&coming.rules);
            let connected = until_connected(&control, was_up.load(Ordering::Relaxed), rules, &say);
            let connected = tokio::select! {
                connected = connected => connected,
                () = coming.left() => Err(left()),
                () = until(ends.as_ref()) => Err(never_begun()),
                () = self.closing.cancelled() => Err(stopping()),
            };
            if let Err(why) = connected {
                return refused(why);
            }
            was_up.store(true, Ordering::Relaxed);
        }
    }
}

impl Desk {
    /// Types the password of an entry that the owner allowed this agent. With `check` it only
    /// says whether that could begin now. Cancel `left` when nobody waits for the answer any
    /// more, and let this run to its end.
    ///
    /// Whether there is such an entry is known before anything else is looked at.
    pub(in crate::serve) async fn log_in(
        &self,
        caller: Caller,
        entry: String,
        (submit, check): (bool, bool),
        left: CancellationToken,
    ) -> Told {
        let request = match check {
            true => Request::CheckLogin {
                entry: entry.clone(),
            },
            false => Request::Login {
                entry: entry.clone(),
                submit,
            },
        };
        let refused = |why: Why| {
            let answer = Told::refused(&request, why);
            let result = for_agents(&result_of(&answer));
            self.access.record(&caller, LOGIN, &result);
            answer
        };
        let takes = match self.access.takes() {
            Ok((takes, false)) => takes,
            Ok((_, true)) => return refused(Why::new(Code::TakenOver, TAKEN)),
            Err(why) => return refused(Why::new(Code::Refused, why)),
        };
        let agent = self.agent(&caller);
        let (access, asks, since) = (self.access.clone(), caller.clone(), agent.clone());
        let may_go_on = move || {
            access.may_begin(&asks, &[Need::Look, Need::Act], takes, None)?;
            let now = access.since(&asks.connection);
            let is_same = now.is_some() && now == since.as_ref().map(|agent| agent.since);
            is_same.then_some(()).ok_or_else(|| DISCONNECTED.into())
        };
        if let Err(why) = may_go_on() {
            return refused(Why::new(Code::Refused, why));
        }
        // Before anything is looked up, so that every try counts.
        if check {
            // One without any entry has nothing to check, so it takes nothing from the others.
            // This is asked for everybody, whatever entry was named.
            let has_any = agent.as_ref().zip(self.folder.as_ref());
            let has_any = has_any.is_some_and(|(agent, dir)| logins::has_any(dir, agent));
            let mut checks = self.login_checks.lock();
            let checks = checks.as_mut().unwrap_or_else(|e| e.get_mut());
            if !checks.count(&caller.connection, checks::LOGINS, has_any) {
                return refused(Why::new(Code::TooManyChecks, TOO_MANY_LOGIN_CHECKS));
            }
        }
        let not_allowed = || Why::new(Code::NotAllowed, "");
        let (Some(agent), Some(folder)) = (agent, &self.folder) else {
            return refused(logins::for_agent(not_allowed()));
        };
        if let Err(why) = logins::find(folder, &entry, Some(&agent)) {
            tell_the_owner(&why);
            return refused(logins::for_agent(why));
        }
        let mut rules = Rules::in_folder(folder.clone());
        rules.asked_at(takes);
        let (news, mut told) = mpsc::unbounded_channel();
        let by = For {
            agent,
            may_go_on: Arc::new(may_go_on),
            typing: CancellationToken::new(),
        };
        let coming = Coming {
            request,
            rules,
            asked: takes,
            is_timed: false,
            news,
            left,
            agent: Some(Asker { caller, by }),
        };
        // A lost connection is told in the same way as to an agent that has used it.
        let was_up = AtomicBool::new(true);
        let mut work = std::pin::pin!(self.command(coming, &was_up));
        let mut answer = loop {
            tokio::select! {
                biased;
                Some(news) = told.recv() => if let News::Starts(sure) = news {
                    let _ = sure.send(());
                },
                answer = &mut work => break answer,
            }
        };
        if let Some(why) = answer.reason.take() {
            tell_the_owner(&why);
            answer.reason = Some(logins::for_agent(why));
        }
        answer
    }

    /// Whether the owner allowed this agent an entry, and it may use it.
    pub(in crate::serve) fn may_log_in(&self, caller: &Caller) -> bool {
        let may = |need| self.access.may(caller, need);
        let agent = self.agent(caller).zip(self.folder.as_ref());
        may(Need::Look) && may(Need::Act) && agent.is_some_and(|(a, dir)| logins::has_any(dir, &a))
    }

    fn agent(&self, caller: &Caller) -> Option<logins::Agent> {
        Some(logins::Agent {
            id: caller.connection.clone(),
            since: self.access.since(&caller.connection)?,
        })
    }
}

/// Why it cannot work at all, which an agent does not hear.
fn tell_the_owner(why: &Why) {
    if let Some(reason) = login_warning(why) {
        warn(Words::because(Line::AgentLoginRefused, reason), || {
            complain!("warning: a login of an agent was refused: {reason}");
        });
    }
}

fn login_warning(why: &Why) -> Option<&'static str> {
    if why.code == Code::RulesUnreadable.as_str() {
        Some("the login rules could not be read")
    } else if why.code == Code::VaultFailed.as_str() {
        Some("the vault gave no usable password")
    } else {
        None
    }
}

#[test]
fn login_warnings_omit_private_details() {
    let warning = |code| login_warning(&Why::new(code, "private-warning-marker"));
    assert!(warning(Code::RulesUnreadable) == Some("the login rules could not be read"));
    assert!(warning(Code::VaultFailed) == Some("the vault gave no usable password"));
    assert!(warning(Code::NotAllowed).is_none());
}

/// Why a command did not run to its end by itself.
enum Cut {
    /// Or the owner's rules cannot be read.
    NotAllowed(Why),
    Closing,
    Left,
    /// A login, by `ohand stop` or because the screen is to be turned off.
    Ended,
    TooLong,
}

impl<C: Connect, F: FnOnce() -> C> Worker<F> {
    pub(super) async fn command(&mut self, ask: Ask, close: &CancellationToken) {
        let access = self.access.clone();
        let coming = ask.coming.clone();
        let request = &coming.request;
        let early = if coming.left.is_cancelled() {
            Err(left())
        } else if ask.ends.as_ref().is_some_and(|ends| ends.is_cancelled()) {
            Err(never_begun())
        } else {
            ask.permit()
        };
        if let Err(why) = early {
            return ask.refuse(&self.live, &*access, why);
        }
        let control = self.control();
        if !is_connected(&control) {
            let _ = ask.reply.send(Reply::NotConnected(Box::new(control)));
            return;
        }
        let Some(session) = self.session.as_mut() else {
            let why = Why::new(Code::Refused, "this server takes no commands");
            return ask.refuse(&self.live, &*access, why);
        };
        let (sure, heard) = oneshot::channel();
        let _ = coming.news.send(News::Starts(sure));
        if !matches!(timeout(HEARING, heard).await, Ok(Ok(()))) {
            return ask.refuse(&self.live, &*access, left());
        }
        let ending = CancellationToken::new();
        session.stop_with(self.halting.begin(&self.locks), ending.clone());
        session.time(coming.is_timed);
        session.log_in_for(coming.agent.as_ref().map(|agent| agent.by.clone()));
        // Before anything is asked, and until the last key is up.
        let login = ask
            .ends
            .as_ref()
            .map(|_| self.logins.begin(&self.switcher.memory));
        self.live.work(Some(Working {
            agent: coming.who().app,
            is_command: coming.agent.is_none(),
            input: ask.input,
        }));
        let is_marked = request.is_input() && access.input_begins();
        let not_allowed = async {
            loop {
                self.live.linked(Some(&control.link()));
                if let Err(why) = ask.permit() {
                    break why;
                }
                sleep(WATCH).await;
            }
        };
        let say = |message: &str| {
            let _ = coming.news.send(News::Say(message.to_owned()));
        };
        let mut work = Box::pin(session.handle_asked(request, coming.asked, &say));
        let ended = tokio::select! {
            biased;
            why = not_allowed => Err(Cut::NotAllowed(why)),
            () = close.cancelled() => Err(Cut::Closing),
            () = coming.left() => Err(Cut::Left),
            () = until(ask.ends.as_ref()) => Err(Cut::Ended),
            () = sleep(LONGEST) => Err(Cut::TooLong),
            answer = &mut work => Ok(answer),
        };
        let mut released = None;
        let mut answer = match ended {
            Ok(mut answer) => {
                let halted = |why: &Why| why.code == Code::Stopped.as_str();
                if self.halting.is_for_lock() && answer.reason.as_ref().is_some_and(halted) {
                    answer.reason = Some(Why::new(Code::Stopped, YOUR_LOCK));
                }
                if is_marked && !matches!(answer.outcome, Ending::Sent | Ending::NotSent) {
                    released = Some(stop(&control).await);
                }
                answer
            }
            Err(cut) => {
                // First, so that nothing more begins after what the iPhone does now.
                ending.cancel();
                // Before letting go, which can take a while.
                let taken = access.takes().is_ok_and(|(_, taken)| taken);
                self.live.control(taken);
                drop_waiting(&*access, &self.live, &mut self.queue, &mut self.waiting);
                // A read that is under way ends sooner than the connection could.
                let is_read = matches!(cut, Cut::Closing) && !request.is_input();
                let let_go = async {
                    if is_read {
                        true
                    } else if is_taken_over(&*access, coming.asked) && !request.only_locks() {
                        self.handed_over = true;
                        hand_over(&control).await
                    } else {
                        stop(&control).await
                    }
                };
                // Its own report says best whether anything went out.
                let (let_go, answer) = tokio::join!(let_go, timeout(LET_GO, &mut work));
                released = Some(let_go);
                let why = match cut {
                    Cut::NotAllowed(why) => why,
                    Cut::Closing => stopping(),
                    Cut::Left => left(),
                    Cut::Ended if self.halting.is_for_lock() => Why::new(Code::Stopped, YOUR_LOCK),
                    Cut::Ended => Why::new(Code::Stopped, "`ohand stop` ended it"),
                    Cut::TooLong => Why::new(Code::Timeout, "the iPhone did not answer in time"),
                };
                match answer {
                    Ok(mut answer) => {
                        let stopped = |r: &Why| {
                            // A login may have asked first whether it may go on.
                            let is_told = login.is_some() && r.code == Code::Refused.as_str();
                            is_told || r.code == Code::Stopped.as_str()
                        };
                        if answer.reason.as_ref().is_some_and(stopped) {
                            answer.reason = Some(why);
                        }
                        answer
                    }
                    Err(_) => interrupted(request, why),
                }
            }
        };
        drop(work);
        drop(login);
        let held = released == Some(false);
        // Otherwise the next take or the end of the server tells.
        let is_known = matches!(answer.outcome, Ending::Sent | Ending::NotSent);
        if is_marked && released.unwrap_or(is_known) {
            access.input_ended();
        }
        if held {
            warn(Line::MayBeHeld, || {
                complain!("warning: {HELD}. Check its screen, or restart the iPhone")
            });
            let why = answer.reason.get_or_insert_with(stopping);
            why.message = format!("{}. {HELD}", why.message);
        }
        // The control module broke down.
        self.dead = answer.reason == Some(Why::from(&Reason::Stopped));
        // The agents have not seen the picture that is the newest one now.
        self.latest = None;
        if request.is_input() && answer.outcome != Ending::NotSent {
            self.captures.clear();
            self.tasks.clear();
            self.looks.clear();
            self.switcher.under = None;
        }
        if !self.handed_over && access.takes().is_ok_and(|(_, taken)| taken) {
            // The connection began after the take, so it was not handed over yet.
            self.stopped_for = None;
        }
        if let Some(agent) = &coming.agent
            && request.is_input()
        {
            self.agent_logged_in(&agent.caller, answer.outcome, coming.left.is_cancelled());
        }
        self.live.work(None);
        ask.finish(&self.live, &*access, answer, held);
    }

    /// What a login of an agent changes for the requests after it.
    ///
    /// Who may see the app from now on was written down before the first key, for commands
    /// too: see [`crate::cli::logins::screens`].
    fn agent_logged_in(&mut self, agent: &Caller, outcome: Ending, has_left: bool) {
        if outcome == Ending::NotSent {
            return;
        }
        // The owner's commands have not seen what is there now.
        if let Some(session) = &mut self.session {
            session.others_were_here(true);
        }
        // It does not know about its input.
        if has_left {
            self.must_look.insert(agent.connection.clone());
        }
    }
}
