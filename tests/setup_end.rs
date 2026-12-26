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
        end::{FirstUse, Home, finish},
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
    has_agent: Cell<bool>,
    /// One comes while it is invited.
    comes: bool,
    is_elsewhere: bool,
    adopts: bool,
    /// How letting an agent in ends, one after the other.
    let_in: RefCell<VecDeque<Result<Option<String>>>>,
    /// Whether each invitation let its agent start at once.
    starts: RefCell<Vec<bool>>,
    may_skip: Cell<bool>,
    never_used: bool,
    answers: RefCell<VecDeque<&'static str>>,
    /// When Ctrl-C comes.
    ends_after: Option<Duration>,
    server_fails: bool,
    login_fails: bool,
    /// Why the installer would refuse.
    cannot_install: Option<&'static str>,
    is_new: bool,
    /// It is disconnected before it did anything.
    is_cut: Cell<Option<FirstUse>>,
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
        let done = timeout(
            Duration::from_secs(3600),
            finish(self, at_login, self.is_new),
        )
        .await;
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
        Ok(self.has_agent.get())
    }

    fn adopts_agents(&self) -> Result<bool> {
        Ok(self.adopts)
    }

    fn leaves_agents(&self) -> Result<()> {
        self.did("leave");
        self.has_agent.set(false);
        Ok(())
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

    async fn let_in(&self, starts: bool) -> Result<Option<String>> {
        self.starts.borrow_mut().push(starts);
        sleep(Duration::from_secs(1)).await;
        let next = self.let_in.borrow_mut().pop_front();
        if self.comes {
            self.has_agent.set(true);
        }
        match next {
            Some(done) => done,
            None => pending().await,
        }
    }

    fn invitation_stopped(&self) -> Line {
        if self.has_agent.get() {
            Line::AgentStays
        } else {
            Line::InviteStopped
        }
    }

    async fn first_use(&self, invitation: &str, may_skip: bool) -> FirstUse {
        assert_eq!(invitation, "one");
        self.may_skip.set(may_skip);
        if let Some(cut) = self.is_cut.take() {
            return cut;
        }
        if self.never_used {
            pending::<()>().await;
        }
        sleep(Duration::from_secs(1)).await;
        FirstUse::Done
    }

    fn can_be_at_login(&self) -> bool {
        !self.login_fails || self.is_there
    }

    async fn try_at_login(&self) -> Result<()> {
        self.cannot_install.map_or(Ok(()), |why| Err(error(why)))
    }

    async fn at_login(&self) -> Result<()> {
        self.did("at login");
        match self.login_fails {
            true => Err(error("no session")),
            false => Ok(()),
        }
    }
}

const MET: [Line; 4] = [Line::TriesIt, Line::WhileOpen, Line::AllSet, Line::AtLogin];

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
        assert_eq!(home.did.take(), ["serve", "let go"]);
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
    assert!(!home.may_skip.get(), "a skip would restart the server");
    let expected = [
        Line::TriesIt,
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
    assert_eq!(home.starts.take(), [true, true, false]);
    assert_eq!(said[3], Line::AskIt);
    assert_eq!(said[4..], MET[1..]);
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
    assert_eq!(home.said.take(), [Line::TriesIt, Line::AllSet]);
    let home = served(Pretend {
        has_agent: Cell::new(true),
        ..Pretend::there()
    });
    assert_eq!(home.run(false).await, Some(true));
    assert_eq!(home.said.take(), [Line::HasAgent]);
    assert!(home.did.take().is_empty());
    for (is_there, then) in [(true, Line::HasAgent), (false, Line::InviteLater)] {
        let home = served(Pretend {
            is_there,
            has_agent: Cell::new(true),
            ..Pretend::default()
        });
        assert_eq!(home.run(true).await, Some(true));
        assert_eq!(home.said.take(), [Line::LoginUnchanged, then]);
        assert!(home.did.take().is_empty());
    }
    let home = served(Pretend::there().ending_after(0));
    assert_eq!(home.run(false).await, Some(true));
    assert_eq!(home.said.take(), [Line::InviteStopped]);
    // It came already, and the server goes on without this command.
    let home = served(Pretend {
        comes: true,
        never_used: true,
        ..Pretend::there().ending_after(60)
    });
    assert_eq!(home.run(false).await, Some(true));
    assert_eq!(home.said.take(), [Line::TriesIt, Line::AgentStays]);

    let home = Pretend {
        is_elsewhere: true,
        ..Pretend::there()
    };
    let why = finish(&home, false, false).await.unwrap_err().to_string();
    assert!(why.contains("another iPhone"), "{why}");
}

/// Whoever comes back later has an agent, and only wants the server.
#[tokio::test(start_paused = true)]
async fn an_agent_from_before_needs_no_invitation() {
    let home = Pretend {
        has_agent: Cell::new(true),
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

/// The server would take them over as soon as it starts.
#[tokio::test(start_paused = true)]
async fn agents_of_an_unknown_iphone_stay_only_after_a_yes() {
    for (is_new, answer, asks, stays) in [
        (false, "", true, false),
        (false, "n", true, false),
        (false, "y", true, true),
        // None of them was let in for an iPhone that is new.
        (true, "y", false, false),
    ] {
        let home = Pretend {
            adopts: true,
            has_agent: Cell::new(true),
            is_new,
            ..Pretend::there().answering([answer]).ending_after(60)
        };
        home.run(false).await;
        let said = home.said.take();
        assert_eq!(said.contains(&Line::MayStay), asks, "{answer}");
        assert_eq!(said.contains(&Line::LeftOut), !stays, "{answer}");
        assert_eq!(said.contains(&Line::HasAgent), stays, "{answer}");
        let did = home.did.take();
        assert_eq!(did[0], if stays { "serve" } else { "leave" });
    }
    // Nobody can answer, so nobody stays. If no server starts, nothing is decided.
    for (at_login, is_new, leaves) in [
        (true, false, true),
        (false, true, true),
        (false, false, false),
    ] {
        let home = Pretend {
            adopts: true,
            is_new,
            ..Pretend::default()
        };
        assert_eq!(home.run(at_login).await, Some(true));
        assert_eq!(home.said.take().contains(&Line::LeftOut), leaves);
    }
    // Ctrl-C at the question decides nothing either.
    let home = Pretend {
        adopts: true,
        ..Pretend::there().ending_after(5)
    };
    assert_eq!(home.run(false).await, Some(false));
    assert_eq!(home.said.take(), [Line::MayStay, Line::Stopped]);
    assert!(home.did.take().is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_server_goes_on_when_it_cannot_start_at_login() {
    for (why, line) in [
        ("no systemd", Line::CannotStartAtLogin),
        (
            "/x/ohand was not installed by this script, or was changed since",
            Line::OtherProgram,
        ),
    ] {
        for at_login in [false, true] {
            let home = Pretend {
                cannot_install: Some(why),
                ..Pretend::there().answering(["y"]).ending_after(3000)
            };
            assert_eq!(home.run(at_login).await, Some(true));
            let said = home.said.take();
            assert_eq!(said[said.len() - 3..], [line, Line::KeepOpen, Line::Ended]);
            assert_eq!(home.did.take(), ["serve", "let go"]);
        }
    }
}

/// It opened the Calculator, but nothing says that it pressed 7.
#[tokio::test(start_paused = true)]
async fn is_not_all_set_when_only_the_start_worked() {
    let home = Pretend::there();
    home.is_cut.set(Some(FirstUse::Began));
    assert_eq!(home.run(false).await, None);
    let expected = [
        Line::TriesIt,
        Line::WhileOpen,
        Line::OnlyBegan,
        Line::AtLogin,
    ];
    assert_eq!(home.said.take(), expected);
}

#[tokio::test(start_paused = true)]
async fn skipping_only_ends_the_wait_for_input() {
    let home = Pretend::there().answering(["k", "ㅏ"]);
    home.is_cut.set(Some(FirstUse::Skipped));
    assert_eq!(home.run(false).await, None);
    assert!(home.may_skip.get());
    assert_eq!(
        home.said.take(),
        [
            Line::TriesIt,
            Line::WhileOpen,
            Line::SkippedWait,
            Line::AtLogin
        ]
    );
    assert_eq!(home.did.take(), ["serve"]);
    assert_eq!(home.starts.take(), [true]);

    // A late skip must not make another invitation.
    let home = Pretend::there().answering(["k", "y"]);
    home.is_cut.set(Some(FirstUse::Ended));
    assert_eq!(home.run(false).await, None);
    assert_eq!(home.said.take().last(), Some(&Line::InviteAgain));
    assert_eq!(home.starts.take(), [true]);
}

/// For example because its invitation came a second time, or it never finished its login.
#[tokio::test(start_paused = true)]
async fn invites_again_when_the_agent_was_disconnected() {
    for (cut, why) in [
        (FirstUse::Ended, Line::AgentAbsent),
        (FirstUse::NeverCame, Line::NeverCame),
    ] {
        let home = Pretend::there().answering([""]);
        home.is_cut.set(Some(cut));
        home.let_in.borrow_mut().push_back(Ok(Some("one".into())));
        assert_eq!(home.run(false).await, None);
        let mut expected = vec![Line::TriesIt, Line::WhileOpen, why, Line::InviteAgain];
        // The first one may have done it already.
        expected.push(Line::AskIt);
        expected.extend(&MET[1..]);
        assert_eq!(home.said.take(), expected);
        assert_eq!(home.starts.take(), [true, false]);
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
