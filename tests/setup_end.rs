//! The end of `ohand setup` with a pretend server and agent. Nothing here starts with
//! the computer, and nothing is installed.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::{Future, pending},
    time::Duration,
};

use orchardhand::{
    cli::setup::{
        end::{Home, finish},
        words::{Line, Words},
    },
    phone::{Error, Result},
    serve::begin::Running,
};
use tokio::time::{Instant, sleep, timeout};

#[derive(Default)]
struct Pretend {
    is_there: bool,
    /// Some other ohand serves the iPhone.
    is_served: bool,
    has_agent: bool,
    is_elsewhere: bool,
    adopts: bool,
    /// How letting an agent in ends, one after the other.
    let_in: RefCell<VecDeque<Result<Option<String>>>>,
    never_used: bool,
    answers: RefCell<VecDeque<&'static str>>,
    /// When Ctrl-C comes.
    ends_after: Option<Duration>,
    server_fails: bool,
    login_fails: bool,
    said: RefCell<Vec<Line>>,
    /// What happened, apart from words.
    did: RefCell<Vec<&'static str>>,
    began: Cell<Option<Instant>>,
}

impl Pretend {
    fn there() -> Self {
        let done = VecDeque::from([Ok(Some("one".to_owned()))]);
        Self {
            is_there: true,
            let_in: RefCell::new(done),
            ..Self::default()
        }
    }

    fn answering(self, answers: impl IntoIterator<Item = &'static str>) -> Self {
        self.answers.replace(answers.into_iter().collect());
        self
    }

    fn ending_after(self, seconds: u64) -> Self {
        let ends_after = Some(Duration::from_secs(seconds));
        Self { ends_after, ..self }
    }

    /// `None` when it still runs after an hour.
    async fn run(&self, at_login: bool) -> Option<bool> {
        self.began.set(Some(Instant::now()));
        let done = timeout(Duration::from_secs(3600), finish(self, at_login)).await;
        done.ok().map(|done| done.unwrap())
    }

    fn did(&self, what: &'static str) {
        self.did.borrow_mut().push(what);
    }
}

fn error(why: &str) -> Error {
    Error::Invalid(why.into())
}

impl Home for Pretend {
    fn say(&self, words: &Words) {
        self.said.borrow_mut().push(words.line);
    }

    fn is_there(&self) -> bool {
        self.is_there
    }

    async fn answer(&self) -> Option<String> {
        let next = self.answers.borrow_mut().pop_front();
        match next {
            Some(answer) => Some(answer.into()),
            None => pending().await,
        }
    }

    async fn asked_to_end(&self) {
        match self.ends_after {
            Some(after) => sleep((self.began.get().unwrap() + after) - Instant::now()).await,
            None => pending().await,
        }
    }

    fn running(&self) -> Result<Running> {
        Ok(match (self.is_served, self.is_elsewhere) {
            (_, true) => Running::ForAnother,
            (true, _) => Running::Yes,
            _ => Running::No,
        })
    }

    fn has_agent(&self) -> Result<bool> {
        Ok(self.has_agent)
    }

    fn adopts_agents(&self) -> Result<bool> {
        Ok(self.adopts)
    }

    async fn serve(&self, end: impl Future<Output = ()>) -> Result<()> {
        self.did("serve");
        if self.server_fails {
            sleep(Duration::from_secs(1)).await;
            return Err(error("no Tailscale"));
        }
        end.await;
        // Letting go of the iPhone takes a moment.
        sleep(Duration::from_secs(2)).await;
        self.did("let go");
        Ok(())
    }

    async fn is_ready(&self) -> Result<()> {
        sleep(Duration::from_secs(2)).await;
        Ok(())
    }

    async fn let_in(&self) -> Result<Option<String>> {
        sleep(Duration::from_secs(1)).await;
        let next = self.let_in.borrow_mut().pop_front();
        match next {
            Some(done) => done,
            None => pending().await,
        }
    }

    async fn first_use(&self, invitation: &str) {
        assert_eq!(invitation, "one");
        if self.never_used {
            pending::<()>().await;
        }
        sleep(Duration::from_secs(1)).await;
    }

    fn talk_again(&self) {
        self.did("talk");
    }

    fn can_be_at_login(&self) -> bool {
        !self.login_fails || self.is_there
    }

    async fn at_login(&self) -> Result<()> {
        self.did("at login");
        match self.login_fails {
            true => Err(error("no session")),
            false => Ok(()),
        }
    }
}

const MET: [Line; 4] = [Line::AskIt, Line::WhileOpen, Line::AllSet, Line::AtLogin];

#[tokio::test(start_paused = true)]
async fn asks_about_the_login_only_after_the_agent_used_the_iphone() {
    let home = Pretend {
        never_used: true,
        ..Pretend::there()
    };
    assert_eq!(home.run(false).await, None);
    assert_eq!(home.said.take(), MET[..2]);
    assert_eq!(home.did.take(), ["serve"]);
}

#[tokio::test(start_paused = true)]
async fn only_a_yes_starts_it_at_login() {
    for no in ["", "n", "what"] {
        let home = Pretend::there().answering([no]).ending_after(60);
        assert_eq!(home.run(false).await, Some(true));
        let said = home.said.take();
        assert_eq!(said[..4], MET);
        assert_eq!(said[4..], [Line::KeepOpen, Line::Ended], "{no}");
        assert_eq!(home.did.take(), ["serve", "talk", "let go"]);
    }
    for yes in ["y", "Y", " yes", "ㅛ", "네"] {
        let home = Pretend::there().answering([yes]);
        assert_eq!(home.run(false).await, Some(true));
        assert_eq!(home.said.take()[4..], [Line::StartsAtLogin], "{yes}");
        // Never two servers for one iPhone.
        assert_eq!(home.did.take(), ["serve", "let go", "at login"]);
    }
    // Asked for on the command line, so not again.
    let home = Pretend::there();
    assert_eq!(home.run(true).await, Some(true));
    let expected = [
        Line::AskIt,
        Line::WhileOpen,
        Line::AllSet,
        Line::StartsAtLogin,
    ];
    assert_eq!(home.said.take(), expected);

    let home = Pretend {
        login_fails: true,
        ..Pretend::there().answering(["y"])
    };
    assert_eq!(home.run(false).await, Some(false));
    assert_eq!(home.said.take()[4..], [Line::NotAtLogin]);
}

#[tokio::test(start_paused = true)]
async fn makes_another_invitation_when_nobody_used_the_first() {
    let home = Pretend::there().answering(["", ""]);
    let first = [Ok(None), Err(error("the agent did not stop"))];
    let all = first.into_iter().chain(home.let_in.take()).collect();
    home.let_in.replace(all);
    assert_eq!(home.run(false).await, None, "nobody answered the last one");
    let said = home.said.take();
    let expected = [Line::InviteAgain, Line::NotInvited, Line::InviteAgain];
    assert_eq!(said[..3], expected);
    assert_eq!(said[3..], MET);
}

#[tokio::test(start_paused = true)]
async fn ctrl_c_lets_go_of_the_iphone_at_any_time() {
    // While the server starts, during the invitation, and before the first use.
    for after in [1, 2, 3, 100] {
        let home = Pretend {
            never_used: true,
            ..Pretend::there().ending_after(after)
        };
        assert_eq!(home.run(false).await, Some(true));
        assert_eq!(home.said.take().last(), Some(&Line::Ended));
        assert_eq!(home.did.take(), ["serve", "let go"], "{after}");
    }
}

#[tokio::test(start_paused = true)]
async fn says_why_the_server_ended() {
    let home = Pretend {
        server_fails: true,
        ..Pretend::there()
    };
    assert_eq!(home.run(false).await, Some(false));
    assert_eq!(home.said.take(), [Line::NotServed]);
}

/// Someone else started it, and decides when it ends.
#[tokio::test(start_paused = true)]
async fn a_running_server_is_used_and_left_alone() {
    let served = |home: Pretend| Pretend {
        is_served: true,
        ..home
    };
    let home = served(Pretend::there());
    assert_eq!(home.run(false).await, Some(true));
    assert_eq!(home.said.take(), [Line::AskIt, Line::AllSet]);
    let home = served(Pretend {
        has_agent: true,
        ..Pretend::there()
    });
    assert_eq!(home.run(false).await, Some(true));
    assert_eq!(home.said.take(), [Line::HasAgent]);
    assert!(home.did.take().is_empty());
    for (is_there, then) in [(true, Line::HasAgent), (false, Line::InviteLater)] {
        let home = served(Pretend {
            is_there,
            has_agent: true,
            ..Pretend::default()
        });
        assert_eq!(home.run(true).await, Some(true));
        assert_eq!(home.said.take(), [Line::LoginUnchanged, then]);
        assert!(home.did.take().is_empty());
    }
    let home = served(Pretend::there().ending_after(0));
    assert_eq!(home.run(false).await, Some(true));
    assert_eq!(home.said.take(), [Line::InviteStopped]);

    let home = Pretend {
        is_elsewhere: true,
        ..Pretend::there()
    };
    let why = finish(&home, false).await.unwrap_err().to_string();
    assert!(why.contains("another iPhone"), "{why}");
}

/// Whoever comes back later has an agent, and only wants the server.
#[tokio::test(start_paused = true)]
async fn an_agent_from_before_needs_no_invitation() {
    let home = Pretend {
        has_agent: true,
        ..Pretend::there().answering(["y"])
    };
    assert_eq!(home.run(false).await, Some(true));
    let expected = [
        Line::HasAgent,
        Line::WhileOpen,
        Line::AtLogin,
        Line::StartsAtLogin,
    ];
    assert_eq!(home.said.take(), expected);
}

/// The server does it as soon as it starts, and only once.
#[tokio::test(start_paused = true)]
async fn says_before_the_server_starts_that_it_takes_agents_over() {
    for (is_there, at_login, says) in [
        (true, false, true),
        (false, true, true),
        // No server starts here.
        (false, false, false),
    ] {
        let home = Pretend {
            is_there,
            adopts: true,
            has_agent: true,
            server_fails: true,
            ..Pretend::default()
        };
        home.run(at_login).await;
        let first = home.said.take()[0];
        assert_eq!(first == Line::AdoptsAgents, says, "{is_there} {at_login}");
    }
}

#[tokio::test(start_paused = true)]
async fn asks_nothing_without_a_terminal() {
    for (at_login, said, did) in [
        (false, &[Line::StartIt][..], &[][..]),
        (
            true,
            &[Line::StartsAtLogin, Line::InviteLater],
            &["at login"],
        ),
    ] {
        let home = Pretend::default();
        assert_eq!(home.run(at_login).await, Some(true));
        assert_eq!(home.said.take(), said);
        assert_eq!(home.did.take(), did);
    }
    let home = Pretend {
        login_fails: true,
        ..Pretend::default()
    };
    assert_eq!(home.run(true).await, Some(false));
    assert_eq!(home.said.take(), [Line::NotAtLogin]);
}
