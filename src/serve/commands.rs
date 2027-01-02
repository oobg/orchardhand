//! While the server runs, it has the only connection to the iPhone. So it answers
//! the commands of this computer in the place of their background process, through
//! the same socket. Only the user who runs the server can reach that.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::Value;
use tokio::{
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use super::desk::{Coming, Desk, News};
use crate::{
    aloud::warn_once,
    cli::{
        answer::{Answer, Request},
        devices::Found,
        keeper::{Along, HEARING, RECEIVING, pass_on, tell_event, tell_moves, tell_states},
        rules::Rules,
        saved::Address,
        session::describe,
        setup::words::{Line, Words},
        wire::{self, FromKeeper, Listener, Server, ToKeeper},
    },
    notices::Feed,
};

const RUNNING: &str = "`ohand serve` keeps the connection to the iPhone. To end it, stop the \
                       server where it runs";
const OTHER_VERSION: &str = "`ohand serve` is another version than this command. Start the server \
                             again with this version, and repeat the command";
const OTHER_IPHONE: &str = "`ohand serve` uses another iPhone. Stop the server first, or use the \
                            iPhone that it was started with";
const NO_NET: &str = "`ohand net` does not work while `ohand serve` runs. Stop the server first";
/// How often it looks for a connection that has not been begun.
const POLL: Duration = Duration::from_millis(100);
const AFTER_AN_ERROR: Duration = Duration::from_secs(1);

struct Door {
    desk: Desk,
    feed: Feed,
    rules: Rules,
    address: Address,
    /// Whether a command has reached the iPhone before.
    was_up: AtomicBool,
    relay_noted: AtomicBool,
    stop: CancellationToken,
}

/// Answers commands until `stop`, and then those that are still there. Their requests
/// end with the desk.
pub async fn serve(
    mut listener: Listener,
    desk: Desk,
    feed: Feed,
    folder: &Path,
    address: Address,
    stop: CancellationToken,
) {
    let door = Arc::new(Door {
        desk,
        feed,
        rules: Rules::in_folder(folder.to_owned()),
        address,
        was_up: AtomicBool::new(false),
        relay_noted: AtomicBool::new(false),
        stop: stop.clone(),
    });
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            () = stop.cancelled() => break,
            client = listener.accept() => match client {
                Ok(client) => {
                    let door = door.clone();
                    clients.spawn(async move { door.answer(client).await });
                }
                Err(e) => {
                    warn_once(Words::because(Line::CommandLost, &e), || {
                        complain!("warning: a command could not reach the server: {e}");
                    });
                    sleep(AFTER_AN_ERROR).await;
                }
            },
            Some(_) = clients.join_next() => {}
        }
    }
    drop(listener);
    while clients.join_next().await.is_some() {}
}

impl Door {
    async fn answer(&self, mut client: Server) {
        let heard = timeout(HEARING, wire::receive::<Value>(&mut client)).await;
        let Ok(Ok((message, _))) = heard else {
            return;
        };
        let refused = |why: &str| FromKeeper::Refused(why.into());
        let Some(message) = wire::understood(message) else {
            let _ = wire::send(&mut client, &refused(OTHER_VERSION), &[]).await;
            return;
        };
        let is_other = |address: &Address| {
            (address.host, address.port) != (self.address.host, self.address.port)
        };
        let reply = match message {
            ToKeeper::Stop | ToKeeper::HandOver { .. } => refused(RUNNING),
            ToKeeper::EndLogin => FromKeeper::LoginEnded(self.desk.logins().end()),
            ToKeeper::Describe => FromKeeper::Described(self.describe().await),
            ToKeeper::Work { address, .. }
            | ToKeeper::Watch { address, .. }
            | ToKeeper::State { address, .. }
            | ToKeeper::Follow { address, .. }
            | ToKeeper::Moves { address, .. }
            | ToKeeper::Await { address, .. }
            | ToKeeper::Net { address, .. }
            | ToKeeper::Check { address, .. }
            | ToKeeper::RelayNotice { address, .. }
                if is_other(&address) =>
            {
                refused(OTHER_IPHONE)
            }
            ToKeeper::Check { .. } => FromKeeper::Described(self.describe().await),
            ToKeeper::RelayNotice { .. } => FromKeeper::RelayNotice(
                self.address.proxy.is_none() && !self.relay_noted.swap(true, Ordering::Relaxed),
            ),
            ToKeeper::State { .. } => FromKeeper::State(Box::new(self.desk.screen(&self.rules))),
            ToKeeper::Work {
                request,
                asked,
                timing,
                ..
            } => {
                let asked = Along {
                    since: asked,
                    timing,
                };
                return self.work(client, request, asked).await;
            }
            ToKeeper::Follow { .. } => {
                let memory = self.desk.screen_memory();
                tokio::select! {
                    () = tell_states(&memory, &self.rules, self.desk.logins(), client) => {}
                    () = self.stop.cancelled() => {}
                }
                return;
            }
            ToKeeper::Moves { .. } => {
                let memory = self.desk.screen_memory();
                tokio::select! {
                    () = tell_moves(&memory, self.desk.logins(), client) => {}
                    () = self.stop.cancelled() => {}
                }
                return;
            }
            ToKeeper::Await { event, millis, .. } => {
                return tell_event(&self.feed, &self.rules, event, millis, client).await;
            }
            ToKeeper::Watch { .. } => return self.watch(client).await,
            ToKeeper::Net { .. } => refused(NO_NET),
            ToKeeper::Draft { name, .. } => match self.desk.steps().draft(&name) {
                Ok(draft) => FromKeeper::Drafted(draft),
                Err(why) => FromKeeper::Refused(why),
            },
            ToKeeper::LeftOut { name, .. } => FromKeeper::LeftOut(self.desk.steps().kept(&name)),
            // Only means something after another message.
            ToKeeper::Enough => return,
        };
        let _ = wire::send(&mut client, &reply, &[]).await;
    }

    async fn describe(&self) -> Found {
        let found = match self.desk.control() {
            // An input that is running would answer late, and only the link counts.
            Some(_) if self.desk.live().working().is_some() => Found::busy(),
            Some(control) => describe(&control).await,
            None => Found {
                error: Some("not connected yet, because you have control".into()),
                ..Found::new("saved", "tailscale")
            },
        };
        found.through(self.address.proxy)
    }

    async fn watch(&self, client: Server) {
        let watching = async {
            let control = loop {
                match self.desk.control() {
                    Some(control) => break control,
                    None => sleep(POLL).await,
                }
            };
            pass_on(&control, client).await;
        };
        tokio::select! {
            () = watching => {}
            () = self.stop.cancelled() => {}
        }
    }

    async fn work(&self, client: Server, request: Request, before: Along) {
        let (mut from, mut to) = tokio::io::split(client);
        // Before waiting for the turn, so that going on again allows nothing that
        // came while the owner had control.
        let asked = match self.rules.arrive() {
            Ok(asked) => before.since.unwrap_or(asked),
            Err(_) if request.only_locks() => 0,
            Err(why) => {
                let answer = FromKeeper::Done(Box::new(Answer::refused(&request, why)));
                let _ = wire::send(&mut to, &answer, &[]).await;
                return;
            }
        };
        let mut rules = self.rules.clone();
        rules.asked_at(asked);
        let (news, mut told) = tokio::sync::mpsc::unbounded_channel();
        let left = CancellationToken::new();
        let coming = Coming {
            request,
            rules,
            asked,
            is_timed: before.timing,
            news,
            left: left.clone(),
            agent: None,
        };
        let mut work = std::pin::pin!(self.desk.command(coming, &self.was_up));
        // Nothing more is expected, so this means that the client left.
        let mut leaving = std::pin::pin!(wire::receive::<ToKeeper>(&mut from));
        let mut answer = loop {
            tokio::select! {
                biased;
                Some(news) = told.recv() => match news {
                    News::Say(message) => {
                        let _ = wire::send(&mut to, &FromKeeper::Say(message), &[]).await;
                    }
                    News::Starts(sure) => {
                        if wire::send(&mut to, &FromKeeper::Started, &[]).await.is_ok() {
                            let _ = sure.send(());
                        }
                    }
                },
                answer = &mut work => break answer,
                _ = &mut leaving, if !left.is_cancelled() => left.cancel(),
            }
        };
        let attachment = answer.attachment();
        let _ = wire::send(&mut to, &FromKeeper::Done(Box::new(answer)), &attachment).await;
        if !left.is_cancelled() {
            let _ = timeout(RECEIVING, leaving).await;
        }
    }
}
