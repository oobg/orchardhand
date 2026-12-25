//! The end of `ohand setup`, once the iPhone answers: a server that runs, the first
//! agent, and whether the server starts by itself from now on.

use std::{future::pending, path::Path, pin::pin, time::Duration};

use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use super::{
    sentence,
    words::{Line, Words},
};
use crate::{
    cli::terminal::{Terminal, letter},
    ending::asked_to_end,
    phone::Result,
    serve::{
        begin::{self, NAME, Running},
        journal,
        state::{Rights, Store},
        welcome::{self, Invite},
    },
};

/// What this needs from outside. The tests put a pretend one in its place.
pub trait Home {
    fn say(&self, words: &Words);
    /// Whether someone sits at a terminal. Otherwise nobody is asked anything.
    fn is_there(&self) -> bool;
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
    /// Runs the server in this process until `end`, and lets go of the iPhone then.
    fn serve(&self, end: impl Future<Output = ()>) -> impl Future<Output = Result<()>>;
    fn is_ready(&self) -> impl Future<Output = Result<()>>;
    /// The hash of the invitation that an agent used.
    fn let_in(&self) -> impl Future<Output = Result<Option<String>>>;
    /// Until the agent with this invitation did something on the iPhone.
    fn first_use(&self, invitation: &str) -> impl Future<Output = ()>;
    /// The server itself talks from now on.
    fn talk_again(&self);
    fn can_be_at_login(&self) -> bool;
    fn at_login(&self) -> impl Future<Output = Result<()>>;
}

/// Returns whether the server was left running or ended as the owner wanted.
pub async fn finish(home: &impl Home, at_login: bool) -> Result<bool> {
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
                    () = first_agent(home, false) => {}
                    () = home.asked_to_end() => home.say(&Line::InviteStopped.into()),
                }
            }
            return Ok(true);
        }
        Running::No => {}
    }
    if !home.is_there() {
        if !at_login {
            home.say(&Line::StartIt.into());
            return Ok(true);
        }
        say_adopted(home)?;
        let is_on = start_at_login(home).await;
        if is_on {
            home.say(&Line::InviteLater.into());
        }
        return Ok(is_on);
    }

    say_adopted(home)?;
    let stop = CancellationToken::new();
    let mut server = pin!(home.serve(stop.cancelled()));
    let ended = |ended: Result<()>| {
        home.say(&match &ended {
            Ok(()) => Line::Ended.into(),
            Err(why) => because(Line::NotServed, why),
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
                home.say(&because(Line::NotServed, &why));
                return Ok(false);
            }
            Ok(start_at_login(home).await)
        }
        Some(Ok(false)) => {
            home.say(&Line::KeepOpen.into());
            home.talk_again();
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

/// Before the server does it, because it does it only once.
fn say_adopted(home: &impl Home) -> Result<()> {
    if home.adopts_agents()? {
        home.say(&Line::AdoptsAgents.into());
    }
    Ok(())
}

fn because(line: Line, why: &crate::phone::Error) -> Words {
    Words::with(line, sentence(&why.to_string()))
}

/// Whether the server should start by itself from now on.
async fn talk(home: &impl Home, at_login: bool) -> Result<bool> {
    home.is_ready().await?;
    if home.has_agent()? {
        home.say(&Line::HasAgent.into());
        home.say(&Line::WhileOpen.into());
    } else {
        first_agent(home, true).await;
    }
    if at_login || !home.can_be_at_login() {
        return Ok(at_login);
    }
    home.say(&Line::AtLogin.into());
    let answer = home.answer().await.unwrap_or_default();
    Ok(["y", "yes", "예", "네"].contains(&letter(&answer).as_str()))
}

/// Until it has used the iPhone.
async fn first_agent(home: &impl Home, is_served_here: bool) {
    let invitation = loop {
        match home.let_in().await {
            Ok(Some(invitation)) => break invitation,
            Ok(None) => {}
            Err(why) => home.say(&because(Line::NotInvited, &why)),
        }
        home.say(&Line::InviteAgain.into());
        if home.answer().await.is_none() {
            // Nobody can press it anymore, but `ohand invite` still works.
            pending::<()>().await;
        }
    };
    home.say(&Line::AskIt.into());
    if is_served_here {
        home.say(&Line::WhileOpen.into());
    }
    home.first_use(&invitation).await;
    home.say(&Line::AllSet.into());
}

async fn start_at_login(home: &impl Home) -> bool {
    let done = home.at_login().await;
    home.say(&match &done {
        Ok(()) => Line::StartsAtLogin.into(),
        Err(why) => because(Line::NotAtLogin, why),
    });
    done.is_ok()
}

// --- The real one ---

pub struct Real<'a> {
    store: Store,
    terminal: &'a Terminal,
}

impl<'a> Real<'a> {
    pub fn new(dir: &Path, terminal: &'a Terminal) -> Result<Self> {
        let store = Store::open(dir)?;
        Ok(Self { store, terminal })
    }
}

impl Home for Real<'_> {
    fn say(&self, words: &Words) {
        self.terminal.say(words);
    }

    fn is_there(&self) -> bool {
        self.terminal.is_there()
    }

    async fn answer(&self) -> Option<String> {
        self.terminal.forget_lines().await;
        self.terminal.line().await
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

    async fn serve(&self, end: impl Future<Output = ()>) -> Result<()> {
        begin::here(self.store.clone(), end).await
    }

    async fn is_ready(&self) -> Result<()> {
        begin::is_ready(&self.store).await
    }

    async fn let_in(&self) -> Result<Option<String>> {
        // A Return from before is not the one that opens the page.
        self.terminal.forget_lines().await;
        let invite = Invite {
            name: NAME.into(),
            rights: Rights::ALL,
        };
        welcome::let_in(&self.store, invite, self.terminal).await
    }

    async fn first_use(&self, invitation: &str) {
        while !has_used(&self.store, invitation) {
            sleep(Duration::from_secs(1)).await;
        }
    }

    fn talk_again(&self) {
        begin::talk_again();
    }

    fn can_be_at_login(&self) -> bool {
        begin::can_be_at_login()
    }

    async fn at_login(&self) -> Result<()> {
        begin::at_login(&self.store).await
    }
}

/// Whether the iPhone got something from the agent with this invitation.
fn has_used(store: &Store, invitation: &str) -> bool {
    let Ok(state) = store.read() else {
        return false;
    };
    let is_its = |c: &crate::serve::state::Connection| c.invitation.as_deref() == Some(invitation);
    let mut all = state.connections.iter();
    // An app that opened a login page may still be on its way.
    let Some((id, _)) = all.find(|(_, c)| is_its(c)) else {
        return false;
    };
    let entries = journal::read(store, 1000).unwrap_or_default();
    let mut entries = entries.iter();
    entries.any(|entry| entry.connection == *id && entry.result.starts_with("sent"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::{
        journal::Kind,
        state::{State, temporary},
    };

    #[test]
    fn says_once_that_agents_of_an_unknown_iphone_count_for_this_one() {
        let terminal = Terminal::new();
        let store = temporary();
        let home = Real {
            store: store.clone(),
            terminal: &terminal,
        };
        assert!(!home.adopts_agents().unwrap());
        let connect = |s: &mut State| {
            let [name, client, here] = ["Agent", "client", "here"].map(String::from);
            s.connect(store.now(), name, client, Rights::ALL, here);
        };
        store.update(connect).unwrap();
        assert!(home.adopts_agents().unwrap());
        assert_eq!(store.update(|s| s.serves("one").adopted).unwrap(), 1);
        assert!(!home.adopts_agents().unwrap());
    }

    #[test]
    fn only_an_input_of_the_new_agent_counts() {
        let store = temporary();
        assert!(!has_used(&store, "one"));
        let connect = |s: &mut State| {
            let [name, client, here] = ["Agent", "client", "here"].map(String::from);
            let (id, _) = s.connect(store.now(), name, client, Rights::ALL, here);
            s.came(&id, "100.64.0.9".parse().unwrap(), Some("one".into()));
            id
        };
        let id = store.update(connect).unwrap();
        for (connection, result) in [("other", "sent"), (&id, "ok"), (&id, "refused")] {
            journal::write(&store, Kind::Other, connection, "-", "tap", result);
            assert!(!has_used(&store, "one"), "{connection} {result}");
        }
        journal::write(&store, Kind::Action, &id, "-", "tap", "sent");
        assert!(has_used(&store, "one") && !has_used(&store, "two"));
    }
}
