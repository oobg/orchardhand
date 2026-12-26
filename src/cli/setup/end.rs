//! The end of `ohand setup`, once the iPhone answers: a server that runs, the first
//! agent, and whether the server starts by itself from now on.

use std::{future::pending, path::Path, pin::pin, time::Duration};

use tokio::time::{Instant, sleep};
use tokio_util::sync::CancellationToken;

use super::words::{Line, Words};
use crate::{
    cli::{
        question,
        speak::{
            News,
            agents::{Act, Ended},
        },
        terminal::{Terminal, is_yes, letter},
    },
    ending::asked_to_end,
    phone::Result,
    serve::{
        begin::{self, NAME, Running},
        handover, journal,
        login::CODE_LIFE,
        state::{Rights, Store},
        welcome::{self, Invite},
    },
};

/// What this needs from outside. The tests put a pretend one in its place.
pub trait Home {
    fn say(&self, words: &Words);
    /// Whether someone sits at a terminal. Otherwise nobody is asked anything.
    fn is_there(&self) -> bool;
    /// Forget complete lines typed before the next question.
    fn forget_lines(&self) -> impl Future<Output = ()> {
        std::future::ready(())
    }
    /// The next answer to what was just said. `None` when there will be none.
    fn answer(&self) -> impl Future<Output = Option<String>>;
    /// Ctrl-C, or whatever else ends this command.
    fn asked_to_end(&self) -> impl Future<Output = ()>;
    fn running(&self) -> Result<Running>;
    /// An agent was let in some other time.
    fn has_agent(&self) -> Result<bool>;
    /// It is not known for which iPhone some agent was let in. The next server takes it
    /// over for the saved one, without asking.
    fn adopts_agents(&self) -> Result<bool>;
    /// Those need a new invitation.
    fn leaves_agents(&self) -> Result<()>;
    /// Runs the server in this process until `end`, and lets go of the iPhone then.
    fn serve(&self, end: impl Future<Output = ()>) -> impl Future<Output = Result<()>>;
    fn is_ready(&self) -> impl Future<Output = Result<()>>;
    /// The hash of the invitation that an agent used. `starts`: the agent tries the
    /// iPhone at once.
    fn let_in(&self, starts: bool) -> impl Future<Output = Result<Option<String>>>;
    /// What is known about this invitation if the owner stops waiting.
    fn invitation_stopped(&self) -> Line {
        Line::WaitStopped
    }
    /// Say what to try only once there is a connection for this invitation.
    fn after_connection(
        &self,
        invitation: &str,
        may_skip: bool,
        connected: impl FnOnce(),
    ) -> impl Future<Output = FirstUse> {
        connected();
        self.first_use(invitation, may_skip)
    }
    /// Only the owner can shorten this wait, and only after this agent connected.
    fn first_use(&self, invitation: &str, may_skip: bool) -> impl Future<Output = FirstUse>;
    fn can_be_at_login(&self) -> bool;
    /// Why the server cannot start at login. This changes nothing.
    fn try_at_login(&self) -> impl Future<Output = Result<()>>;
    fn at_login(&self) -> impl Future<Output = Result<()>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstUse {
    Done,
    /// It did something, but nobody saw that its last step worked.
    Began,
    /// The owner stopped waiting. Nothing about the input is known.
    Skipped,
    /// It was disconnected before.
    Ended,
    /// Nobody saw it connected, and its login is over.
    NeverCame,
}

/// How long an app can take from the invitation to its connection, and a bit more.
const COMING: Duration = Duration::from_secs(CODE_LIFE + 5);

/// How long an agent can take from the Calculator to the 7. An agent has to think and to
/// look in between.
const PRESSING: Duration = Duration::from_secs(90);

/// Returns whether the server was left running or ended as the owner wanted. `is_new`:
/// the iPhone was paired just now.
pub async fn finish(home: &impl Home, at_login: bool, is_new: bool) -> Result<bool> {
    match home.running()? {
        Running::ForAnother => return Err(begin::another_iphone()),
        // Whoever started it decides when it ends.
        Running::Yes => {
            if at_login {
                home.say(&Line::LoginUnchanged.into());
            }
            if !home.is_there() {
                home.say(&Line::InviteLater.into());
            } else if home.has_agent()? {
                home.say(&Line::HasAgent.into());
            } else {
                tokio::select! {
                    () = first_agent(home, false, true) => {}
                    () = home.asked_to_end() => home.say(&home.invitation_stopped().into()),
                }
            }
            return Ok(true);
        }
        Running::No => {}
    }
    if (is_new || at_login || home.is_there()) && home.adopts_agents()? {
        let may_stay = tokio::select! {
            may_stay = may_stay(home, is_new) => may_stay,
            () = home.asked_to_end() => {
                home.say(&Line::Stopped.into());
                return Ok(false);
            }
        };
        if !may_stay {
            home.leaves_agents()?;
            home.say(&Line::LeftOut.into());
        }
    }
    if !home.is_there() {
        if !at_login {
            home.say(&Line::StartIt.into());
            return Ok(true);
        }
        let is_on = start_at_login(home).await;
        if is_on {
            home.say(&Line::InviteLater.into());
        }
        return Ok(is_on);
    }

    let stop = CancellationToken::new();
    let mut server = pin!(home.serve(stop.cancelled()));
    let ended = |ended: Result<()>| {
        home.say(&match &ended {
            Ok(()) => Line::Ended.into(),
            Err(why) => Words::because(Line::NotServed, why),
        });
        Ok(ended.is_ok())
    };
    // Before anything of the talk, which gives control back when it is dropped.
    let wanted = tokio::select! {
        biased;
        done = &mut server => return ended(done),
        () = home.asked_to_end() => None,
        wants = talk(home, at_login) => Some(wants),
    };
    match wanted {
        Some(Ok(true)) => {
            stop.cancel();
            if let Err(why) = server.await {
                home.say(&Words::because(Line::NotServed, &why));
                return Ok(false);
            }
            Ok(start_at_login(home).await)
        }
        Some(Ok(false)) => {
            home.say(&Line::KeepOpen.into());
            tokio::select! {
                done = &mut server => return ended(done),
                () = home.asked_to_end() => stop.cancel(),
            }
            ended(server.await)
        }
        Some(Err(why)) => {
            stop.cancel();
            let _ = server.await;
            ended(Err(why))
        }
        None => {
            stop.cancel();
            ended(server.await)
        }
    }
}

/// Whether agents of an unknown iPhone may use this one. None of them was let in for one
/// that is new.
async fn may_stay(home: &impl Home, is_new: bool) -> bool {
    if is_new || !home.is_there() {
        return false;
    }
    home.forget_lines().await;
    home.say(&Line::MayStay.into());
    home.answer().await.is_some_and(|line| is_yes(&line))
}

/// Whether the server should start by itself from now on.
async fn talk(home: &impl Home, at_login: bool) -> Result<bool> {
    home.is_ready().await?;
    if home.has_agent()? {
        home.say(&Line::HasAgent.into());
        home.say(&Line::WhileOpen.into());
    } else {
        // With --at-login the next step would stop this server without asking.
        first_agent(home, true, !at_login).await;
    }
    if !at_login {
        if !home.can_be_at_login() {
            return Ok(false);
        }
        let answer = answer_after_wait(home, Line::AtLogin).await;
        if !answer.is_some_and(|line| is_yes(&line)) {
            return Ok(false);
        }
    }
    // While this one still runs, because it goes on when that does not work.
    if let Err(why) = home.try_at_login().await {
        home.say(&not_at_login(&why));
        return Ok(false);
    }
    Ok(true)
}

fn not_at_login(why: &crate::phone::Error) -> Words {
    match why.to_string().contains(begin::OTHER_PROGRAM) {
        true => Line::OtherProgram.into(),
        false => Words::because(Line::CannotStartAtLogin, why),
    }
}

/// A late skip belongs neither to the login question nor to a new invitation.
async fn answer_after_wait(home: &impl Home, prompt: Line) -> Option<String> {
    home.forget_lines().await;
    home.say(&prompt.into());
    loop {
        let line = home.answer().await?;
        if prompt == Line::InviteAgain && !line.trim().is_empty() {
            continue;
        }
        if letter(&line) != "k" {
            return Some(line);
        }
    }
}

async fn first_agent(home: &impl Home, is_served_here: bool, may_skip: bool) {
    // Until one was used, so that no second agent does the same.
    let mut starts = true;
    loop {
        match home.let_in(starts).await {
            Ok(Some(invitation)) => {
                let first = std::mem::take(&mut starts);
                let connected = || {
                    home.say(&if first { Line::TriesIt } else { Line::AskIt }.into());
                    if is_served_here {
                        home.say(&Line::WhileOpen.into());
                    }
                };
                match home
                    .after_connection(&invitation, may_skip, connected)
                    .await
                {
                    FirstUse::Done => return home.say(&Line::AllSet.into()),
                    FirstUse::Began => return home.say(&Line::OnlyBegan.into()),
                    FirstUse::Skipped => return home.say(&Line::SkippedWait.into()),
                    FirstUse::Ended => home.say(&Line::AgentAbsent.into()),
                    FirstUse::NeverCame => home.say(&Line::NeverCame.into()),
                }
            }
            Ok(None) => starts &= home.invitation_stopped() == Line::InviteStopped,
            Err(why) => {
                starts = false;
                home.say(&Words::because(Line::NotInvited, &why));
            }
        }
        if answer_after_wait(home, Line::InviteAgain).await.is_none() {
            // Nobody can press it anymore, but `ohand invite` still works.
            pending::<()>().await;
        }
    }
}

async fn start_at_login(home: &impl Home) -> bool {
    let done = home.at_login().await;
    home.say(&match &done {
        Ok(()) => Line::StartsAtLogin.into(),
        Err(why) => Words::because(Line::NotAtLogin, why),
    });
    done.is_ok()
}

// --- The real one ---

pub struct Real<'a> {
    store: Store,
    round: welcome::Round,
    terminal: &'a Terminal,
}

impl<'a> Real<'a> {
    pub fn new(dir: &Path, terminal: &'a Terminal) -> Result<Self> {
        let store = Store::open(dir)?;
        Ok(Self {
            store,
            terminal,
            round: Default::default(),
        })
    }
}

impl Home for Real<'_> {
    fn say(&self, words: &Words) {
        self.terminal.say(words);
    }

    fn is_there(&self) -> bool {
        self.terminal.is_there()
    }

    async fn forget_lines(&self) {
        self.terminal.forget_lines().await;
    }

    async fn answer(&self) -> Option<String> {
        question::waiting(self.store.dir(), self.terminal.line()).await
    }

    async fn asked_to_end(&self) {
        asked_to_end().await;
    }

    fn running(&self) -> Result<Running> {
        begin::running(&self.store)
    }

    fn has_agent(&self) -> Result<bool> {
        let now = self.store.now();
        let state = self.store.read()?;
        Ok(state.connections.values().any(|c| c.is_live(now)))
    }

    fn adopts_agents(&self) -> Result<bool> {
        let now = self.store.now();
        let state = self.store.read()?;
        let mut agents = state.connections.values();
        Ok(!state.knows_its_iphone() && agents.any(|c| c.is_live(now)))
    }

    fn leaves_agents(&self) -> Result<()> {
        begin::leave_unknown_agents(&self.store)
    }

    async fn serve(&self, end: impl Future<Output = ()>) -> Result<()> {
        begin::here(self.store.clone(), self.terminal.voice(), end).await
    }

    async fn is_ready(&self) -> Result<()> {
        begin::is_ready(&self.store).await
    }

    async fn let_in(&self, starts: bool) -> Result<Option<String>> {
        // A Return from before is not the one that opens the page.
        self.terminal.forget_lines().await;
        let invite = Invite {
            name: NAME.into(),
            rights: Rights::ALL,
            starts,
        };
        self.round.let_in(&self.store, invite, self.terminal).await
    }

    fn invitation_stopped(&self) -> Line {
        self.round.stopped(&self.store)
    }

    async fn first_use(&self, invitation: &str, may_skip: bool) -> FirstUse {
        self.after_connection(invitation, may_skip, || {}).await
    }

    async fn after_connection(
        &self,
        invitation: &str,
        may_skip: bool,
        connected: impl FnOnce(),
    ) -> FirstUse {
        let mut announce = Some(connected);
        let mut came = false;
        let mut began: Option<Instant> = None;
        let start = Instant::now();
        let mut offered = false;
        loop {
            let current = agent(&self.store, invitation);
            if matches!(current, Some(Agent::Used | Agent::Waits | Agent::Began))
                && let Some(announce) = announce.take()
            {
                announce();
            }
            match current {
                Some(Agent::Used) => return FirstUse::Done,
                Some(Agent::Waits) => came = true,
                Some(Agent::Began) => {
                    came = true;
                    if began.get_or_insert_with(Instant::now).elapsed() >= PRESSING {
                        return FirstUse::Began;
                    }
                }
                Some(Agent::Ended) => return FirstUse::Ended,
                Some(Agent::Away) if came => return FirstUse::Ended,
                Some(Agent::Away) if start.elapsed() >= COMING => {
                    // It may have come since that look. Then this goes on.
                    let is_over = self.store.update(|s| s.give_up(invitation));
                    if is_over.unwrap_or(false) {
                        return FirstUse::NeverCame;
                    }
                }
                // An app that opened a login page may still be on its way.
                Some(Agent::Away) | None => {}
            }
            let connected = matches!(current, Some(Agent::Waits | Agent::Began));
            if !may_skip || !self.is_there() || !connected {
                offered = false;
                sleep(Duration::from_secs(1)).await;
                continue;
            }
            if !offered {
                self.terminal.forget_lines().await;
                self.say(&Line::WaitingForInput.into());
                offered = true;
            }
            // Ignore unrelated typing without delaying the next check. EOF leaves
            // the usual wait in place. Only this wait listens for the skip.
            let skip = async {
                while let Some(line) = self.terminal.line().await {
                    if letter(&line) == "k" {
                        return;
                    }
                }
                pending().await
            };
            tokio::select! {
                biased;
                () = sleep(Duration::from_secs(1)) => {}
                () = skip => {
                    if !matches!(agent(&self.store, invitation), Some(Agent::Waits | Agent::Began)) {
                        continue;
                    }
                    if handover::may_be_held(self.store.dir()) {
                        self.terminal.forget_lines().await;
                        self.say(&Line::StillWaitingForInput.into());
                        continue;
                    }
                    return FirstUse::Skipped;
                }
            }
        }
    }

    fn can_be_at_login(&self) -> bool {
        begin::can_be_at_login()
    }

    async fn try_at_login(&self) -> Result<()> {
        begin::try_at_login().await
    }

    async fn at_login(&self) -> Result<()> {
        begin::at_login(&self.store).await
    }
}

#[derive(Debug, PartialEq)]
enum Agent {
    /// It has no connection.
    Away,
    /// And it cannot get one with this invitation.
    Ended,
    Waits,
    /// It opened an app or the log cannot confirm a separate input.
    Began,
    /// All of an input after that arrived.
    Used,
}

/// The agent with this invitation. `None` when nobody can tell now.
fn agent(store: &Store, invitation: &str) -> Option<Agent> {
    let state = store.read().ok()?;
    let is_its = |c: &crate::serve::state::Connection| c.invitation.as_deref() == Some(invitation);
    let mut all = state.connections.iter();
    let Some((id, connection)) = all.find(|(_, c)| is_its(c)) else {
        let may_come = state.is_invited(invitation);
        return Some(if may_come { Agent::Away } else { Agent::Ended });
    };
    if !connection.is_live(store.now()) {
        return Some(Agent::Ended);
    }
    let entries = journal::read(store, 1000).unwrap_or_default();
    let its = entries.iter().filter(|entry| entry.connection == *id);
    let mut now = Agent::Waits;
    for entry in its {
        match News::of_entry(entry) {
            // A batch can just open an app. Its log has counts, not the steps.
            Some(
                News::Agent(Act::Open | Act::Other, Ended::Sent) | News::Agent(_, Ended::Partly),
            ) => {
                now = Agent::Began;
            }
            Some(News::Agent(_, Ended::Sent)) => return Some(Agent::Used),
            _ => {}
        }
    }
    Some(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::setup::words::Language;
    use crate::serve::{
        journal::Kind,
        state::{Invitation, State, hash, temporary},
    };

    #[test]
    fn agents_of_an_unknown_iphone_can_be_left_out() {
        let terminal = Terminal::new();
        let store = temporary();
        let home = Real {
            store: store.clone(),
            round: Default::default(),
            terminal: &terminal,
        };
        assert!(!home.adopts_agents().unwrap());
        let connect = |s: &mut State| {
            let [name, client, here] = ["Agent", "client", "here"].map(String::from);
            s.connect(store.now(), name, client, Rights::ALL, here);
        };
        store.update(connect).unwrap();
        assert!(home.adopts_agents().unwrap());
        store.update(|s| s.starts_anew("one")).unwrap();
        assert!(!home.adopts_agents().unwrap());
        assert!(!home.has_agent().unwrap());
        // It says nothing about those that came for an iPhone that is known.
        store.update(connect).unwrap();
        store.update(|s| s.starts_anew("one")).unwrap();
        let served = store.update(|s| s.serves("one")).unwrap();
        assert_eq!(served, crate::serve::state::Served::default());
        assert!(home.has_agent().unwrap());
    }

    #[test]
    fn only_an_input_of_the_new_agent_counts() {
        let store = temporary();
        assert_eq!(agent(&store, "one"), Some(Agent::Ended));
        let connect = |s: &mut State| {
            let [name, client, here] = ["Agent", "client", "here"].map(String::from);
            let (id, _) = s.connect(store.now(), name, client, Rights::ALL, here);
            s.came(&id, "100.64.0.9".parse().unwrap(), Some("one".into()));
            id
        };
        let id = store.update(connect).unwrap();
        for (connection, result) in [("other", "sent"), (&id, "ok"), (&id, "refused")] {
            journal::write(&store, Kind::Other, connection, "-", "tap", result);
            let agent = agent(&store, "one");
            assert_eq!(agent, Some(Agent::Waits), "{connection} {result}");
        }
        for (action, result) in [
            ("iphone_open_app", "sent"),
            ("iphone_tap", "not_sent"),
            ("iphone_batch", "sent 1 of 3"),
            // A whole batch may just open Calculator and wait for it.
            ("iphone_batch", "sent 1 of 1"),
            ("iphone_batch", "sent 3 of 3"),
        ] {
            journal::write(&store, Kind::Action, &id, "-", action, result);
            assert_eq!(agent(&store, "one"), Some(Agent::Began), "{action}");
        }
        journal::write(&store, Kind::Action, &id, "-", "iphone_tap", "sent");
        assert_eq!(agent(&store, "one"), Some(Agent::Used));
        assert_eq!(agent(&store, "two"), Some(Agent::Ended));
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_fresh_skip_from_the_owner_shortens_the_wait() {
        let store = temporary();
        let id = store
            .update(|s| {
                let [name, client, here] = ["Agent", "client", "here"].map(String::from);
                let (id, _) = s.connect(store.now(), name, client, Rights::ALL, here);
                s.came(&id, "127.0.0.1".parse().unwrap(), Some("one".into()));
                id
            })
            .unwrap();
        let (types, lines) = tokio::sync::mpsc::unbounded_channel();
        let (says, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let terminal = Terminal::pretend(true, Language::English, lines, move |words| {
            says.send(words.to_owned()).unwrap();
        });
        let home = Real {
            store: store.clone(),
            round: Default::default(),
            terminal: &terminal,
        };
        let before = store.read().unwrap();
        journal::write(&store, Kind::Action, "other", "-", "iphone_tap", "sent");
        journal::write(&store, Kind::Other, &id, "-", "iphone_read_screen", "ok");
        types.send("k".into()).unwrap(); // Typed before the offer.
        let mut wait = pin!(home.first_use("one", true));
        let second = Duration::from_secs(1);
        assert!(tokio::time::timeout(second, &mut wait).await.is_err());
        assert!(heard.try_recv().unwrap().contains("type k"));
        journal::write(&store, Kind::Action, &id, "-", "iphone_open_app", "sent");
        for line in ["", "y", "s", "kk"] {
            types.send(line.into()).unwrap();
        }
        assert!(tokio::time::timeout(second, &mut wait).await.is_err());
        assert!(heard.try_recv().is_err());
        types.send("K".into()).unwrap();
        types.send("y".into()).unwrap(); // Pasted along with the skip.
        assert_eq!(wait.await, FirstUse::Skipped);
        assert_eq!(store.read().unwrap(), before);

        let mut answer = pin!(answer_after_wait(&home, Line::AtLogin));
        assert!(tokio::time::timeout(second, &mut answer).await.is_err());
        types.send("k".into()).unwrap(); // Arrived after the question.
        assert!(tokio::time::timeout(second, &mut answer).await.is_err());
        types.send("n".into()).unwrap();
        assert_eq!(answer.await.as_deref(), Some("n"));

        // Losing the terminal cannot shorten the wait or confirm a tap.
        drop(types);
        let start = Instant::now();
        assert_eq!(home.first_use("one", true).await, FirstUse::Began);
        assert!(start.elapsed() >= PRESSING);
    }

    #[tokio::test(start_paused = true)]
    async fn an_agent_that_cannot_come_anymore_is_not_waited_for() {
        let (types, lines) = tokio::sync::mpsc::unbounded_channel();
        let terminal = Terminal::pretend(true, Language::English, lines, |_| {});
        let store = temporary();
        let home = Real {
            store: store.clone(),
            round: Default::default(),
            terminal: &terminal,
        };
        let invite = |s: &mut State| {
            let now = store.now();
            let invitation = Invitation {
                name: "Agent".into(),
                rights: Rights::ALL,
                until: now + 600,
                used: false,
                ended: false,
            };
            s.invite(now, hash("text"), invitation);
            s.accept(now, "text", Rights::ALL).unwrap().invitation
        };
        let connect = |s: &mut State, invitation: &str| {
            let [name, client, here] = ["Agent", "client", "here"].map(String::from);
            let (id, _) = s.connect(store.now(), name, client, Rights::ALL, here);
            s.came(&id, "100.64.0.9".parse().unwrap(), Some(invitation.into()));
            id
        };

        // Whoever used the invitation never finishes the login.
        let invitation = store.update(invite).unwrap();
        types.send("k".into()).unwrap();
        let start = Instant::now();
        let wait = home.after_connection(&invitation, true, || panic!("not connected"));
        assert_eq!(wait.await, FirstUse::NeverCame);
        assert!(start.elapsed() >= Duration::from_secs(CODE_LIFE));
        // The owner may invite another one now, so this one cannot come late.
        assert!(!store.read().unwrap().is_invited(&invitation));

        // It came and was gone before the first look: the text came again, or the owner
        // disconnected everyone.
        for again in [true, false] {
            store.update(|s| s.disconnect_all()).unwrap();
            let invitation = store.update(invite).unwrap();
            let end = |s: &mut State| {
                connect(s, &invitation);
                match again {
                    true => drop(s.accept(store.now(), "text", Rights::ALL)),
                    false => drop(s.disconnect_all()),
                }
            };
            store.update(end).unwrap();
            let start = Instant::now();
            assert_eq!(home.first_use(&invitation, true).await, FirstUse::Ended);
            assert_eq!(start.elapsed(), Duration::ZERO, "{again}");
        }

        // It opened the Calculator and never pressed anything.
        let invitation = store.update(invite).unwrap();
        let id = store.update(|s| connect(s, &invitation)).unwrap();
        journal::write(&store, Kind::Action, &id, "-", "iphone_open_app", "sent");
        let start = Instant::now();
        assert_eq!(home.first_use(&invitation, true).await, FirstUse::Began);
        assert!(start.elapsed() >= PRESSING);

        // A late answer cannot turn a lost connection into a skip.
        let mut waiting = pin!(home.first_use(&invitation, true));
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut waiting)
                .await
                .is_err()
        );
        store.update(|s| s.disconnect_all()).unwrap();
        types.send("k".into()).unwrap();
        assert_eq!(waiting.await, FirstUse::Ended);

        // One that came meanwhile stays.
        let invitation = store.update(invite).unwrap();
        store.update(|s| connect(s, &invitation)).unwrap();
        assert!(!store.update(|s| s.give_up(&invitation)).unwrap());
        assert!(store.read().unwrap().is_invited(&invitation));
        assert_eq!(agent(&store, &invitation), Some(Agent::Waits));
        store.update(|s| s.disconnect_all()).unwrap();

        // It is late, but still in time, and disconnected after that.
        let invitation = store.update(invite).unwrap();
        let later = async {
            sleep(Duration::from_secs(CODE_LIFE - 1)).await;
            let id = store.update(|s| connect(s, &invitation)).unwrap();
            sleep(COMING).await;
            store.update(|s| s.disconnect(&id)).unwrap();
        };
        let (ended, ()) = tokio::join!(home.first_use(&invitation, true), later);
        assert_eq!(ended, FirstUse::Ended);
    }
}
